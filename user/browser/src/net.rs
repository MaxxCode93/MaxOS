//! Asynchronous background network & local file fetcher for Vela.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use maxos_gfx::{Surface, decode_image};
use maxos_html::encoding::{self, Decoder};
use maxos_html::url;
use maxos_html::{Extractor, Kind, Options, Page};
use maxos_rt::env;
use maxos_rt::fs;
use maxos_rt::sync::Mutex;
use maxos_rt::thread;
use maxos_rt::time::Duration;

use crate::html_render::{Document, parse_html_with_local};

const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CSS_BYTES: usize = 2 * 1024 * 1024;
const MAX_SCRIPT_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const BROWSER_UA: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

// (domain, path, name, value, host_only, secure). Scope is enforced per request.
pub type CookieJar = Arc<Mutex<Vec<(String, String, String, String, bool, bool)>>>;

pub fn new_cookie_jar() -> CookieJar {
    Arc::new(Mutex::new(Vec::new()))
}

fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.'))
}

fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    request_path == cookie_path || request_path.strip_prefix(cookie_path).is_some_and(|rest| cookie_path.ends_with('/') || rest.starts_with('/'))
}

fn cookies_for_url(jar: &CookieJar, url: &url::Url) -> Option<String> {
    let g = jar.lock();
    let pairs: Vec<String> = g.iter().filter(|(domain, path, _, _, host_only, secure)| {
        if (*host_only && url.host != *domain) || (!*host_only && !domain_matches(&url.host, domain)) { return false; }
        if *secure && url.scheme != url::Scheme::Https { return false; }
        path_matches(&url.path, path)
    }).map(|(_, _, name, value, _, _)| format!("{name}={value}")).collect();
    if pairs.is_empty() { None } else { Some(pairs.join("; ")) }
}

fn default_cookie_path(request_path: &str) -> String {
    let path = request_path.split('?').next().unwrap_or(request_path);
    match path.rfind('/') {
        Some(0) | None => String::from("/"),
        Some(i) => String::from(&path[..i]),
    }
}

fn store_set_cookies(jar: &CookieJar, items: &[(String, String, String)]) {
    let mut g = jar.lock();
    for (request_host, request_path, raw) in items {
        let mut parts = raw.split(';');
        let first = parts.next().unwrap_or("").trim();
        let Some((name, value)) = first.split_once('=') else { continue; };
        let name = name.trim(); let value = value.trim();
        if name.is_empty() || name.bytes().any(|b| b.is_ascii_control() || b == b' ' || matches!(b, b'(' | b')' | b'<' | b'>' | b'@' | b',' | b';' | b':' | b'\\' | b'"' | b'/' | b'[' | b']' | b'?' | b'=' | b'{' | b'}')) { continue; }
        let mut domain = request_host.clone(); let mut host_only = true;
        let mut path = default_cookie_path(request_path); let mut secure = false; let mut delete = false;
        for attr in parts {
            let attr = attr.trim(); let (key, val) = attr.split_once('=').unwrap_or((attr, ""));
            if key.eq_ignore_ascii_case("domain") {
                let candidate = val.trim().trim_start_matches('.').to_ascii_lowercase();
                if candidate.is_empty() || !domain_matches(request_host, &candidate) { domain.clear(); break; }
                domain = candidate; host_only = false;
            } else if key.eq_ignore_ascii_case("path") && val.trim().starts_with('/') {
                path = String::from(val.trim());
            } else if key.eq_ignore_ascii_case("secure") { secure = true;
            } else if key.eq_ignore_ascii_case("max-age") { delete = val.trim().parse::<i64>().is_ok_and(|age| age <= 0); }
        }
        if domain.is_empty() { continue; }
        if let Some(i) = g.iter().position(|(d,p,n,_,h,_)| d == &domain && p == &path && n == name && *h == host_only) { g.remove(i); }
        if !delete { if g.len() >= 256 { g.remove(0); } g.push((domain, path, String::from(name), String::from(value), host_only, secure)); }
    }
}

pub enum FetchOutcome {
    Html {
        final_url: String,
        title: String,
        doc: Document,
        reader: Page,
        status: u16,
        cut: bool,
    },
    PlainText {
        final_url: String,
        text: String,
    },
    Image {
        final_url: String,
        surface: Surface<'static>,
    },
    Downloaded {
        final_url: String,
        path: String,
        bytes: usize,
    },
    Error {
        message: String,
    },
}

pub struct FetchHandle {
    pub tab_id: u32,
    pub cancel: Arc<AtomicBool>,
    pub result: Arc<Mutex<Option<FetchOutcome>>>,
}

impl FetchHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn poll(&self) -> Option<FetchOutcome> {
        self.result.lock().take()
    }
}

pub struct ImageFetchHandle {
    pub url: String,
    pub cancel: Arc<AtomicBool>,
    pub result: Arc<Mutex<Option<Option<Arc<Surface<'static>>>>>>,
}

impl ImageFetchHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn poll(&self) -> Option<Option<Arc<Surface<'static>>>> {
        self.result.lock().take()
    }
}

pub struct CssFetchHandle {
    pub url: String,
    pub cancel: Arc<AtomicBool>,
    pub result: Arc<Mutex<Option<Option<String>>>>,
}

impl CssFetchHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn poll(&self) -> Option<Option<String>> {
        self.result.lock().take()
    }
}

pub struct ScriptFetchHandle {
    pub url: String,
    pub cancel: Arc<AtomicBool>,
    pub result: Arc<Mutex<Option<Option<String>>>>,
}

impl ScriptFetchHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn poll(&self) -> Option<Option<String>> {
        self.result.lock().take()
    }
}

pub fn start_image_fetch(raw_url: String, jar: CookieJar) -> ImageFetchHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let result = Arc::new(Mutex::new(None));
    let c2 = cancel.clone();
    let r2 = result.clone();
    let url_for_thread = raw_url.clone();

    if url_for_thread.starts_with("data:") {
        let surf = decode_data_image(&url_for_thread).map(Arc::new);
        *result.lock() = Some(surf);
        return ImageFetchHandle {
            url: raw_url,
            cancel,
            result,
        };
    }

    let res = thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let surf = fetch_image_bytes(&url_for_thread, &jar, &c2).map(Arc::new);
            *r2.lock() = Some(surf);
        });

    if res.is_err() {
        *result.lock() = Some(None);
    }

    ImageFetchHandle {
        url: raw_url,
        cancel,
        result,
    }
}

pub fn start_css_fetch(raw_url: String, jar: CookieJar) -> CssFetchHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let result = Arc::new(Mutex::new(None));
    let c2 = cancel.clone();
    let r2 = result.clone();
    let url_for_thread = raw_url.clone();

    let res = thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let css = fetch_text_resource(&url_for_thread, MAX_CSS_BYTES, &jar, &c2);
            *r2.lock() = Some(css);
        });

    if res.is_err() {
        *result.lock() = Some(None);
    }

    CssFetchHandle {
        url: raw_url,
        cancel,
        result,
    }
}

pub fn start_script_fetch(raw_url: String, jar: CookieJar) -> ScriptFetchHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let result = Arc::new(Mutex::new(None));
    let c2 = cancel.clone();
    let r2 = result.clone();
    let url_for_thread = raw_url.clone();

    let res = thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let js = fetch_text_resource(&url_for_thread, MAX_SCRIPT_BYTES, &jar, &c2);
            *r2.lock() = Some(js);
        });

    if res.is_err() {
        *result.lock() = Some(None);
    }

    ScriptFetchHandle {
        url: raw_url,
        cancel,
        result,
    }
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for &b in input.as_bytes() {
        if b == b'=' {
            break;
        }
        if b.is_ascii_whitespace() {
            continue;
        }
        let v = val(b)?;
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn percent_decode_str(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| String::from(s))
}

fn decode_data_image(raw: &str) -> Option<Surface<'static>> {
    let rest = raw.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if meta.to_ascii_lowercase().contains(";base64") {
        let cleaned = if data.contains('%') {
            percent_decode_str(data)
        } else {
            String::from(data)
        };
        let bytes = decode_base64(&cleaned)?;
        decode_image(&bytes).ok().map(|d| d.surface)
    } else {
        None
    }
}

fn fetch_image_bytes(
    raw_url: &str,
    jar: &CookieJar,
    cancel: &Arc<AtomicBool>,
) -> Option<Surface<'static>> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if raw_url.starts_with('/') || raw_url.starts_with("file://") {
        let path = raw_url.strip_prefix("file://").unwrap_or(raw_url);
        let bytes = fs::read(path).ok()?;
        return decode_image(&bytes).ok().map(|d| d.surface);
    }
    let parsed = url::request(raw_url).ok()?;
    let mut req = web::Request::new(parsed.clone());
    req.show = web::Show::Bytes;
    req.cancel = Some(cancel.clone());
    req.limits.connect = Duration::from_secs(5);
    req.limits.total = Duration::from_secs(12);
    req.limits.body = MAX_IMAGE_BYTES;
    req.user_agent = Some(String::from(BROWSER_UA));
    req.cookie_header = cookies_for_url(jar, &parsed);
    let mut body: Vec<u8> = Vec::new();
    let mut sink = |chunk: &[u8]| {
        if body.len() < MAX_IMAGE_BYTES {
            let take = (MAX_IMAGE_BYTES - body.len()).min(chunk.len());
            body.extend_from_slice(&chunk[..take]);
        }
    };
    let fetched = web::fetch(&req, Some(&mut sink)).ok()?;
    store_set_cookies(jar, &fetched.set_cookies);
    if cancel.load(Ordering::Relaxed) || fetched.status >= 400 || body.is_empty() {
        return None;
    }
    decode_image(&body).ok().map(|d| d.surface)
}

fn fetch_text_resource(
    raw_url: &str,
    max_bytes: usize,
    jar: &CookieJar,
    cancel: &Arc<AtomicBool>,
) -> Option<String> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if raw_url.starts_with('/') || raw_url.starts_with("file://") {
        let path = raw_url.strip_prefix("file://").unwrap_or(raw_url);
        let bytes = fs::read(path).ok()?;
        return Some(decode_bytes_to_string(&bytes, Some("utf-8"), false));
    }
    let parsed = url::request(raw_url).ok()?;
    let mut req = web::Request::new(parsed.clone());
    req.show = web::Show::Bytes;
    req.cancel = Some(cancel.clone());
    req.limits.connect = Duration::from_secs(5);
    req.limits.total = Duration::from_secs(12);
    req.limits.body = max_bytes;
    req.user_agent = Some(String::from(BROWSER_UA));
    req.cookie_header = cookies_for_url(jar, &parsed);
    let mut body: Vec<u8> = Vec::new();
    let mut sink = |chunk: &[u8]| {
        if body.len() < max_bytes {
            let take = (max_bytes - body.len()).min(chunk.len());
            body.extend_from_slice(&chunk[..take]);
        }
    };
    let fetched = web::fetch(&req, Some(&mut sink)).ok()?;
    store_set_cookies(jar, &fetched.set_cookies);
    if cancel.load(Ordering::Relaxed) || fetched.status >= 400 {
        return None;
    }
    let mt = encoding::media_type(fetched.media.as_str());
    Some(decode_bytes_to_string(&body, mt.charset.as_deref(), false))
}

pub fn start_fetch(
    tab_id: u32,
    raw_url: String,
    post_body: Option<Vec<u8>>,
    jar: CookieJar,
) -> FetchHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let result = Arc::new(Mutex::new(None));
    let c2 = cancel.clone();
    let r2 = result.clone();

    let res = thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            let outcome = run_fetch(&raw_url, post_body, Some(&jar), &c2);
            *r2.lock() = Some(outcome);
        });

    if let Err(e) = res {
        *result.lock() = Some(FetchOutcome::Error {
            message: format!("Thread spawn error: {:?}", e),
        });
    }

    FetchHandle {
        tab_id,
        cancel,
        result,
    }
}

fn decode_bytes_to_string(bytes: &[u8], charset: Option<&str>, is_html: bool) -> String {
    let choice = encoding::choose(bytes, charset, is_html);
    let mut dec = Decoder::new(&choice);
    let mut out = String::new();
    dec.push(bytes, &mut out);
    dec.finish(&mut out);
    out
}

fn filename_from_url(url: &str) -> String {
    let clean = url.split('?').next().unwrap_or(url).split('#').next().unwrap_or(url);
    let seg = clean.rsplit('/').next().unwrap_or("");
    let mut out = String::new();
    for ch in seg.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            out.push(ch);
        }
    }
    if out.is_empty() {
        String::from("download.bin")
    } else {
        out
    }
}

fn unique_download_path(dir: &str, fname: &str) -> String {
    let first = format!("{dir}/{fname}");
    if fs::metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = match fname.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, Some(e)),
        _ => (fname, None),
    };
    for idx in 1..1000u32 {
        let candidate = match ext {
            Some(e) => format!("{dir}/{stem} ({idx}).{e}"),
            None => format!("{dir}/{stem} ({idx})"),
        };
        if fs::metadata(&candidate).is_err() {
            return candidate;
        }
    }
    first
}

fn run_fetch(
    raw_url: &str,
    post_body: Option<Vec<u8>>,
    jar: Option<&CookieJar>,
    cancel: &Arc<AtomicBool>,
) -> FetchOutcome {
    if cancel.load(Ordering::Relaxed) {
        return FetchOutcome::Error {
            message: String::from("Cancelled"),
        };
    }

    if let Some(target) = raw_url.strip_prefix("view-source:") {
        match run_fetch_raw(target, post_body, jar, cancel) {
            Ok((_final_url, body, charset, _status, _cut)) => {
                return FetchOutcome::PlainText {
                    final_url: String::from(raw_url),
                    text: decode_bytes_to_string(&body, charset.as_deref(), false),
                };
            }
            Err(outcome) => return outcome,
        }
    }

    if raw_url.starts_with('/') || raw_url.starts_with("file://") {
        let path = raw_url.strip_prefix("file://").unwrap_or(raw_url);
        match fs::read(path) {
            Ok(bytes) => {
                if path.ends_with(".html") || path.ends_with(".htm") {
                    let html = decode_bytes_to_string(&bytes, Some("utf-8"), true);
                    let mut ex = Extractor::new(Kind::Html, Options::default(), Some("utf-8"));
                    ex.push(&bytes);
                    let reader = ex.finish();
                    let title = reader
                        .title
                        .as_ref()
                        .filter(|t| !t.is_empty())
                        .cloned()
                        .unwrap_or_else(|| String::from(path));
                    let doc = parse_html_with_local(&html, None, Some(raw_url));
                    return FetchOutcome::Html {
                        final_url: String::from(raw_url),
                        title,
                        doc,
                        reader,
                        status: 200,
                        cut: false,
                    };
                }
                if let Ok(dec) = decode_image(&bytes) {
                    return FetchOutcome::Image {
                        final_url: String::from(raw_url),
                        surface: dec.surface,
                    };
                }
                return FetchOutcome::PlainText {
                    final_url: String::from(raw_url),
                    text: decode_bytes_to_string(&bytes, Some("utf-8"), false),
                };
            }
            Err(e) => {
                return FetchOutcome::Error {
                    message: format!("Cannot read {}: {:?}", path, e),
                };
            }
        }
    }

    let parsed_url = match url::request(raw_url) {
        Ok(u) => u,
        Err(e) => {
            return FetchOutcome::Error {
                message: format!("Invalid URL: {:?}", e),
            };
        }
    };

    let mut req = web::Request::new(parsed_url.clone());
    req.show = web::Show::Bytes;
    req.cancel = Some(cancel.clone());
    req.limits.total = Duration::from_secs(45);
    req.limits.body = MAX_PAGE_BYTES;
    req.user_agent = Some(String::from(BROWSER_UA));
    if let Some(body_bytes) = post_body {
        req.post_body = Some((String::from("application/x-www-form-urlencoded"), body_bytes));
    }
    if let Some(j) = jar {
        req.cookie_header = cookies_for_url(j, &parsed_url);
    }

    let mut body: Vec<u8> = Vec::new();
    let mut sink = |chunk: &[u8]| {
        if body.len() < MAX_PAGE_BYTES {
            let take = (MAX_PAGE_BYTES - body.len()).min(chunk.len());
            body.extend_from_slice(&chunk[..take]);
        }
    };

    let fetched = match web::fetch(&req, Some(&mut sink)) {
        Ok(f) => f,
        Err(e) => {
            return FetchOutcome::Error {
                message: format!("{:?}", e),
            };
        }
    };

    if let Some(j) = jar {
        store_set_cookies(j, &fetched.set_cookies);
    }

    let final_url = format!("{}", fetched.url);
    let media_raw = fetched.media.as_str();
    let mt = encoding::media_type(media_raw);
    let essence = mt.essence.as_str();
    let charset = mt.charset.as_deref();

    if fetched.status >= 400 && body.is_empty() {
        return FetchOutcome::Error {
            message: format!("HTTP {} ({})", fetched.status, final_url),
        };
    }

    if essence.starts_with("image/") {
        if let Ok(dec) = decode_image(&body) {
            return FetchOutcome::Image {
                final_url,
                surface: dec.surface,
            };
        }
    }

    if essence.is_empty() || essence == "text/html" || essence == "application/xhtml+xml" {
        let html = decode_bytes_to_string(&body, charset, true);
        let mut opts = Options::default();
        opts.base = Some(fetched.url.clone());
        let mut ex = Extractor::new(Kind::Html, opts, charset);
        ex.push(&body);
        let reader = ex.finish();
        let title = reader
            .title
            .as_ref()
            .filter(|t| !t.is_empty())
            .cloned()
            .unwrap_or_else(|| final_url.clone());
        let doc = parse_html_with_local(&html, Some(&fetched.url), None);
        return FetchOutcome::Html {
            final_url,
            title,
            doc,
            reader,
            status: fetched.status,
            cut: fetched.cut.is_some() || fetched.partial.is_some(),
        };
    }

    if essence.starts_with("text/")
        || essence == "application/json"
        || essence == "application/xml"
        || essence.ends_with("+xml")
        || essence.ends_with("+json")
    {
        return FetchOutcome::PlainText {
            final_url,
            text: decode_bytes_to_string(&body, charset, false),
        };
    }

    let dl_dir = format!("{}/Downloads", env::home());
    let _ = fs::create_dir_all(&dl_dir);
    let fname = filename_from_url(&final_url);
    let dst = unique_download_path(&dl_dir, &fname);
    match fs::write(&dst, &body) {
        Ok(()) => FetchOutcome::Downloaded {
            final_url,
            path: dst,
            bytes: body.len(),
        },
        Err(e) => FetchOutcome::Error {
            message: format!("Download failed ({}): {:?}", dst, e),
        },
    }
}

fn run_fetch_raw(
    raw_url: &str,
    post_body: Option<Vec<u8>>,
    jar: Option<&CookieJar>,
    cancel: &Arc<AtomicBool>,
) -> Result<(String, Vec<u8>, Option<String>, u16, bool), FetchOutcome> {
    if raw_url.starts_with('/') || raw_url.starts_with("file://") {
        let path = raw_url.strip_prefix("file://").unwrap_or(raw_url);
        let bytes = fs::read(path).map_err(|e| FetchOutcome::Error {
            message: format!("Cannot read {}: {:?}", path, e),
        })?;
        return Ok((String::from(raw_url), bytes, Some(String::from("utf-8")), 200, false));
    }
    let parsed_url = url::request(raw_url).map_err(|e| FetchOutcome::Error {
        message: format!("Invalid URL: {:?}", e),
    })?;
    let mut req = web::Request::new(parsed_url.clone());
    req.show = web::Show::Bytes;
    req.cancel = Some(cancel.clone());
    req.limits.total = Duration::from_secs(45);
    req.limits.body = MAX_PAGE_BYTES;
    req.user_agent = Some(String::from(BROWSER_UA));
    if let Some(b) = post_body {
        req.post_body = Some((String::from("application/x-www-form-urlencoded"), b));
    }
    if let Some(j) = jar {
        req.cookie_header = cookies_for_url(j, &parsed_url);
    }
    let mut body: Vec<u8> = Vec::new();
    let mut sink = |chunk: &[u8]| {
        if body.len() < MAX_PAGE_BYTES {
            let take = (MAX_PAGE_BYTES - body.len()).min(chunk.len());
            body.extend_from_slice(&chunk[..take]);
        }
    };
    let fetched = web::fetch(&req, Some(&mut sink)).map_err(|e| FetchOutcome::Error {
        message: format!("{:?}", e),
    })?;
    if let Some(j) = jar {
        store_set_cookies(j, &fetched.set_cookies);
    }
    let mt = encoding::media_type(fetched.media.as_str());
    Ok((
        format!("{}", fetched.url),
        body,
        mt.charset,
        fetched.status,
        fetched.cut.is_some() || fetched.partial.is_some(),
    ))
}

#[cfg(test)]
mod cookie_tests {
    use super::*;

    #[test]
    fn cookies_obey_host_path_and_secure_scope() {
        let jar = new_cookie_jar();
        store_set_cookies(&jar, &[
            (String::from("example.com"), String::from("/account/login"), String::from("sid=one; HttpOnly")),
            (String::from("example.com"), String::from("/account/login"), String::from("secure=two; Secure")),
            (String::from("example.com"), String::from("/account/login"), String::from("wide=three; Domain=example.com; Path=/")),
        ]);

        let same_path = url::request("https://example.com/account/profile").unwrap();
        assert_eq!(cookies_for_url(&jar, &same_path), Some(String::from("sid=one; secure=two; wide=three")));

        let outside_path = url::request("https://example.com/private").unwrap();
        assert_eq!(cookies_for_url(&jar, &outside_path), Some(String::from("wide=three")));

        let subdomain = url::request("https://sub.example.com/account/profile").unwrap();
        assert_eq!(cookies_for_url(&jar, &subdomain), Some(String::from("wide=three")));

        let insecure = url::request("http://example.com/account/profile").unwrap();
        assert_eq!(cookies_for_url(&jar, &insecure), Some(String::from("sid=one; wide=three")));
    }
}

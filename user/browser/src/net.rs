//! Asynchronous background network & local file fetcher for Vela (Hito W-B2).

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

pub enum FetchOutcome {
    Html {
        final_url: String,
        title: String,
        html: String,
        reader: Page,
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
    pub result: Arc<Mutex<Option<Option<Arc<Surface<'static>>>>>>,
}

impl ImageFetchHandle {
    pub fn poll(&self) -> Option<Option<Arc<Surface<'static>>>> {
        self.result.lock().take()
    }
}

pub fn start_image_fetch(raw_url: String) -> ImageFetchHandle {
    let result = Arc::new(Mutex::new(None));
    let r2 = result.clone();
    let url_for_thread = raw_url.clone();

    let res = thread::Builder::new()
        .stack_size(96 * 1024)
        .spawn(move || {
            let surf = fetch_image_bytes(&url_for_thread).map(Arc::new);
            *r2.lock() = Some(surf);
        });

    if res.is_err() {
        *result.lock() = Some(None);
    }

    ImageFetchHandle {
        url: raw_url,
        result,
    }
}

fn fetch_image_bytes(raw_url: &str) -> Option<Surface<'static>> {
    if raw_url.starts_with('/') || raw_url.starts_with("file://") {
        let path = raw_url.strip_prefix("file://").unwrap_or(raw_url);
        let bytes = fs::read(path).ok()?;
        return decode_image(&bytes).ok().map(|d| d.surface);
    }
    let parsed = url::request(raw_url).ok()?;
    let mut req = web::Request::new(parsed);
    req.show = web::Show::Bytes;
    req.limits.body = 1024 * 1024;
    let mut body: Vec<u8> = Vec::new();
    let mut sink = |chunk: &[u8]| {
        if body.len() < 1024 * 1024 {
            let take = (1024 * 1024 - body.len()).min(chunk.len());
            body.extend_from_slice(&chunk[..take]);
        }
    };
    let _ = web::fetch(&req, Some(&mut sink)).ok()?;
    decode_image(&body).ok().map(|d| d.surface)
}

pub fn start_fetch(tab_id: u32, raw_url: String) -> FetchHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let result = Arc::new(Mutex::new(None));
    let c2 = cancel.clone();
    let r2 = result.clone();

    let res = thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let outcome = run_fetch(&raw_url, &c2);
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

fn run_fetch(raw_url: &str, cancel: &Arc<AtomicBool>) -> FetchOutcome {
    if cancel.load(Ordering::Relaxed) {
        return FetchOutcome::Error {
            message: String::from("Cancelled"),
        };
    }

    // Local file support (/MaxOS/..., /Data/..., file://...)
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
                    return FetchOutcome::Html {
                        final_url: String::from(raw_url),
                        title,
                        html,
                        reader,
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

    let mut req = web::Request::new(parsed_url);
    req.show = web::Show::Bytes;
    req.cancel = Some(cancel.clone());
    req.limits.body = 2 * 1024 * 1024;

    let mut body: Vec<u8> = Vec::new();
    let mut sink = |chunk: &[u8]| {
        if body.len() < 2 * 1024 * 1024 {
            let take = (2 * 1024 * 1024 - body.len()).min(chunk.len());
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

    let final_url = format!("{}", fetched.url);
    let media_raw = fetched.media.as_str();
    let mt = encoding::media_type(media_raw);
    let essence = mt.essence.as_str();
    let charset = mt.charset.as_deref();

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
        return FetchOutcome::Html {
            final_url,
            title,
            html,
            reader,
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

    // Binary file -> save to <HOME>/Downloads/<filename>
    let dl_dir = format!("{}/Downloads", env::home());
    let _ = fs::create_dir_all(&dl_dir);
    let fname = filename_from_url(&final_url);
    let dst = format!("{dl_dir}/{fname}");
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

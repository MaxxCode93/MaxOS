//! Per-user bookmarks and history persistence for Vela (Hito W-B5).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use maxos_rt::env;
use maxos_rt::fs;

#[derive(Clone)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
}

fn bookmarks_path() -> String {
    format!("{}/.bookmarks.conf", env::home())
}

fn history_path() -> String {
    format!("{}/.history.conf", env::home())
}

pub fn load_bookmarks() -> Vec<Bookmark> {
    let Ok(bytes) = fs::read(&bookmarks_path()) else {
        return Vec::new();
    };
    let Ok(text) = core::str::from_utf8(&bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some((url, title)) = l.split_once('\t') {
            if !url.is_empty() {
                out.push(Bookmark {
                    title: String::from(if title.is_empty() { url } else { title }),
                    url: String::from(url),
                });
            }
        }
    }
    out
}

pub fn save_bookmarks(list: &[Bookmark]) {
    let mut out = String::from("# Vela bookmarks (url\\ttitle)\n");
    for b in list.iter().take(64) {
        let clean_title = b.title.replace(['\t', '\n', '\r'], " ");
        let clean_url = b.url.replace(['\t', '\n', '\r'], "");
        out.push_str(&format!("{clean_url}\t{clean_title}\n"));
    }
    let _ = fs::create_dir_all(&env::home());
    let _ = fs::write_atomic(&bookmarks_path(), out.as_bytes());
}

pub fn load_history() -> Vec<Bookmark> {
    let Ok(bytes) = fs::read(&history_path()) else {
        return Vec::new();
    };
    let Ok(text) = core::str::from_utf8(&bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some((url, title)) = l.split_once('\t') {
            if !url.is_empty() {
                out.push(Bookmark {
                    title: String::from(if title.is_empty() { url } else { title }),
                    url: String::from(url),
                });
            }
        }
    }
    out
}

pub fn record_history(history: &mut Vec<Bookmark>, url: &str, title: &str) {
    if url.starts_with("vela://") || url.is_empty() {
        return;
    }
    history.retain(|h| h.url != url);
    history.insert(
        0,
        Bookmark {
            title: String::from(if title.is_empty() { url } else { title }),
            url: String::from(url),
        },
    );
    history.truncate(100);

    let mut out = String::from("# Vela history (url\\ttitle)\n");
    for h in history.iter() {
        let clean_title = h.title.replace(['\t', '\n', '\r'], " ");
        let clean_url = h.url.replace(['\t', '\n', '\r'], "");
        out.push_str(&format!("{clean_url}\t{clean_title}\n"));
    }
    let _ = fs::create_dir_all(&env::home());
    let _ = fs::write_atomic(&history_path(), out.as_bytes());
}

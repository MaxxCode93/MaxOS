//! # maxos-i18n — interface languages for MaxOS
//!
//! A pure library (`no_std` + `alloc`, no syscalls, no dependencies). The **key is the English
//! text** (gettext style): English needs no catalogue, and a text with no translation is shown
//! in English, so a missing entry is never a blank or a crash.
//!
//! * [`tr`] / [`tr_in`] look a key up and return a `&str` (no allocation), so they drop into
//!   every `&str` parameter of `maxos-ui`: `b.heading(tr("Layout"))`.
//! * [`format`] / [`tr_fmt`] fill `{0}`..`{9}` holes for texts built from data. Use a hole,
//!   never `format!`, so the translator controls the word order: `"{0} of {1} free"`.
//! * Plurals are two keys (`"1 file"`, `"{0} files"`); there is no plural machinery.
//! * Catalogues are static tables sorted by key (byte order) and searched by bisection; the
//!   tests in `tests/catalog.rs` check order, uniqueness and that every translation keeps the
//!   holes of its key.
//! * The current language is a process-wide atomic ([`set`], [`current`]). Every process has
//!   its own copy: each app sets it once at start-up from the desktop setting.
//!
//! ```
//! use maxos_i18n::{Lang, tr_in, format};
//! assert_eq!(tr_in(Lang::En, "Layout"), "Layout");
//! assert_eq!(tr_in(Lang::Es, "Layout"), "Distribución de teclado");
//! assert_eq!(tr_in(Lang::Es, "No such text"), "No such text"); // falls back to English
//! assert_eq!(format("{1} of {0}", &["10", "3"]), "3 of 10");
//! ```

#![no_std]

extern crate alloc;

use alloc::string::String;
use core::sync::atomic::{AtomicU8, Ordering};

mod es;

pub use es::ES;

/// A supported interface language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lang {
    /// English: the key language, no catalogue.
    #[default]
    En,
    /// Spanish (neutral).
    Es,
}

impl Lang {
    /// Every shipped language, in the order a selector shows them.
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Es];

    /// Lower-case identifier used in settings and the preferences file (`"en"`, `"es"`).
    pub const fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
        }
    }

    /// The language's own name, for the selector (never translated).
    pub const fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Es => "Espa\u{f1}ol",
        }
    }

    /// Parses an exact lower-case code; anything else is `None` (the caller keeps its default).
    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|l| l.code() == code)
    }

    fn catalog(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Lang::En => &[],
            Lang::Es => ES,
        }
    }
}

/// Translates `key` into `lang`; returns `key` itself when there is no entry.
pub fn tr_in(lang: Lang, key: &str) -> &str {
    let cat = lang.catalog();
    match cat.binary_search_by(|(k, _)| (**k).cmp(key)) {
        Ok(i) => cat[i].1,
        Err(_) => key,
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Sets this process's language.
pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// This process's language (English until [`set`] is called).
pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::Es,
        _ => Lang::En,
    }
}

/// Translates `key` into the current language.
pub fn tr(key: &str) -> &str {
    tr_in(current(), key)
}

/// Replaces `{0}`..`{9}` in `template` with `args`. A hole whose argument is missing, and any
/// other `{`, is left as written.
pub fn format(template: &str, args: &[&str]) -> String {
    let b = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 16);
    let (mut last, mut i) = (0, 0);
    while i + 2 < b.len() {
        if b[i] == b'{' && b[i + 1].is_ascii_digit() && b[i + 2] == b'}' {
            if let Some(a) = args.get((b[i + 1] - b'0') as usize) {
                out.push_str(&template[last..i]);
                out.push_str(a);
                i += 3;
                last = i;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&template[last..]);
    out
}

/// [`tr`] followed by [`format`].
pub fn tr_fmt(key: &str, args: &[&str]) -> String {
    format(tr(key), args)
}

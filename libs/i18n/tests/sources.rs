//! Checks the catalogue against the code: every `tr("…")` / `tr_fmt("…")` key in the migrated
//! sources has a Spanish entry, and every Spanish entry is used by some migrated source.
//! Add a directory to `SCANNED` when an app is migrated.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use maxos_i18n::ES;

/// Directories (relative to the repository root) whose sources are checked.
const SCANNED: &[&str] = &["user/settings/src", "user/profile/src", "user/browser/src", "libs/wm/src", "user/about/src", "user/widgets/src", "user/monitor/src", "user/terminal/src", "user/calc/src", "user/editor/src", "user/files/src", "user/compositor/src", "libs/app/src"];

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The value of a Rust string literal body (`\u{..}`, `\"`, `\\`, `\n` and `\`+newline).
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('u') => {
                assert_eq!(it.next(), Some('{'));
                let mut h = String::new();
                for d in it.by_ref() {
                    if d == '}' {
                        break;
                    }
                    h.push(d);
                }
                out.push(char::from_u32(u32::from_str_radix(&h, 16).unwrap()).unwrap());
            }
            Some('n') => out.push('\n'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('\n') => {
                while it.peek().is_some_and(|c| c.is_whitespace()) {
                    it.next();
                }
            }
            other => panic!("unsupported escape {:?} in a translation key", other),
        }
    }
    out
}

/// Keys of the `tr("…")` and `tr_fmt("…")` calls in `src` (calls with a literal only).
fn keys_in(src: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for pat in ["tr(\"", "tr_fmt(\""] {
        let mut from = 0;
        while let Some(i) = src[from..].find(pat) {
            let start = from + i;
            from = start + pat.len();
            if src[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let rest = &src[from..];
            let b = rest.as_bytes();
            let mut j = 0;
            while j < b.len() && b[j] != b'"' {
                if b[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            keys.push(unescape(&rest[..j.min(rest.len())]));
        }
    }
    keys
}

#[test]
fn key_scanner_reads_calls_and_escapes() {
    let src = "a(tr(\"One\")); x.str(\"no\"); maxos_i18n::tr(\"Two \\u{b7} \\\"q\\\"\"); tr_fmt(\"{0} files\", &[n]); tr(name); s\\\n    .tr(\"Joined \\\n     text\")";
    assert_eq!(keys_in(src), vec!["One", "Two \u{b7} \"q\"", "Joined text", "{0} files"]);
}

#[test]
fn every_key_in_the_code_has_a_spanish_entry_and_every_entry_is_used() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for d in SCANNED {
        rs_files(&root.join(d), &mut files);
    }
    assert!(!files.is_empty(), "no sources found under {:?} (run from the repository)", SCANNED);
    let mut used = BTreeSet::new();
    for f in &files {
        let src = fs::read_to_string(f).unwrap();
        used.extend(keys_in(&src));
    }
    let have: BTreeSet<&str> = ES.iter().map(|(k, _)| *k).collect();
    let missing: Vec<&String> = used.iter().filter(|k| !have.contains(k.as_str())).collect();
    let unused: Vec<&&str> = have.iter().filter(|k| !used.contains(**k)).collect();
    assert!(missing.is_empty(), "keys with no Spanish entry (add them to libs/i18n/src/es.rs): {:#?}", missing);
    assert!(unused.is_empty(), "Spanish entries the code no longer uses: {:#?}", unused);
}

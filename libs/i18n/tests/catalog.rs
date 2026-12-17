use maxos_i18n::{ES, Lang, current, format, set, tr, tr_fmt, tr_in};

/// The `{N}` holes of a text, sorted.
fn holes(s: &str) -> Vec<String> {
    let b = s.as_bytes();
    let mut v = Vec::new();
    for i in 0..b.len().saturating_sub(2) {
        if b[i] == b'{' && b[i + 1].is_ascii_digit() && b[i + 2] == b'}' {
            v.push(s[i..i + 3].to_string());
        }
    }
    v.sort();
    v
}

#[test]
fn catalogue_is_sorted_and_unique() {
    for w in ES.windows(2) {
        assert!(w[0].0 < w[1].0, "{:?} must come before {:?} (byte order, no duplicates)", w[0].0, w[1].0);
    }
}

#[test]
fn entries_are_not_empty_and_keep_their_holes() {
    for (k, v) in ES {
        assert!(!k.is_empty() && !v.is_empty(), "empty entry {:?}", k);
        assert_eq!(holes(k), holes(v), "holes of {:?} and its translation differ", k);
    }
}

#[test]
fn english_is_the_key_and_missing_keys_fall_back() {
    assert_eq!(tr_in(Lang::En, "Layout"), "Layout");
    assert_eq!(tr_in(Lang::Es, "No such text"), "No such text");
    assert_eq!(tr_in(Lang::Es, ""), "");
}

#[test]
fn spanish_lookup_finds_every_entry() {
    for (k, v) in ES {
        assert_eq!(tr_in(Lang::Es, k), *v);
    }
    assert_eq!(tr_in(Lang::Es, "Layout"), "Distribución de teclado");
}

#[test]
fn codes_round_trip() {
    for l in Lang::ALL {
        assert_eq!(Lang::from_code(l.code()), Some(l));
    }
    assert_eq!(Lang::from_code("fr"), None);
    assert_eq!(Lang::from_code("ES"), None);
    assert_eq!(Lang::from_code(""), None);
    assert_eq!(Lang::Es.native_name(), "Español");
    assert_eq!(Lang::default(), Lang::En);
}

#[test]
fn format_fills_holes() {
    assert_eq!(format("{0} of {1} free", &["3", "10"]), "3 of 10 free");
    assert_eq!(format("{1}{0}", &["a", "b"]), "ba");
    assert_eq!(format("{0}{0}", &["x"]), "xx");
    assert_eq!(format("{0}", &["x"]), "x");
    assert_eq!(format("no holes", &["x"]), "no holes");
    assert_eq!(format("", &[]), "");
}

#[test]
fn format_leaves_what_it_cannot_fill() {
    assert_eq!(format("{2} and {0}", &["a"]), "{2} and a");
    assert_eq!(format("{} {x} {10}", &["a"]), "{} {x} {10}");
    assert_eq!(format("{", &["a"]), "{");
    assert_eq!(format("{0", &["a"]), "{0");
}

#[test]
fn format_keeps_utf8_intact() {
    assert_eq!(format("¿{0}? ñ {1}", &["año", "€"]), "¿año? ñ €");
    assert_eq!(format("é{0}é", &["ü"]), "éüé");
}

#[test]
fn the_current_language_switches_tr() {
    assert_eq!(current(), Lang::En, "English until set");
    assert_eq!(tr("Try it"), "Try it");
    set(Lang::Es);
    assert_eq!(current(), Lang::Es);
    assert_eq!(tr("Try it"), "Pruébalo");
    assert_eq!(tr_fmt("{0} files", &["4"]), "4 files");
    set(Lang::En);
    assert_eq!(tr("Try it"), "Try it");
}

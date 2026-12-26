//! Maquetado de texto y color de sintaxis. No dibuja nada: se prueba en el host.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Normal,
    Bold,
    Mono,
}

/// Un trozo de texto ya colocado.
#[derive(Debug)]
pub struct Run {
    pub x: f32,
    pub line: usize,
    pub text: String,
    pub face: Face,
}

#[derive(Debug)]
pub struct Layout {
    pub runs: Vec<Run>,
    pub lines: usize,
    /// Donde acaba la última línea (para el cursor).
    pub end_x: f32,
    /// Ancho de la línea más larga.
    pub width: f32,
}

/// Separa `**negrita**` y `` `código` `` dentro de una línea.
pub fn spans(line: &str) -> Vec<(&str, Face)> {
    let mut out = Vec::new();
    let mut rest = line;
    let mut face = Face::Normal;
    loop {
        let bold = rest.find("**");
        match rest.find('`') {
            Some(c) if bold.is_none_or(|b| c < b) => {
                let Some(len) = rest[c + 1..].find('`') else {
                    break;
                };
                out.push((&rest[..c], face));
                out.push((&rest[c + 1..c + 1 + len], Face::Mono));
                rest = &rest[c + len + 2..];
            }
            _ => {
                let Some(b) = bold else {
                    break;
                };
                out.push((&rest[..b], face));
                face = if face == Face::Bold {
                    Face::Normal
                } else {
                    Face::Bold
                };
                rest = &rest[b + 2..];
            }
        }
    }
    out.push((rest, face));
    out.retain(|(s, _)| !s.is_empty());
    out
}

/// Parte `src` en líneas de como mucho `max` de ancho, según `width`.
pub fn wrap(src: &str, max: f32, markdown: bool, width: impl Fn(&str, Face) -> f32) -> Layout {
    let mut out = Layout {
        runs: Vec::new(),
        lines: 1,
        end_x: 0.0,
        width: 0.0,
    };
    let (mut line, mut x) = (0usize, 0.0f32);
    for (n, raw) in src.split('\n').enumerate() {
        if n > 0 {
            line += 1;
            x = 0.0;
        }
        let mut base = Face::Normal;
        let mut parts = Vec::new();
        if markdown {
            let t = raw.trim_start();
            if t.starts_with('#') {
                base = Face::Bold;
                parts = spans(t.trim_start_matches('#').trim_start());
            } else if let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                parts.push(("• ", Face::Normal));
                parts.extend(spans(item));
            } else {
                parts = spans(raw);
            }
        } else {
            parts = vec![(raw, Face::Normal)];
        }
        for (span, face) in parts {
            let face = if face == Face::Normal { base } else { face };
            for mut word in span.split_inclusive(' ') {
                loop {
                    let fits = x + width(word.trim_end(), face) <= max;
                    if !fits && x > 0.0 {
                        line += 1;
                        x = 0.0;
                        continue;
                    }
                    let mut cut = word.len();
                    if !fits {
                        // Palabra más ancha que la línea: se parte por letras.
                        cut = 0;
                        for (i, c) in word.char_indices() {
                            let end = i + c.len_utf8();
                            if cut > 0 && width(&word[..end], face) > max {
                                break;
                            }
                            cut = end;
                        }
                    }
                    let piece = &word[..cut];
                    out.runs.push(Run {
                        x,
                        line,
                        text: String::from(piece),
                        face,
                    });
                    out.width = out.width.max(x + width(piece.trim_end(), face));
                    x += width(piece, face);
                    if cut == word.len() {
                        break;
                    }
                    word = &word[cut..];
                    line += 1;
                    x = 0.0;
                }
            }
        }
    }
    out.lines = line + 1;
    out.end_x = x;
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Plain,
    Keyword,
    Func,
    Str,
    Comment,
}

const KEYWORDS: &str = "fn let mut pub struct enum impl trait use mod const static if else match \
    for while loop in return break continue self Self as ref move async await unsafe where type \
    crate super true false def class import from elif try except finally with lambda None True \
    False pass yield and or not is int char void float double bool long short unsigned signed \
    sizeof typedef switch case default function var new this null undefined export extends then \
    fi do done esac local";

/// Colorea una línea de código.
pub fn highlight(line: &str, lang: &str) -> Vec<(String, Ink)> {
    let hash = matches!(
        lang,
        "python" | "py" | "sh" | "bash" | "shell" | "toml" | "yaml" | "ruby" | "powershell"
    );
    let rust = matches!(lang, "rust" | "rs");
    let mut out: Vec<(String, Ink)> = Vec::new();
    let mut i = 0;
    while let Some(c) = line[i..].chars().next() {
        let rest = &line[i..];
        let mut len = c.len_utf8();
        let mut ink = Ink::Plain;
        if (hash && c == '#') || (!hash && rest.starts_with("//")) {
            len = rest.len();
            ink = Ink::Comment;
        } else if c == '"' || c == '\'' {
            let mut escaped = false;
            for (j, d) in rest.char_indices().skip(1) {
                if d == c && !escaped {
                    // En Rust una comilla simple larga es un tiempo de vida, no texto.
                    if !(rust && c == '\'' && j > 3) {
                        len = j + 1;
                        ink = Ink::Str;
                    }
                    break;
                }
                escaped = d == '\\' && !escaped;
            }
        } else if c.is_alphanumeric() || c == '_' {
            len = rest
                .find(|d: char| !(d.is_alphanumeric() || d == '_'))
                .unwrap_or(rest.len());
            if KEYWORDS.split_whitespace().any(|k| k == &rest[..len]) {
                ink = Ink::Keyword;
            } else if !c.is_numeric() && rest[len..].starts_with('(') {
                ink = Ink::Func;
            }
        }
        match out.last_mut() {
            Some((text, last)) if *last == ink => text.push_str(&rest[..len]),
            _ => out.push((String::from(&rest[..len]), ink)),
        }
        i += len;
    }
    out
}

/// Código coloreado y partido en filas de `cols` columnas.
pub fn code_lines(src: &str, lang: &str, cols: usize) -> Vec<Vec<(String, Ink)>> {
    let cols = cols.max(8);
    let mut rows = Vec::new();
    for line in src.split('\n') {
        let line = line.replace('\t', "    ");
        let mut row = Vec::new();
        let mut used = 0;
        for (text, ink) in highlight(&line, lang) {
            let mut part = String::new();
            for c in text.chars() {
                if used == cols {
                    if !part.is_empty() {
                        row.push((core::mem::take(&mut part), ink));
                    }
                    rows.push(core::mem::take(&mut row));
                    used = 0;
                }
                part.push(c);
                used += 1;
            }
            row.push((part, ink));
        }
        rows.push(row);
    }
    rows
}

/// Nombre de archivo que encabeza un bloque de código, como en el mockup.
pub fn file_name(lang: &str) -> &str {
    match lang {
        "rust" | "rs" => "main.rs",
        "python" | "py" => "main.py",
        "c" => "main.c",
        "cpp" | "c++" => "main.cpp",
        "javascript" | "js" => "main.js",
        "sh" | "bash" | "shell" => "script.sh",
        "toml" => "Cargo.toml",
        other => other,
    }
}

//! Lightweight DOM, CSS and visual layout engine for Vela (Hito W-B3).

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use maxos_gfx::{Canvas, Color, Filter, GlyphCache, Point, Rect, Surface, TextStyle, draw_text, measure};
use maxos_html::Page;
use maxos_html::tokenizer::{Sink, Tag, Tokenizer};
use maxos_html::url::{self, Url};
use maxos_ui::Theme;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub display: Display,
    pub color: Option<Color>,
    pub bg: Option<Color>,
    pub font_size: f32,
    pub bold: bool,
    pub mono: bool,
    pub underline: bool,
    pub align: TextAlign,
    pub margin_top: i32,
    pub margin_bottom: i32,
    pub padding: i32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            color: None,
            bg: None,
            font_size: 14.0,
            bold: false,
            mono: false,
            underline: false,
            align: TextAlign::Left,
            margin_top: 0,
            margin_bottom: 0,
            padding: 0,
        }
    }
}

pub enum DomNode {
    Element {
        tag: String,
        id: String,
        classes: Vec<String>,
        href: Option<String>,
        src: Option<String>,
        alt: Option<String>,
        inline_style: String,
        children: Vec<DomNode>,
    },
    Text(String),
}

pub(crate) struct CssRule {
    selector: String,
    decls: String,
}

pub struct Document {
    pub root: DomNode,
    pub rules: Vec<CssRule>,
}

struct DomBuilder {
    stack: Vec<DomNode>,
    rules: Vec<CssRule>,
    in_style: bool,
    style_buf: String,
    skip_depth: usize,
    node_count: usize,
}

const MAX_NODES: usize = 12_000;

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta"
            | "param" | "source" | "track" | "wbr"
    )
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html" | "body" | "div" | "section" | "article" | "header" | "footer" | "main" | "nav"
            | "aside" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li"
            | "blockquote" | "pre" | "hr" | "table" | "tr" | "figure" | "figcaption" | "form"
    )
}

impl Sink for DomBuilder {
    fn text(&mut self, s: &str) {
        if self.skip_depth > 0 {
            return;
        }
        if self.in_style {
            if self.style_buf.len() < 32 * 1024 {
                self.style_buf.push_str(s);
            }
            return;
        }
        if self.node_count >= MAX_NODES || s.is_empty() {
            return;
        }
        if let Some(DomNode::Element { children, .. }) = self.stack.last_mut() {
            if let Some(DomNode::Text(prev)) = children.last_mut() {
                prev.push_str(s);
            } else {
                self.node_count += 1;
                children.push(DomNode::Text(String::from(s)));
            }
        }
    }

    fn tag(&mut self, t: &Tag) {
        let name = t.name.as_str();
        if t.end {
            if matches!(name, "script" | "noscript" | "svg") {
                self.skip_depth = self.skip_depth.saturating_sub(1);
                return;
            }
            if name == "style" {
                self.in_style = false;
                parse_stylesheet(&self.style_buf, &mut self.rules);
                self.style_buf.clear();
                return;
            }
            if self.skip_depth > 0 {
                return;
            }
            // Pop until matching tag (bounded by stack > 1 so root stays)
            if let Some(pos) = self.stack.iter().rposition(|n| {
                matches!(n, DomNode::Element { tag, .. } if tag == name)
            }) {
                if pos > 0 {
                    while self.stack.len() > pos {
                        let node = self.stack.pop().unwrap();
                        if let Some(DomNode::Element { children, .. }) = self.stack.last_mut() {
                            children.push(node);
                        }
                    }
                }
            }
            return;
        }

        if matches!(name, "script" | "noscript" | "svg") {
            if !t.self_closing {
                self.skip_depth += 1;
            }
            return;
        }
        if name == "style" {
            if !t.self_closing {
                self.in_style = true;
                self.style_buf.clear();
            }
            return;
        }
        if self.skip_depth > 0 || self.node_count >= MAX_NODES {
            return;
        }

        let id = t.value("id").map(String::from).unwrap_or_default();
        let classes = t
            .value("class")
            .map(|c| c.split_whitespace().map(String::from).collect())
            .unwrap_or_default();
        let href = t.value("href").map(String::from);
        let src = t.value("src").map(String::from);
        let alt = t.value("alt").map(String::from);
        let inline_style = t.value("style").map(String::from).unwrap_or_default();

        let elem = DomNode::Element {
            tag: String::from(name),
            id,
            classes,
            href,
            src,
            alt,
            inline_style,
            children: Vec::new(),
        };
        self.node_count += 1;

        if t.self_closing || is_void_tag(name) {
            if let Some(DomNode::Element { children, .. }) = self.stack.last_mut() {
                children.push(elem);
            }
        } else {
            self.stack.push(elem);
        }
    }
}

pub fn parse_html(html: &str) -> Document {
    let root = DomNode::Element {
        tag: String::from("document"),
        id: String::new(),
        classes: Vec::new(),
        href: None,
        src: None,
        alt: None,
        inline_style: String::new(),
        children: Vec::new(),
    };
    let mut b = DomBuilder {
        stack: alloc::vec![root],
        rules: Vec::new(),
        in_style: false,
        style_buf: String::new(),
        skip_depth: 0,
        node_count: 1,
    };
    let mut tok = Tokenizer::new();
    tok.feed(html, &mut b);
    tok.finish(&mut b);

    while b.stack.len() > 1 {
        let node = b.stack.pop().unwrap();
        if let Some(DomNode::Element { children, .. }) = b.stack.last_mut() {
            children.push(node);
        }
    }

    Document {
        root: b.stack.pop().unwrap(),
        rules: b.rules,
    }
}

fn parse_stylesheet(css: &str, out: &mut Vec<CssRule>) {
    // Strip /* ... */ comments
    let mut clean = String::with_capacity(css.len());
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            if let Some(ch) = css[i..].chars().next() {
                clean.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    for part in clean.split('}') {
        let Some((sel_raw, decls)) = part.split_once('{') else {
            continue;
        };
        if sel_raw.trim_start().starts_with('@') {
            continue;
        }
        for sel in sel_raw.split(',') {
            let s = sel.trim();
            if !s.is_empty() && out.len() < 256 {
                out.push(CssRule {
                    selector: String::from(s),
                    decls: String::from(decls.trim()),
                });
            }
        }
    }
}

fn parse_hex_byte(s: &str) -> Option<u8> {
    u8::from_str_radix(s, 16).ok()
}

fn parse_color(raw: &str) -> Option<Color> {
    let s = raw.trim().to_ascii_lowercase();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 3 {
            let b = hex.as_bytes();
            let r = parse_hex_byte(&format!("{}{}", b[0] as char, b[0] as char))?;
            let g = parse_hex_byte(&format!("{}{}", b[1] as char, b[1] as char))?;
            let bl = parse_hex_byte(&format!("{}{}", b[2] as char, b[2] as char))?;
            return Some(Color::rgb(r, g, bl));
        }
        if hex.len() >= 6 {
            let r = parse_hex_byte(&hex[0..2])?;
            let g = parse_hex_byte(&hex[2..4])?;
            let b = parse_hex_byte(&hex[4..6])?;
            return Some(Color::rgb(r, g, b));
        }
    }
    if let Some(inner) = s.strip_prefix("rgb(").and_then(|r| r.strip_suffix(')')) {
        let mut nums = inner.split(',').filter_map(|p| p.trim().parse::<u8>().ok());
        if let (Some(r), Some(g), Some(b)) = (nums.next(), nums.next(), nums.next()) {
            return Some(Color::rgb(r, g, b));
        }
    }
    match s.as_str() {
        "black" => Some(Color::rgb(0, 0, 0)),
        "white" => Some(Color::rgb(255, 255, 255)),
        "red" => Some(Color::rgb(220, 38, 38)),
        "green" => Some(Color::rgb(22, 163, 74)),
        "blue" => Some(Color::rgb(37, 99, 235)),
        "gray" | "grey" => Some(Color::rgb(107, 114, 128)),
        "silver" => Some(Color::rgb(203, 213, 225)),
        "navy" => Some(Color::rgb(30, 58, 138)),
        "teal" => Some(Color::rgb(13, 148, 136)),
        "aqua" | "cyan" => Some(Color::rgb(6, 182, 212)),
        "yellow" => Some(Color::rgb(234, 179, 8)),
        "orange" => Some(Color::rgb(249, 115, 22)),
        "purple" => Some(Color::rgb(147, 51, 234)),
        "maroon" => Some(Color::rgb(127, 29, 29)),
        "transparent" => Some(Color::TRANSPARENT),
        _ => None,
    }
}

fn parse_px(val: &str, base: f32) -> Option<f32> {
    let v = val.trim().to_ascii_lowercase();
    if let Some(n) = v.strip_suffix("px") {
        n.trim().parse::<f32>().ok()
    } else if let Some(n) = v.strip_suffix("rem") {
        n.trim().parse::<f32>().ok().map(|x| x * 14.0)
    } else if let Some(n) = v.strip_suffix("em") {
        n.trim().parse::<f32>().ok().map(|x| x * base)
    } else if let Ok(n) = v.parse::<f32>() {
        Some(n)
    } else {
        None
    }
}

fn apply_decls(decls: &str, st: &mut Style) {
    for item in decls.split(';') {
        let Some((k, v)) = item.split_once(':') else {
            continue;
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        match k.as_str() {
            "display" => match v.to_ascii_lowercase().as_str() {
                "none" => st.display = Display::None,
                "block" | "flex" | "grid" => st.display = Display::Block,
                "inline" | "inline-block" => st.display = Display::Inline,
                _ => {}
            },
            "color" => {
                if let Some(c) = parse_color(v) {
                    st.color = Some(c);
                }
            }
            "background-color" | "background" => {
                let first = v.split_whitespace().next().unwrap_or(v);
                if let Some(c) = parse_color(first) {
                    if c.a() > 0 {
                        st.bg = Some(c);
                    }
                }
            }
            "font-size" => {
                if let Some(px) = parse_px(v, st.font_size) {
                    st.font_size = px.clamp(10.0, 40.0);
                }
            }
            "font-weight" => {
                let vl = v.to_ascii_lowercase();
                if vl == "bold" || vl == "bolder" || vl.parse::<u16>().is_ok_and(|n| n >= 600) {
                    st.bold = true;
                } else if vl == "normal" {
                    st.bold = false;
                }
            }
            "text-align" => match v.to_ascii_lowercase().as_str() {
                "center" => st.align = TextAlign::Center,
                "right" => st.align = TextAlign::Right,
                "left" => st.align = TextAlign::Left,
                _ => {}
            },
            "margin" => {
                if let Some(px) = v.split_whitespace().next().and_then(|x| parse_px(x, 14.0)) {
                    let p = (px as i32).clamp(0, 48);
                    st.margin_top = p;
                    st.margin_bottom = p;
                }
            }
            "margin-top" => {
                if let Some(px) = parse_px(v, 14.0) {
                    st.margin_top = (px as i32).clamp(0, 48);
                }
            }
            "margin-bottom" => {
                if let Some(px) = parse_px(v, 14.0) {
                    st.margin_bottom = (px as i32).clamp(0, 48);
                }
            }
            "padding" => {
                if let Some(px) = v.split_whitespace().next().and_then(|x| parse_px(x, 14.0)) {
                    st.padding = (px as i32).clamp(0, 32);
                }
            }
            _ => {}
        }
    }
}

fn selector_matches(sel: &str, tag: &str, id: &str, classes: &[String]) -> bool {
    if let Some(c) = sel.strip_prefix('.') {
        return classes.iter().any(|x| x == c);
    }
    if let Some(i) = sel.strip_prefix('#') {
        return !id.is_empty() && id == i;
    }
    sel == tag
}

fn compute_style(
    tag: &str,
    id: &str,
    classes: &[String],
    inline: &str,
    has_href: bool,
    parent: &Style,
    rules: &[CssRule],
) -> Style {
    let mut st = Style {
        display: if is_block_tag(tag) { Display::Block } else { Display::Inline },
        color: parent.color,
        bg: None,
        font_size: parent.font_size,
        bold: parent.bold,
        mono: parent.mono,
        underline: parent.underline,
        align: parent.align,
        margin_top: 0,
        margin_bottom: 0,
        padding: 0,
    };

    // User-agent defaults
    match tag {
        "head" | "title" | "meta" | "link" | "style" | "script" | "template" => {
            st.display = Display::None;
        }
        "h1" => { st.font_size = 26.0; st.bold = true; st.margin_top = 12; st.margin_bottom = 8; }
        "h2" => { st.font_size = 21.0; st.bold = true; st.margin_top = 10; st.margin_bottom = 6; }
        "h3" => { st.font_size = 17.5; st.bold = true; st.margin_top = 8; st.margin_bottom = 5; }
        "h4" | "h5" | "h6" => { st.font_size = 15.0; st.bold = true; st.margin_top = 6; st.margin_bottom = 4; }
        "p" | "ul" | "ol" => { st.margin_top = 6; st.margin_bottom = 8; }
        "li" => { st.margin_top = 2; st.margin_bottom = 2; }
        "blockquote" => { st.margin_top = 8; st.margin_bottom = 8; st.padding = 10; }
        "pre" => { st.mono = true; st.margin_top = 8; st.margin_bottom = 8; st.padding = 10; }
        "code" | "kbd" | "tt" => { st.mono = true; }
        "b" | "strong" | "th" => { st.bold = true; }
        "a" if has_href => { st.underline = true; }
        _ => {}
    }

    for r in rules {
        if selector_matches(&r.selector, tag, id, classes) {
            apply_decls(&r.decls, &mut st);
        }
    }
    if !inline.is_empty() {
        apply_decls(inline, &mut st);
    }
    st
}

pub enum PaintItem {
    RectFill { rect: Rect, color: Color, radius: f32 },
    RectStroke { rect: Rect, color: Color, radius: f32 },
    ImageBox { rect: Rect, surface: Arc<Surface<'static>> },
    TextRun {
        pos: Point,
        text: String,
        color: Color,
        size: f32,
        mono: bool,
        underline_w: i32,
    },
}

#[derive(Clone)]
pub struct LinkHit {
    pub rect: Rect,
    pub href: String,
}

pub struct LayoutDoc {
    pub page_bg: Option<Color>,
    pub content_h: i32,
    pub items: Vec<PaintItem>,
    pub links: Vec<LinkHit>,
}

struct Layouter<'a> {
    t: &'a Theme,
    zoom: f32,
    base_url: Option<&'a Url>,
    rules: &'a [CssRule],
    images: &'a [(String, Arc<Surface<'static>>)],
    items: Vec<PaintItem>,
    links: Vec<LinkHit>,
    page_bg: Option<Color>,
    x_left: i32,
    x_right: i32,
    cur_x: i32,
    cur_y: i32,
    line_h: i32,
    line_has_text: bool,
    list_depth: usize,
    list_index: usize,
}

impl<'a> Layouter<'a> {
    fn newline(&mut self) {
        if self.line_has_text {
            self.cur_y += self.line_h;
            self.cur_x = self.x_left;
            self.line_h = 0;
            self.line_has_text = false;
        }
    }

    fn emit_text(&mut self, raw: &str, st: &Style, href: Option<&str>) {
        let font = if st.mono { self.t.fonts.mono } else { self.t.fonts.ui };
        let col = st.color.unwrap_or(self.t.colors.text);
        let size_px = self.t.pxf(st.font_size * self.zoom);
        let ts = TextStyle::new(font, size_px, col);
        let lm = ts.line_metrics();
        let lh = ((lm.ascent - lm.descent) as i32 + self.t.px(6)).max(self.t.px(18));
        let link_col = if href.is_some() {
            st.color.unwrap_or(self.t.colors.accent)
        } else {
            col
        };
        let px_pad = self.t.px(2);

        // Collapse whitespace when not in <pre>
        let words: Vec<&str> = if st.mono {
            raw.split('\n').collect()
        } else {
            raw.split_whitespace().collect()
        };

        if st.mono && raw.contains('\n') {
            for (idx, line) in words.iter().enumerate() {
                if idx > 0 {
                    self.newline();
                }
                if line.is_empty() {
                    self.line_has_text = true;
                    self.line_h = self.line_h.max(lh);
                    continue;
                }
                let w = measure(&ts, line) as i32;
                let base = self.cur_y + lm.ascent as i32 + px_pad;
                self.items.push(PaintItem::TextRun {
                    pos: Point::new(self.cur_x, base),
                    text: String::from(*line),
                    color: link_col,
                    size: size_px,
                    mono: true,
                    underline_w: if st.underline { w } else { 0 },
                });
                self.cur_x += w;
                self.line_h = self.line_h.max(lh);
                self.line_has_text = true;
            }
            return;
        }

        for word in words {
            let space_w = if self.line_has_text {
                measure(&ts, " ") as i32
            } else {
                0
            };
            let ww = measure(&ts, word) as i32;
            if self.line_has_text && self.cur_x + space_w + ww > self.x_right {
                self.newline();
            }
            let draw_x = if self.line_has_text {
                self.cur_x + space_w
            } else {
                self.cur_x
            };
            let base = self.cur_y + lm.ascent as i32 + px_pad;
            self.items.push(PaintItem::TextRun {
                pos: Point::new(draw_x, base),
                text: String::from(word),
                color: link_col,
                size: size_px,
                mono: st.mono,
                underline_w: if st.underline || href.is_some() { ww } else { 0 },
            });
            if let Some(h) = href {
                self.links.push(LinkHit {
                    rect: Rect::new(draw_x, self.cur_y, ww.max(4), lh),
                    href: String::from(h),
                });
            }
            self.cur_x = draw_x + ww;
            self.line_h = self.line_h.max(lh);
            self.line_has_text = true;
        }
    }

    fn walk(&mut self, node: &DomNode, parent_st: &Style, active_href: Option<&str>) {
        match node {
            DomNode::Text(s) => {
                if !s.trim().is_empty() || (parent_st.mono && !s.is_empty()) {
                    self.emit_text(s, parent_st, active_href);
                }
            }
            DomNode::Element {
                tag,
                id,
                classes,
                href,
                src,
                alt,
                inline_style,
                children,
            } => {
                let st = compute_style(
                    tag,
                    id,
                    classes,
                    inline_style,
                    href.is_some(),
                    parent_st,
                    self.rules,
                );
                if st.display == Display::None {
                    return;
                }
                if tag == "body" {
                    if let Some(bg) = st.bg {
                        self.page_bg = Some(bg);
                    }
                }
                if tag == "br" {
                    self.line_has_text = true;
                    self.line_h = self.line_h.max(self.t.px(18));
                    self.newline();
                    return;
                }
                if tag == "hr" {
                    self.newline();
                    self.cur_y += self.t.px(8);
                    let r = Rect::new(self.x_left, self.cur_y, (self.x_right - self.x_left).max(16), self.t.px(1));
                    self.items.push(PaintItem::RectFill {
                        rect: r,
                        color: self.t.colors.border_strong,
                        radius: 0.0,
                    });
                    self.cur_y += self.t.px(10);
                    return;
                }
                if tag == "img" {
                    let resolved_src = src.as_deref().and_then(|s| resolve_url(self.base_url, s));
                    if let Some(ref rurl) = resolved_src {
                        if let Some((_, surf)) = self.images.iter().find(|(u, _)| u == rurl) {
                            let max_w = (self.x_right - self.x_left).max(self.t.px(64));
                            let nat_w = (surf.width() as f32 * self.zoom) as i32;
                            let dw = nat_w.clamp(self.t.px(16), max_w);
                            let dh = ((dw as i64 * surf.height() as i64) / (surf.width().max(1) as i64)) as i32;
                            let dh = dh.clamp(self.t.px(12), self.t.px(1200));
                            self.newline();
                            let r = Rect::new(self.x_left, self.cur_y + self.t.px(4), dw, dh);
                            self.items.push(PaintItem::ImageBox {
                                rect: r,
                                surface: surf.clone(),
                            });
                            self.cur_y += dh + self.t.px(10);
                            return;
                        }
                    }
                    let label = alt.as_deref().unwrap_or("[image]");
                    let card_w = ((self.x_right - self.x_left) / 2).clamp(self.t.px(120), self.t.px(320));
                    let card_h = self.t.px(32);
                    self.newline();
                    let r = Rect::new(self.cur_x, self.cur_y + self.t.px(4), card_w, card_h);
                    self.items.push(PaintItem::RectFill {
                        rect: r,
                        color: self.t.colors.surface,
                        radius: self.t.pxf(6.0),
                    });
                    self.items.push(PaintItem::RectStroke {
                        rect: r,
                        color: self.t.colors.border,
                        radius: self.t.pxf(6.0),
                    });
                    self.items.push(PaintItem::TextRun {
                        pos: Point::new(r.x + self.t.px(10), r.y + self.t.px(20)),
                        text: format!("[img] {label}"),
                        color: self.t.colors.text_dim,
                        size: self.t.pxf(12.0 * self.zoom),
                        mono: false,
                        underline_w: 0,
                    });
                    self.cur_y += card_h + self.t.px(10);
                    return;
                }

                let resolved_href = href.as_deref().and_then(|h| {
                    if h.starts_with('#') {
                        None
                    } else if let Some(u) = url::link(self.base_url, h) {
                        Some(format!("{}", u))
                    } else {
                        Some(String::from(h))
                    }
                });
                let next_href = resolved_href.as_deref().or(active_href);

                let is_block = st.display == Display::Block;
                let prev_left = self.x_left;
                let prev_right = self.x_right;

                if is_block {
                    self.newline();
                    self.cur_y += self.t.px(st.margin_top);
                }

                let start_y = self.cur_y;
                let bg_idx = if is_block && (st.bg.is_some() || tag == "pre" || tag == "blockquote") && tag != "body" {
                    let idx = self.items.len();
                    self.items.push(PaintItem::RectFill {
                        rect: Rect::EMPTY,
                        color: Color::TRANSPARENT,
                        radius: self.t.pxf(8.0),
                    });
                    Some(idx)
                } else {
                    None
                };

                if is_block && st.padding > 0 {
                    let p = self.t.px(st.padding);
                    self.x_left += p;
                    self.x_right = (self.x_right - p).max(self.x_left + self.t.px(40));
                    self.cur_x = self.x_left;
                    self.cur_y += p;
                }

                if tag == "ul" || tag == "ol" {
                    self.list_depth += 1;
                    self.list_index = if tag == "ol" { 1 } else { 0 };
                    self.x_left += self.t.px(18);
                    self.cur_x = self.x_left;
                } else if tag == "li" {
                    let marker = if self.list_index > 0 {
                        let m = format!("{}. ", self.list_index);
                        self.list_index += 1;
                        m
                    } else {
                        String::from("\u{2022} ")
                    };
                    self.emit_text(&marker, &st, None);
                }

                for ch in children {
                    self.walk(ch, &st, next_href);
                }

                if tag == "ul" || tag == "ol" {
                    self.list_depth = self.list_depth.saturating_sub(1);
                }

                if is_block {
                    self.newline();
                    if st.padding > 0 {
                        self.cur_y += self.t.px(st.padding);
                    }
                    if let Some(idx) = bg_idx {
                        let col = st.bg.unwrap_or(self.t.colors.surface);
                        let rect = Rect::new(prev_left, start_y, (prev_right - prev_left).max(16), (self.cur_y - start_y).max(8));
                        self.items[idx] = PaintItem::RectFill {
                            rect,
                            color: col,
                            radius: self.t.pxf(8.0),
                        };
                        if tag == "blockquote" {
                            self.items.push(PaintItem::RectFill {
                                rect: Rect::new(prev_left, start_y, self.t.px(4), (self.cur_y - start_y).max(8)),
                                color: self.t.colors.accent,
                                radius: self.t.pxf(2.0),
                            });
                        }
                    }
                    self.x_left = prev_left;
                    self.x_right = prev_right;
                    self.cur_x = self.x_left;
                    self.cur_y += self.t.px(st.margin_bottom);
                } else if tag == "td" || tag == "th" {
                    self.emit_text("  ", &st, None);
                }
            }
        }
    }
}

pub fn collect_image_urls(doc: &Document, base_url: Option<&Url>) -> Vec<String> {
    fn walk_imgs(node: &DomNode, base_url: Option<&Url>, out: &mut Vec<String>) {
        if out.len() >= 16 {
            return;
        }
        if let DomNode::Element { tag, src, children, .. } = node {
            if tag == "img" {
                if let Some(s) = src.as_deref() {
                    if let Some(u) = resolve_url(base_url, s) {
                        if !out.iter().any(|x| x == &u) {
                            out.push(u);
                        }
                    }
                }
            }
            for ch in children {
                walk_imgs(ch, base_url, out);
            }
        }
    }
    let mut out = Vec::new();
    walk_imgs(&doc.root, base_url, &mut out);
    out
}

fn resolve_url(base_url: Option<&Url>, raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with("data:") || s.starts_with('#') {
        return None;
    }
    if s.starts_with('/') || s.starts_with("file://") {
        if let Some(base) = base_url {
            return url::link(Some(base), s).map(|u| format!("{}", u));
        }
        return Some(String::from(s));
    }
    url::link(base_url, s).map(|u| format!("{}", u))
}

pub fn layout_document(
    doc: &Document,
    base_url: Option<&Url>,
    images: &[(String, Arc<Surface<'static>>)],
    width: i32,
    zoom_pct: u16,
    t: &Theme,
) -> LayoutDoc {
    let pad = t.px(28);
    let max_w = t.px(840);
    let usable = (width - pad * 2).clamp(t.px(200), max_w);
    let left = ((width - usable) / 2).max(pad);
    let right = left + usable;
    let base_st = Style {
        display: Display::Block,
        color: Some(t.colors.text),
        ..Style::default()
    };

    let mut l = Layouter {
        t,
        zoom: zoom_pct as f32 / 100.0,
        base_url,
        rules: &doc.rules,
        images,
        items: Vec::new(),
        links: Vec::new(),
        page_bg: None,
        x_left: left,
        x_right: right,
        cur_x: left,
        cur_y: t.px(24),
        line_h: 0,
        line_has_text: false,
        list_depth: 0,
        list_index: 0,
    };
    l.walk(&doc.root, &base_st, None);
    l.newline();
    LayoutDoc {
        page_bg: l.page_bg,
        content_h: l.cur_y + t.px(32),
        items: l.items,
        links: l.links,
    }
}

pub fn layout_reader(page: &Page, width: i32, zoom_pct: u16, t: &Theme) -> LayoutDoc {
    let mut html = String::from("<div>");
    if let Some(title) = &page.title {
        if !title.is_empty() {
            html.push_str("<h1>");
            html.push_str(title);
            html.push_str("</h1><hr>");
        }
    }
    for line in page.text.lines() {
        if let Some(h) = line.strip_prefix("### ") {
            html.push_str("<h3>");
            html.push_str(h);
            html.push_str("</h3>");
        } else if let Some(h) = line.strip_prefix("## ") {
            html.push_str("<h2>");
            html.push_str(h);
            html.push_str("</h2>");
        } else if let Some(h) = line.strip_prefix("# ") {
            html.push_str("<h1>");
            html.push_str(h);
            html.push_str("</h1>");
        } else if line.trim().is_empty() {
            html.push_str("<br>");
        } else {
            html.push_str("<p>");
            html.push_str(line);
            html.push_str("</p>");
        }
    }
    if !page.links.is_empty() {
        html.push_str("<hr><h3>Links</h3><ul>");
        for (n, link_url) in &page.links {
            html.push_str("<li><a href=\"");
            html.push_str(link_url);
            html.push_str("\">[");
            html.push_str(&format!("{}", n));
            html.push_str("] ");
            html.push_str(link_url);
            html.push_str("</a></li>");
        }
        html.push_str("</ul>");
    }
    html.push_str("</div>");
    let doc = parse_html(&html);
    layout_document(&doc, None, &[], width, zoom_pct, t)
}

pub fn layout_plain(text: &str, width: i32, zoom_pct: u16, t: &Theme) -> LayoutDoc {
    let mut doc = LayoutDoc {
        page_bg: None,
        content_h: 0,
        items: Vec::new(),
        links: Vec::new(),
    };
    let pad = t.px(24);
    let ts = TextStyle::new(t.fonts.mono, t.pxf(13.0 * (zoom_pct as f32 / 100.0)), t.colors.text);
    let lm = ts.line_metrics();
    let lh = ((lm.ascent - lm.descent) as i32 + t.px(4)).max(t.px(16));
    let mut y = t.px(20);
    let _ = width;
    for line in text.lines().take(2000) {
        doc.items.push(PaintItem::TextRun {
            pos: Point::new(pad, y + lm.ascent as i32),
            text: String::from(line),
            color: t.colors.text,
            size: ts.size,
            mono: true,
            underline_w: 0,
        });
        y += lh;
    }
    doc.content_h = y + t.px(24);
    doc
}

pub fn paint_layout(
    c: &mut Canvas<'_>,
    g: &mut GlyphCache,
    t: &Theme,
    doc: &LayoutDoc,
    scroll_y: i32,
    view_h: i32,
) {
    c.clear(doc.page_bg.unwrap_or(t.colors.bg));
    for item in &doc.items {
        match item {
            PaintItem::RectFill { rect, color, radius } => {
                let r = rect.translate(0, -scroll_y);
                if r.bottom() >= 0 && r.y <= view_h {
                    c.fill_rounded_rect(r, *radius, *color);
                }
            }
            PaintItem::RectStroke { rect, color, radius } => {
                let r = rect.translate(0, -scroll_y);
                if r.bottom() >= 0 && r.y <= view_h {
                    c.stroke_rounded_rect(r, *radius, t.line() as f32, *color);
                }
            }
            PaintItem::ImageBox { rect, surface } => {
                let r = rect.translate(0, -scroll_y);
                if r.bottom() >= 0 && r.y <= view_h {
                    c.blit_scaled(&surface.view(), surface.bounds(), r, Filter::Bilinear);
                }
            }
            PaintItem::TextRun { pos, text, color, size, mono, underline_w } => {
                let py = pos.y - scroll_y;
                if py >= -40 && py <= view_h + 40 {
                    let font = if *mono { t.fonts.mono } else { t.fonts.ui };
                    let ts = TextStyle::new(font, *size, *color);
                    draw_text(c, g, &ts, Point::new(pos.x, py), text);
                    if *underline_w > 0 {
                        c.fill_rect(Rect::new(pos.x, py + t.px(2), *underline_w, t.px(1)), *color);
                    }
                }
            }
        }
    }
}

//! Full HTML5 + CSS + Flexbox/Grid/Table layout & paint adapter for Vela,
//! backed by `maxos-browser-{dom,html,css,style,layout}` and `maxos-gfx`.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use maxos_browser_css as bcss;
use maxos_browser_dom::{self as dom, NodeData, NodeId};
use maxos_browser_html as bhtml;
use maxos_browser_js as bjs;
use maxos_browser_layout::{self as blayout, BoxContent, LayoutBox, TextMeasurer, WidgetKind};
use maxos_browser_paint as bpaint;
use maxos_browser_style as bstyle;
use maxos_gfx::{
    Canvas, Color, Filter, GlyphCache, Path, Point, Rect, Surface, TextStyle, draw_text, measure,
};
use maxos_html::Page;
use maxos_html::url::{self, Url};
use maxos_ui::Theme;

pub struct Document {
    pub dom: dom::Document,
    pub raw_html: Option<String>,
    pub local_path: Option<String>,
    pub inline_sheets: Vec<bcss::Stylesheet>,
    pub stylesheet_urls: Vec<String>,
    pub image_urls: Vec<(NodeId, String)>,
    pub script_urls: Vec<String>,
    pub meta_refresh: Option<String>,
}

#[derive(Clone)]
pub struct LinkHit {
    pub rect: Rect,
    pub href: String,
    pub new_tab: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Text,
    Submit,
    Checkbox,
    Radio,
    Select,
}

#[derive(Clone)]
pub struct InputHit {
    pub rect: Rect,
    pub node: NodeId,
    pub kind: InputKind,
}

pub struct FormSubmit {
    pub url: String,
    pub post_body: Option<Vec<u8>>,
}

pub struct LayoutDoc {
    pub root: LayoutBox,
    pub page_bg: Color,
    pub content_h: i32,
    pub links: Vec<LinkHit>,
    pub inputs: Vec<InputHit>,
    pub anchors: BTreeMap<String, i32>,
    pub node_images: BTreeMap<NodeId, Arc<Surface<'static>>>,
    pub bg_image_urls: Vec<String>,
    pub bg_images: BTreeMap<String, Arc<Surface<'static>>>,
}

fn resolve_url(base_url: Option<&Url>, local_path: Option<&str>, raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with("javascript:") {
        return None;
    }
    if s.starts_with('#') || s.starts_with("data:") {
        return Some(String::from(s));
    }
    if base_url.is_none() {
        if let Some(lp) = local_path {
            if !s.starts_with("http://") && !s.starts_with("https://") && !s.starts_with("file://") && !s.starts_with('/') {
                let dir = lp.strip_prefix("file://").unwrap_or(lp);
                let dir = dir.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                return Some(if dir.is_empty() { format!("/{s}") } else { format!("{dir}/{s}") });
            }
            return Some(String::from(s));
        }
    }
    if s.starts_with('/') || s.starts_with("file://") {
        if let Some(base) = base_url {
            return url::link(Some(base), s).map(|u| format!("{u}"));
        }
        return Some(String::from(s));
    }
    url::link(base_url, s).map(|u| format!("{u}"))
}

fn pick_srcset_url(srcset: &str) -> Option<&str> {
    // Take the first candidate URL in srcset ("url 1x, url2 2x").
    let first = srcset.split(',').next()?.trim();
    first.split_whitespace().next()
}

fn collect_dom_resources(
    dom_doc: &dom::Document,
    base_url: Option<&Url>,
    local_path: Option<&str>,
    inline_sheets: &mut Vec<bcss::Stylesheet>,
    stylesheet_urls: &mut Vec<String>,
    image_urls: &mut Vec<(NodeId, String)>,
    script_urls: &mut Vec<String>,
    meta_refresh: &mut Option<String>,
) {
    let base_str = base_url.map(|u| format!("{u}"));
    let len = dom_doc.len();
    for idx in 0..len {
        let nid = NodeId(idx);
        let node = dom_doc.get(nid);
        let NodeData::Element(el) = &node.data else {
            continue;
        };
        match el.tag.as_str() {
            "meta" => {
                if meta_refresh.is_none()
                    && el.attrs.get("http-equiv").is_some_and(|h| h.eq_ignore_ascii_case("refresh"))
                {
                    if let Some(content) = el.attrs.get("content") {
                        let lower = content.to_ascii_lowercase();
                        if let Some(pos) = lower.find("url=") {
                            let raw_u = content[pos + 4..].trim().trim_matches('"').trim_matches('\'');
                            if let Some(resolved) = resolve_url(base_url, local_path, raw_u) {
                                *meta_refresh = Some(resolved);
                            }
                        }
                    }
                }
            }
            "script" => {
                if let Some(src) = el.attrs.get("src") {
                    if let Some(resolved) = resolve_url(base_url, local_path, src) {
                        if !resolved.starts_with("data:") && !resolved.starts_with('#')
                            && !script_urls.iter().any(|u| u == &resolved)
                            && script_urls.len() < 32
                        {
                            script_urls.push(resolved);
                        }
                    }
                }
            }
            "style" => {
                let mut css_text = String::new();
                for &ch in &node.children {
                    if let NodeData::Text(t) = &dom_doc.get(ch).data {
                        css_text.push_str(t);
                    }
                }
                if !css_text.trim().is_empty() {
                    let sheet = match base_str.as_deref() {
                        Some(b) => bcss::parse_with_base(&css_text, b),
                        None => bcss::parse(&css_text),
                    };
                    inline_sheets.push(sheet);
                }
            }
            "link" => {
                let is_stylesheet = el
                    .attrs
                    .get("rel")
                    .is_some_and(|r| r.split_whitespace().any(|w| w.eq_ignore_ascii_case("stylesheet")));
                if is_stylesheet {
                    if let Some(href) = el.attrs.get("href") {
                        if let Some(resolved) = resolve_url(base_url, local_path, href) {
                            if !resolved.starts_with("data:") && !resolved.starts_with('#')
                                && !stylesheet_urls.iter().any(|u| u == &resolved)
                            {
                                stylesheet_urls.push(resolved);
                            }
                        }
                    }
                }
            }
            "img" => {
                let raw_src = el
                    .attrs
                    .get("src")
                    .map(String::as_str)
                    .filter(|s| !s.trim().is_empty() && !s.starts_with("data:image/svg"))
                    .or_else(|| el.attrs.get("data-src").map(String::as_str))
                    .or_else(|| {
                        el.attrs
                            .get("srcset")
                            .and_then(|ss| pick_srcset_url(ss))
                    });
                if let Some(raw) = raw_src {
                    if let Some(resolved) = resolve_url(base_url, local_path, raw) {
                        if !resolved.starts_with('#') {
                            image_urls.push((nid, resolved));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_inline_scripts(dom_doc: &dom::Document) -> Vec<String> {
    let mut scripts = Vec::new();
    let len = dom_doc.len();
    for idx in 0..len {
        let nid = NodeId(idx);
        let node = dom_doc.get(nid);
        if let NodeData::Element(el) = &node.data {
            if el.tag == "script" && !el.attrs.contains_key("src") {
                let mut code = String::new();
                for &ch in &node.children {
                    if let NodeData::Text(t) = &dom_doc.get(ch).data {
                        code.push_str(t);
                    }
                }
                if !code.trim().is_empty() {
                    scripts.push(code);
                }
            }
        }
    }
    scripts
}

pub fn parse_html_with_local(html: &str, base_url: Option<&Url>, local_path: Option<&str>) -> Document {
    let mut raw_dom = bhtml::parse(html);
    let mut inline_sheets = Vec::new();
    let mut stylesheet_urls = Vec::new();
    let mut image_urls = Vec::new();
    let mut script_urls = Vec::new();
    let mut meta_refresh = None;
    let scripts = collect_inline_scripts(&raw_dom);
    if !scripts.is_empty() {
        let url_str = base_url.map(|u| format!("{u}")).unwrap_or_else(|| String::from(local_path.unwrap_or("")));
        bjs::execute_dom_scripts(&mut raw_dom, &scripts, &url_str);
    }
    collect_dom_resources(
        &raw_dom,
        base_url,
        local_path,
        &mut inline_sheets,
        &mut stylesheet_urls,
        &mut image_urls,
        &mut script_urls,
        &mut meta_refresh,
    );
    let raw_html = if !script_urls.is_empty() && html.len() <= 2 * 1024 * 1024 {
        Some(String::from(html))
    } else {
        None
    };
    Document {
        dom: raw_dom,
        raw_html,
        local_path: local_path.map(String::from),
        inline_sheets,
        stylesheet_urls,
        image_urls,
        script_urls,
        meta_refresh,
    }
}

pub fn parse_html(html: &str, base_url: Option<&Url>) -> Document {
    parse_html_with_local(html, base_url, None)
}

fn collect_ordered_scripts(
    dom_doc: &dom::Document,
    base_url: Option<&Url>,
    local_path: Option<&str>,
    script_cache: &[(String, String)],
) -> Vec<String> {
    let mut out = Vec::new();
    let len = dom_doc.len();
    for idx in 0..len {
        let nid = NodeId(idx);
        let node = dom_doc.get(nid);
        if let NodeData::Element(el) = &node.data {
            if el.tag == "script" {
                if let Some(src) = el.attrs.get("src") {
                    if let Some(resolved) = resolve_url(base_url, local_path, src) {
                        if let Some((_, code)) = script_cache.iter().find(|(u, _)| u == &resolved) {
                            if !code.trim().is_empty() {
                                out.push(code.clone());
                            }
                        }
                    }
                } else {
                    let mut code = String::new();
                    for &ch in &node.children {
                        if let NodeData::Text(t) = &dom_doc.get(ch).data {
                            code.push_str(t);
                        }
                    }
                    if !code.trim().is_empty() {
                        out.push(code);
                    }
                }
            }
        }
    }
    out
}

pub fn apply_external_scripts(
    doc: &mut Document,
    base_url: Option<&Url>,
    script_cache: &[(String, String)],
    fallback_scripts: &[String],
) {
    let url_str = base_url
        .map(|u| format!("{u}"))
        .unwrap_or_else(|| doc.local_path.clone().unwrap_or_default());
    if let Some(raw) = &doc.raw_html {
        let mut fresh = bhtml::parse(raw);
        let ordered = collect_ordered_scripts(&fresh, base_url, doc.local_path.as_deref(), script_cache);
        if !ordered.is_empty() {
            bjs::execute_dom_scripts(&mut fresh, &ordered, &url_str);
        }
        doc.dom = fresh;
    } else if !fallback_scripts.is_empty() {
        bjs::execute_dom_scripts(&mut doc.dom, fallback_scripts, &url_str);
    } else {
        return;
    }
    doc.inline_sheets.clear();
    doc.stylesheet_urls.clear();
    doc.image_urls.clear();
    let mut dummy_scripts = Vec::new();
    let mut dummy_refresh = None;
    collect_dom_resources(
        &doc.dom,
        base_url,
        doc.local_path.as_deref(),
        &mut doc.inline_sheets,
        &mut doc.stylesheet_urls,
        &mut doc.image_urls,
        &mut dummy_scripts,
        &mut dummy_refresh,
    );
}

pub fn extract_css_imports(css_text: &str, sheet_url: &str) -> Vec<String> {
    let base = url::request(sheet_url).ok();
    let mut out = Vec::new();
    for raw in bcss::extract_imports(css_text) {
        if let Some(resolved) = resolve_url(base.as_ref(), None, &raw) {
            if !resolved.starts_with("data:") && !resolved.starts_with('#') && !out.iter().any(|u| u == &resolved) {
                out.push(resolved);
            }
        }
    }
    out
}

pub fn toggle_checkbox(dom_doc: &mut dom::Document, nid: NodeId) {
    if nid.0 >= dom_doc.len() {
        return;
    }
    if let NodeData::Element(el) = &mut dom_doc.get_mut(nid).data {
        if el.attrs.contains_key("checked") {
            el.attrs.shift_remove("checked");
        } else {
            el.attrs.insert(String::from("checked"), String::new());
        }
    }
}

pub fn select_radio(dom_doc: &mut dom::Document, nid: NodeId) {
    if nid.0 >= dom_doc.len() {
        return;
    }
    let name = match &dom_doc.get(nid).data {
        NodeData::Element(el) => el.attrs.get("name").cloned(),
        _ => None,
    };
    if let Some(rname) = name {
        for i in 0..dom_doc.len() {
            let cur = NodeId(i);
            if let NodeData::Element(el) = &mut dom_doc.get_mut(cur).data {
                if el.tag == "input"
                    && el.attrs.get("type").is_some_and(|t| t.eq_ignore_ascii_case("radio"))
                    && el.attrs.get("name").is_some_and(|n| n == &rname)
                {
                    el.attrs.shift_remove("checked");
                }
            }
        }
    }
    if let NodeData::Element(el) = &mut dom_doc.get_mut(nid).data {
        el.attrs.insert(String::from("checked"), String::new());
    }
}

pub fn cycle_select(dom_doc: &mut dom::Document, nid: NodeId) {
    if nid.0 >= dom_doc.len() {
        return;
    }
    let mut options: Vec<NodeId> = Vec::new();
    let mut stack = alloc::vec![nid];
    while let Some(cur) = stack.pop() {
        for &ch in dom_doc.get(cur).children.iter().rev() {
            stack.push(ch);
        }
        if let NodeData::Element(el) = &dom_doc.get(cur).data {
            if el.tag == "option" {
                options.push(cur);
            }
        }
    }
    if options.is_empty() {
        return;
    }
    let cur_idx = options
        .iter()
        .position(|&oid| {
            matches!(&dom_doc.get(oid).data, NodeData::Element(e) if e.attrs.contains_key("selected"))
        })
        .unwrap_or(0);
    let next_idx = (cur_idx + 1) % options.len();
    for (i, &oid) in options.iter().enumerate() {
        if let NodeData::Element(el) = &mut dom_doc.get_mut(oid).data {
            if i == next_idx {
                el.attrs.insert(String::from("selected"), String::new());
            } else {
                el.attrs.shift_remove("selected");
            }
        }
    }
    let next_val = match &dom_doc.get(options[next_idx]).data {
        NodeData::Element(el) => el.attrs.get("value").cloned().unwrap_or_else(|| {
            let mut txt = String::new();
            for &ch in &dom_doc.get(options[next_idx]).children {
                if let NodeData::Text(t) = &dom_doc.get(ch).data {
                    txt.push_str(t);
                }
            }
            String::from(txt.trim())
        }),
        _ => String::new(),
    };
    if let NodeData::Element(el) = &mut dom_doc.get_mut(nid).data {
        el.value = Some(next_val);
    }
}

pub fn collect_image_urls(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    for (_, u) in &doc.image_urls {
        if !out.iter().any(|x| x == u) {
            out.push(u.clone());
        }
    }
    out
}

struct GfxMeasurer<'a> {
    t: &'a Theme,
}

impl<'a> TextMeasurer for GfxMeasurer<'a> {
    fn text_width(&self, text: &str, px: f32, _bold: bool, family: Option<&str>) -> f32 {
        let font = match family {
            Some(f) if f.to_ascii_lowercase().contains("mono") => self.t.fonts.mono,
            _ => self.t.fonts.ui,
        };
        let ts = TextStyle::new(font, px.max(8.0), self.t.colors.text);
        measure(&ts, text)
    }

    fn line_height(&self, px: f32, family: Option<&str>) -> f32 {
        let font = match family {
            Some(f) if f.to_ascii_lowercase().contains("mono") => self.t.fonts.mono,
            _ => self.t.fonts.ui,
        };
        let ts = TextStyle::new(font, px.max(8.0), self.t.colors.text);
        let lm = ts.line_metrics();
        (lm.ascent - lm.descent + 4.0).max(px * 1.25)
    }
}

fn find_href_for_node(
    dom_doc: &dom::Document,
    mut nid: NodeId,
    base_url: Option<&Url>,
    local_path: Option<&str>,
) -> Option<(String, bool)> {
    loop {
        let node = dom_doc.get(nid);
        if let NodeData::Element(el) = &node.data {
            if el.tag == "a" {
                if let Some(href) = el.attrs.get("href") {
                    if let Some(resolved) = resolve_url(base_url, local_path, href) {
                        let new_tab = el
                            .attrs
                            .get("target")
                            .is_some_and(|t| t.eq_ignore_ascii_case("_blank"));
                        return Some((resolved, new_tab));
                    }
                }
            }
        }
        nid = node.parent?;
    }
}

fn find_input_for_node(dom_doc: &dom::Document, mut nid: NodeId) -> Option<(NodeId, InputKind)> {
    loop {
        let node = dom_doc.get(nid);
        if let NodeData::Element(el) = &node.data {
            if el.tag == "input" {
                let ty = el.attrs.get("type").map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                return match ty.as_str() {
                    "submit" | "button" => Some((nid, InputKind::Submit)),
                    "checkbox" => Some((nid, InputKind::Checkbox)),
                    "radio" => Some((nid, InputKind::Radio)),
                    "" | "text" | "search" | "url" | "email" | "password" | "number" => Some((nid, InputKind::Text)),
                    _ => None,
                };
            }
            if el.tag == "textarea" {
                return Some((nid, InputKind::Text));
            }
            if el.tag == "select" {
                return Some((nid, InputKind::Select));
            }
            if el.tag == "button" {
                let ty = el.attrs.get("type").map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                if ty != "reset" {
                    return Some((nid, InputKind::Submit));
                }
                return None;
            }
        }
        nid = node.parent?;
    }
}

fn collect_hits_and_height(
    bx: &LayoutBox,
    dom_doc: &dom::Document,
    base_url: Option<&Url>,
    local_path: Option<&str>,
    links: &mut Vec<LinkHit>,
    inputs: &mut Vec<InputHit>,
    anchors: &mut BTreeMap<String, i32>,
    max_y: &mut f32,
) {
    let bb = bx.dimensions.border_box();
    let bottom = bb.y + bb.height;
    if bottom.is_finite() && bottom > *max_y {
        *max_y = bottom;
    }
    if let Some(nid) = bx.node {
        if let NodeData::Element(el) = &dom_doc.get(nid).data {
            if let Some(id) = el.id() {
                if !id.is_empty() {
                    anchors.entry(String::from(id)).or_insert(bb.y.max(0.0) as i32);
                }
            }
            if el.tag == "a" {
                if let Some(name) = el.attrs.get("name") {
                    if !name.is_empty() {
                        anchors.entry(name.clone()).or_insert(bb.y.max(0.0) as i32);
                    }
                }
            }
        }
        if bb.width > 0.0 && bb.height > 0.0 {
            if let Some((in_nid, kind)) = find_input_for_node(dom_doc, nid) {
                if !inputs.iter().any(|h| h.node == in_nid) {
                    inputs.push(InputHit {
                        rect: Rect::new(bb.x as i32, bb.y as i32, (bb.width as i32).max(8), (bb.height as i32).max(8)),
                        node: in_nid,
                        kind,
                    });
                }
            }
        }
        if bx.dimensions.content.width > 0.0 && bx.dimensions.content.height > 0.0 {
            if matches!(bx.content, BoxContent::Text(_) | BoxContent::Image(_)) {
                if let Some((href, new_tab)) = find_href_for_node(dom_doc, nid, base_url, local_path) {
                    let cr = bx.dimensions.content;
                    links.push(LinkHit {
                        rect: Rect::new(cr.x as i32, cr.y as i32, (cr.width as i32).max(4), (cr.height as i32).max(4)),
                        href,
                        new_tab,
                    });
                }
            }
        }
    }
    for ch in &bx.children {
        collect_hits_and_height(ch, dom_doc, base_url, local_path, links, inputs, anchors, max_y);
    }
}

fn collect_bg_image_urls(
    bx: &LayoutBox,
    base_url: Option<&Url>,
    local_path: Option<&str>,
    out: &mut Vec<String>,
) {
    if let Some(bg) = bx.style.extras.as_ref().and_then(|e| e.background_image.as_ref()) {
        let raw = bg.url.trim();
        if !raw.is_empty() && !raw.starts_with("data:image/svg") && !raw.starts_with('#') {
            if let Some(resolved) = resolve_url(base_url, local_path, raw) {
                if !out.iter().any(|u| u == &resolved) {
                    out.push(resolved);
                }
            }
        }
    }
    for ch in &bx.children {
        collect_bg_image_urls(ch, base_url, local_path, out);
    }
}

pub fn layout_document(
    doc: &Document,
    base_url: Option<&Url>,
    images: &[(String, Arc<Surface<'static>>)],
    external_css: &[(String, String)],
    focused: Option<NodeId>,
    width: i32,
    view_h: i32,
    zoom_pct: u16,
    t: &Theme,
) -> LayoutDoc {
    let zoom = (zoom_pct as f32 / 100.0).max(0.5);
    let vw = (width as f32 / zoom).max(240.0);
    let vh = (view_h as f32 / zoom).max(240.0);

    let is_dark = t.colors.bg.r() < 128;
    bstyle::set_viewport_metrics(vw, vh, 1.0);
    bstyle::set_color_scheme_dark(is_dark);
    let base_str = base_url.map(|u| format!("{u}"));
    bstyle::set_document_base_url(base_str.as_deref());

    let mut sheets = Vec::with_capacity(doc.inline_sheets.len() + doc.stylesheet_urls.len());
    let mut visited_css = Vec::new();
    let mut css_stack: Vec<String> = doc.stylesheet_urls.iter().rev().cloned().collect();
    while let Some(url_str) = css_stack.pop() {
        if visited_css.iter().any(|u| u == &url_str) || visited_css.len() >= 32 {
            continue;
        }
        visited_css.push(url_str.clone());
        if let Some((_, css_text)) = external_css.iter().find(|(u, _)| u == &url_str) {
            for imp in extract_css_imports(css_text, &url_str).into_iter().rev() {
                css_stack.push(imp);
            }
            sheets.push(bcss::parse_with_base(css_text, &url_str));
        }
    }
    sheets.extend(doc.inline_sheets.iter().cloned());

    let (styles, root_dark) = bstyle::cascade_with_root_scheme(&doc.dom, &sheets, is_dark);

    let mut node_images: BTreeMap<NodeId, Arc<Surface<'static>>> = BTreeMap::new();
    let mut intrinsic_sizes: BTreeMap<NodeId, (f32, f32)> = BTreeMap::new();
    for (nid, url_str) in &doc.image_urls {
        if let Some((_, surf)) = images.iter().find(|(u, _)| u == url_str) {
            intrinsic_sizes.insert(*nid, (surf.width() as f32, surf.height() as f32));
            node_images.insert(*nid, surf.clone());
        }
    }

    let measurer = GfxMeasurer { t };
    let root = blayout::layout_document(
        &doc.dom,
        &styles,
        vw,
        vh,
        &measurer,
        &intrinsic_sizes,
        focused,
    );

    let mut links = Vec::new();
    let mut inputs = Vec::new();
    let mut anchors = BTreeMap::new();
    let mut max_y = 0.0f32;
    collect_hits_and_height(
        &root,
        &doc.dom,
        base_url,
        doc.local_path.as_deref(),
        &mut links,
        &mut inputs,
        &mut anchors,
        &mut max_y,
    );

    if (zoom - 1.0).abs() > 0.01 {
        for l in &mut links {
            l.rect = Rect::new(
                (l.rect.x as f32 * zoom) as i32,
                (l.rect.y as f32 * zoom) as i32,
                (l.rect.w as f32 * zoom) as i32,
                (l.rect.h as f32 * zoom) as i32,
            );
        }
        for ih in &mut inputs {
            ih.rect = Rect::new(
                (ih.rect.x as f32 * zoom) as i32,
                (ih.rect.y as f32 * zoom) as i32,
                (ih.rect.w as f32 * zoom) as i32,
                (ih.rect.h as f32 * zoom) as i32,
            );
        }
        for y in anchors.values_mut() {
            *y = (*y as f32 * zoom) as i32;
        }
    }

    let mut bg_image_urls = Vec::new();
    collect_bg_image_urls(&root, base_url, doc.local_path.as_deref(), &mut bg_image_urls);
    let mut bg_images: BTreeMap<String, Arc<Surface<'static>>> = BTreeMap::new();
    for bg_u in &bg_image_urls {
        if let Some((_, surf)) = images.iter().find(|(u, _)| u == bg_u) {
            bg_images.insert(bg_u.clone(), surf.clone());
        }
    }

    let default_bg = if root_dark {
        let (r, g, b) = bstyle::ua_default_canvas_color();
        Color::rgb(r, g, b)
    } else {
        Color::WHITE
    };
    let page_bg = find_page_bg(&root).unwrap_or(default_bg);

    LayoutDoc {
        root,
        page_bg,
        content_h: (max_y * zoom) as i32 + t.px(32),
        links,
        inputs,
        anchors,
        node_images,
        bg_image_urls,
        bg_images,
    }
}

fn encode_form_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            b' ' => out.push('+'),
            _ => {
                let _ = core::fmt::Write::write_fmt(&mut out, format_args!("%{:02X}", b));
            }
        }
    }
    out
}

pub fn build_form_submit(dom_doc: &dom::Document, control: NodeId, base_url: Option<&Url>) -> Option<FormSubmit> {
    let mut cur = Some(control);
    let mut form_id = None;
    while let Some(nid) = cur {
        let node = dom_doc.get(nid);
        if let NodeData::Element(el) = &node.data {
            if el.tag == "form" {
                form_id = Some(nid);
                break;
            }
        }
        cur = node.parent;
    }
    let form_nid = form_id?;
    let NodeData::Element(form_el) = &dom_doc.get(form_nid).data else {
        return None;
    };
    let is_post = form_el
        .attrs
        .get("method")
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("post"));
    let raw_action = form_el.attrs.get("action").map(String::as_str).unwrap_or("");
    let action_url = if raw_action.is_empty() {
        base_url.map(|u| format!("{u}"))?
    } else {
        resolve_url(base_url, None, raw_action)?
    };

    let mut params: Vec<String> = Vec::new();
    let mut stack = alloc::vec![form_nid];
    while let Some(nid) = stack.pop() {
        let node = dom_doc.get(nid);
        for &ch in node.children.iter().rev() {
            stack.push(ch);
        }
        let NodeData::Element(el) = &node.data else {
            continue;
        };
        if el.tag == "input" || el.tag == "textarea" || el.tag == "select" {
            let Some(name) = el.attrs.get("name").filter(|n| !n.is_empty()) else {
                continue;
            };
            let ty = el.attrs.get("type").map(|s| s.to_ascii_lowercase()).unwrap_or_default();
            if matches!(ty.as_str(), "submit" | "button" | "reset" | "file" | "image") {
                continue;
            }
            if matches!(ty.as_str(), "checkbox" | "radio") && !el.attrs.contains_key("checked") {
                continue;
            }
            let val = if el.tag == "select" {
                el.current_value().map(String::from).unwrap_or_else(|| {
                    let mut first_opt = None;
                    let mut sel_opt = None;
                    for &ch in &node.children {
                        if let NodeData::Element(oel) = &dom_doc.get(ch).data {
                            if oel.tag == "option" {
                                let ov = oel.attrs.get("value").cloned().unwrap_or_default();
                                if first_opt.is_none() {
                                    first_opt = Some(ov.clone());
                                }
                                if oel.attrs.contains_key("selected") {
                                    sel_opt = Some(ov);
                                    break;
                                }
                            }
                        }
                    }
                    sel_opt.or(first_opt).unwrap_or_default()
                })
            } else {
                String::from(el.current_value().unwrap_or(""))
            };
            params.push(format!("{}={}", encode_form_component(name), encode_form_component(&val)));
        }
    }
    let query_str = params.join("&");
    if is_post {
        Some(FormSubmit {
            url: action_url,
            post_body: Some(query_str.into_bytes()),
        })
    } else {
        let base_no_query = action_url.split('?').next().unwrap_or(&action_url);
        let url = if query_str.is_empty() {
            String::from(base_no_query)
        } else {
            format!("{base_no_query}?{query_str}")
        };
        Some(FormSubmit {
            url,
            post_body: None,
        })
    }
}

fn find_page_bg(bx: &LayoutBox) -> Option<Color> {
    if let Some((r, g, b)) = bx.style.background_color {
        if bx.style.background_alpha > 0 {
            return Some(Color::rgba(r, g, b, bx.style.background_alpha));
        }
    }
    for ch in bx.children.iter().take(3) {
        if let Some(c) = find_page_bg(ch) {
            return Some(c);
        }
    }
    None
}

fn escape_html_text(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

pub fn layout_reader(page: &Page, width: i32, view_h: i32, zoom_pct: u16, t: &Theme) -> LayoutDoc {
    let mut html = String::from("<html><head><style>body{max-width:780px;margin:24px auto;padding:0 20px;font-family:sans-serif;line-height:1.55;}h1,h2,h3{margin:16px 0 8px;}p{margin:8px 0;}hr{border:none;border-top:1px solid #8884;margin:14px 0;}</style></head><body>");
    if let Some(title) = &page.title {
        if !title.is_empty() {
            html.push_str("<h1>");
            escape_html_text(title, &mut html);
            html.push_str("</h1><hr>");
        }
    }
    for line in page.text.lines() {
        if let Some(h) = line.strip_prefix("### ") {
            html.push_str("<h3>");
            escape_html_text(h, &mut html);
            html.push_str("</h3>");
        } else if let Some(h) = line.strip_prefix("## ") {
            html.push_str("<h2>");
            escape_html_text(h, &mut html);
            html.push_str("</h2>");
        } else if let Some(h) = line.strip_prefix("# ") {
            html.push_str("<h1>");
            escape_html_text(h, &mut html);
            html.push_str("</h1>");
        } else if line.trim().is_empty() {
            html.push_str("<br>");
        } else {
            html.push_str("<p>");
            escape_html_text(line, &mut html);
            html.push_str("</p>");
        }
    }
    if !page.links.is_empty() {
        html.push_str("<hr><h3>Links</h3><ul>");
        for (n, link_url) in &page.links {
            html.push_str("<li><a href=\"");
            escape_html_text(link_url, &mut html);
            html.push_str("\">[");
            html.push_str(&format!("{n}"));
            html.push_str("] ");
            escape_html_text(link_url, &mut html);
            html.push_str("</a></li>");
        }
        html.push_str("</ul>");
    }
    html.push_str("</body></html>");
    let doc = parse_html(&html, None);
    layout_document(&doc, None, &[], &[], None, width, view_h, zoom_pct, t)
}

pub fn layout_plain(text: &str, width: i32, view_h: i32, zoom_pct: u16, t: &Theme) -> LayoutDoc {
    let mut html = String::from("<html><head><style>body{margin:16px 24px;font-family:monospace;white-space:pre-wrap;font-size:13px;}</style></head><body><pre>");
    for ch in text.chars().take(256 * 1024) {
        match ch {
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '&' => html.push_str("&amp;"),
            _ => html.push(ch),
        }
    }
    html.push_str("</pre></body></html>");
    let doc = parse_html(&html, None);
    layout_document(&doc, None, &[], &[], None, width, view_h, zoom_pct, t)
}

fn to_gfx_rect(r: blayout::Rect, zoom: f32, scroll_y: i32) -> Rect {
    Rect::new(
        (r.x * zoom) as i32,
        (r.y * zoom) as i32 - scroll_y,
        (r.width * zoom).max(0.0) as i32,
        (r.height * zoom).max(0.0) as i32,
    )
}

/// Converts a straight-alpha RGBA8 `maxos_browser_paint::Framebuffer` into a premultiplied
/// `maxos_gfx::Surface<'static>` ready for blitting.
#[allow(dead_code)]
pub fn fb_to_surface(fb: &bpaint::Framebuffer) -> Surface<'static> {
    let w = fb.width as i32;
    let h = fb.height as i32;
    let mut surf = Surface::new(w, h);
    let dst = surf.pixels_mut();
    let stride = fb.stride as usize;
    for y in 0..fb.height as usize {
        let row_src = &fb.pixels[y * stride..];
        let row_dst = &mut dst[y * fb.width as usize..];
        for x in 0..fb.width as usize {
            let i = x * 4;
            let (r, g, b, a) = (row_src[i], row_src[i + 1], row_src[i + 2], row_src[i + 3]);
            row_dst[x] = Color::rgba(r, g, b, a).0;
        }
    }
    surf
}

fn paint_box_shadows(
    c: &mut Canvas<'_>,
    r: Rect,
    radius: f32,
    shadows: &[bstyle::BoxShadow],
    alpha_mul: f32,
    zoom: f32,
) {
    for sh in shadows {
        if sh.inset {
            continue;
        }
        let sr = Rect::new(
            r.x + (sh.dx * zoom) as i32 - (sh.spread * zoom) as i32,
            r.y + (sh.dy * zoom) as i32 - (sh.spread * zoom) as i32,
            (r.w + ((sh.spread * 2.0) * zoom) as i32).max(1),
            (r.h + ((sh.spread * 2.0) * zoom) as i32).max(1),
        );
        let a = ((sh.color.a as f32) * alpha_mul) as u8;
        if a == 0 {
            continue;
        }
        let steps = if sh.blur > 1.0 { 3 } else { 1 };
        let base_a = (a as f32 / steps as f32).max(1.0) as u8;
        for step in 0..steps {
            let expand = if steps == 1 { 0 } else { ((sh.blur * zoom) * (step as f32 / steps as f32)) as i32 };
            let er = Rect::new(sr.x - expand, sr.y - expand, sr.w + expand * 2, sr.h + expand * 2);
            let col = Color::rgba(sh.color.r, sh.color.g, sh.color.b, base_a);
            if radius > 0.5 {
                c.fill_rounded_rect(er, radius + expand as f32, col);
            } else {
                c.fill_rect(er, col);
            }
        }
    }
}

fn paint_bg_gradient(
    c: &mut Canvas<'_>,
    r: Rect,
    radius: f32,
    grad: &bstyle::Gradient,
    alpha_mul: f32,
) {
    let (stops, is_linear, angle_deg) = match grad {
        bstyle::Gradient::Linear { angle_deg, stops } => (stops, true, *angle_deg),
        bstyle::Gradient::Radial { stops } => (stops, false, 180.0),
    };
    if stops.len() < 2 || r.w <= 0 || r.h <= 0 {
        return;
    }
    let c0 = stops.first().unwrap().color;
    let c1 = stops.last().unwrap().color;
    let prev = c.clip();
    c.intersect_clip(r);
    let bands = if is_linear { r.h.clamp(4, 32) } else { 12 };
    let horizontal = is_linear && ((angle_deg - 90.0).abs() < 30.0 || (angle_deg - 270.0).abs() < 30.0);
    for i in 0..bands {
        let t = (i as f32 + 0.5) / bands as f32;
        let t_adj = if is_linear && (angle_deg < 45.0 || angle_deg > 315.0 || (angle_deg - 270.0).abs() < 30.0) {
            1.0 - t
        } else {
            t
        };
        let lr = (c0.r as f32 + (c1.r as f32 - c0.r as f32) * t_adj) as u8;
        let lg = (c0.g as f32 + (c1.g as f32 - c0.g as f32) * t_adj) as u8;
        let lb = (c0.b as f32 + (c1.b as f32 - c0.b as f32) * t_adj) as u8;
        let la = (((c0.a as f32 + (c1.a as f32 - c0.a as f32) * t_adj)) * alpha_mul) as u8;
        let col = Color::rgba(lr, lg, lb, la);
        if horizontal {
            let x0 = r.x + (i * r.w) / bands;
            let x1 = r.x + ((i + 1) * r.w) / bands;
            c.fill_rect(Rect::new(x0, r.y, (x1 - x0).max(1), r.h), col);
        } else {
            let y0 = r.y + (i * r.h) / bands;
            let y1 = r.y + ((i + 1) * r.h) / bands;
            c.fill_rect(Rect::new(r.x, y0, r.w, (y1 - y0).max(1)), col);
        }
    }
    let _ = radius;
    c.set_clip(prev);
}

fn paint_bg_image(
    c: &mut Canvas<'_>,
    r: Rect,
    bg: &bstyle::BgImage,
    surf: &Surface<'static>,
    zoom: f32,
) {
    let sw = surf.width() as f32;
    let sh = surf.height() as f32;
    if sw <= 0.0 || sh <= 0.0 || r.w <= 0 || r.h <= 0 {
        return;
    }
    let bw = r.w as f32;
    let bh = r.h as f32;
    let (dw, dh) = match bg.size {
        bstyle::BgSize::Auto => (sw * zoom, sh * zoom),
        bstyle::BgSize::Cover => {
            let s = (bw / sw).max(bh / sh);
            (sw * s, sh * s)
        }
        bstyle::BgSize::Contain => {
            let s = (bw / sw).min(bh / sh);
            (sw * s, sh * s)
        }
        bstyle::BgSize::Exact(wx, wy) => {
            let resolve_dim = |len: bstyle::BgLen, container: f32| -> Option<f32> {
                match len {
                    bstyle::BgLen::Auto => None,
                    bstyle::BgLen::Px(p) => Some(p * zoom),
                    bstyle::BgLen::Pct(f) => Some(container * f),
                }
            };
            match (resolve_dim(wx, bw), resolve_dim(wy, bh)) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) => (w, w * (sh / sw)),
                (None, Some(h)) => (h * (sw / sh), h),
                (None, None) => (sw * zoom, sh * zoom),
            }
        }
    };
    let dw_i = (dw as i32).max(1);
    let dh_i = (dh as i32).max(1);

    let ox = match bg.position.0 {
        bstyle::BgLen::Auto => 0,
        bstyle::BgLen::Px(p) => (p * zoom) as i32,
        bstyle::BgLen::Pct(f) => ((bw - dw) * f) as i32,
    };
    let oy = match bg.position.1 {
        bstyle::BgLen::Auto => 0,
        bstyle::BgLen::Px(p) => (p * zoom) as i32,
        bstyle::BgLen::Pct(f) => ((bh - dh) * f) as i32,
    };

    let prev = c.clip();
    c.intersect_clip(r);
    match bg.repeat {
        bstyle::BgRepeat::NoRepeat => {
            c.blit_scaled(
                &surf.view(),
                surf.bounds(),
                Rect::new(r.x + ox, r.y + oy, dw_i, dh_i),
                Filter::Bilinear,
            );
        }
        bstyle::BgRepeat::RepeatX => {
            let mut x = r.x + (ox.rem_euclid(dw_i)) - dw_i;
            let mut steps = 0;
            while x < r.right() && steps < 64 {
                c.blit_scaled(
                    &surf.view(),
                    surf.bounds(),
                    Rect::new(x, r.y + oy, dw_i, dh_i),
                    Filter::Bilinear,
                );
                x += dw_i;
                steps += 1;
            }
        }
        bstyle::BgRepeat::RepeatY => {
            let mut y = r.y + (oy.rem_euclid(dh_i)) - dh_i;
            let mut steps = 0;
            while y < r.bottom() && steps < 64 {
                c.blit_scaled(
                    &surf.view(),
                    surf.bounds(),
                    Rect::new(r.x + ox, y, dw_i, dh_i),
                    Filter::Bilinear,
                );
                y += dh_i;
                steps += 1;
            }
        }
        bstyle::BgRepeat::Repeat => {
            let start_x = r.x + (ox.rem_euclid(dw_i)) - dw_i;
            let start_y = r.y + (oy.rem_euclid(dh_i)) - dh_i;
            let mut y = start_y;
            let mut y_steps = 0;
            while y < r.bottom() && y_steps < 32 {
                let mut x = start_x;
                let mut x_steps = 0;
                while x < r.right() && x_steps < 32 {
                    c.blit_scaled(
                        &surf.view(),
                        surf.bounds(),
                        Rect::new(x, y, dw_i, dh_i),
                        Filter::Bilinear,
                    );
                    x += dw_i;
                    x_steps += 1;
                }
                y += dh_i;
                y_steps += 1;
            }
        }
    }
    c.set_clip(prev);
}

fn paint_box(
    c: &mut Canvas<'_>,
    g: &mut GlyphCache,
    t: &Theme,
    bx: &LayoutBox,
    node_images: &BTreeMap<NodeId, Arc<Surface<'static>>>,
    bg_images: &BTreeMap<String, Arc<Surface<'static>>>,
    base_url: Option<&Url>,
    local_path: Option<&str>,
    zoom: f32,
    scroll_y: i32,
    view_h: i32,
) {
    let bb = bx.dimensions.border_box();
    let r = to_gfx_rect(bb, zoom, scroll_y);
    let alpha_mul = bx.style.opacity.clamp(0.0, 1.0);
    if alpha_mul <= 0.0 {
        return;
    }

    if bx.style.visible && r.w > 0 && r.h > 0 && r.bottom() >= -40 && r.y <= view_h + 40 {
        let radius = bx.style.border_radius_for(bb.width, bb.height) * zoom;
        if let Some(extras) = bx.style.extras.as_ref() {
            if !extras.box_shadows.is_empty() {
                paint_box_shadows(c, r, radius, &extras.box_shadows, alpha_mul, zoom);
            }
        }
        if let Some((br, bg, bb_col)) = bx.style.background_color {
            let a = ((bx.style.background_alpha as f32) * alpha_mul) as u8;
            if a > 0 {
                let col = Color::rgba(br, bg, bb_col, a);
                if radius > 0.5 {
                    c.fill_rounded_rect(r, radius, col);
                } else {
                    c.fill_rect(r, col);
                }
            }
        }
        if let Some(grad) = bx.style.extras.as_ref().and_then(|e| e.background_gradient.as_ref()) {
            paint_bg_gradient(c, r, radius, grad, alpha_mul);
        }

        if let Some(bg_img) = bx.style.extras.as_ref().and_then(|e| e.background_image.as_ref()) {
            if let Some(resolved) = resolve_url(base_url, local_path, &bg_img.url) {
                if let Some(surf) = bg_images.get(&resolved) {
                    paint_bg_image(c, r, bg_img, surf, zoom);
                }
            }
        }

        let bdr = bx.dimensions.border;
        if bdr.top > 0.0 || bdr.right > 0.0 || bdr.bottom > 0.0 || bdr.left > 0.0 {
            let side_color = |idx: usize| -> Color {
                if let Some(cols) = bx.style.border_colors {
                    let c = cols[idx];
                    Color::rgba(c.r, c.g, c.b, ((c.a as f32) * alpha_mul) as u8)
                } else {
                    let (cr, cg, cb) = bx.style.border_color;
                    Color::rgba(cr, cg, cb, (255.0 * alpha_mul) as u8)
                }
            };
            let top_col = side_color(0);
            let right_col = side_color(1);
            let bottom_col = side_color(2);
            let left_col = side_color(3);
            let bw = ((bdr.top.max(bdr.left).max(bdr.right).max(bdr.bottom)) * zoom).max(1.0);
            if radius > 0.5 {
                if top_col.a() > 0 {
                    c.stroke_rounded_rect(r, radius, bw, top_col);
                }
            } else {
                if bdr.top > 0.0 && top_col.a() > 0 {
                    c.fill_rect(Rect::new(r.x, r.y, r.w, (bdr.top * zoom).max(1.0) as i32), top_col);
                }
                if bdr.bottom > 0.0 && bottom_col.a() > 0 {
                    let bh = (bdr.bottom * zoom).max(1.0) as i32;
                    c.fill_rect(Rect::new(r.x, r.bottom() - bh, r.w, bh), bottom_col);
                }
                if bdr.left > 0.0 && left_col.a() > 0 {
                    c.fill_rect(Rect::new(r.x, r.y, (bdr.left * zoom).max(1.0) as i32, r.h), left_col);
                }
                if bdr.right > 0.0 && right_col.a() > 0 {
                    let rw = (bdr.right * zoom).max(1.0) as i32;
                    c.fill_rect(Rect::new(r.right() - rw, r.y, rw, r.h), right_col);
                }
            }
        }

        let cr = to_gfx_rect(bx.dimensions.content, zoom, scroll_y);
        match &bx.content {
            BoxContent::Text(txt) => {
                if !txt.is_empty() {
                    let (fr, fg, fb) = bx.style.color;
                    let col = Color::rgba(fr, fg, fb, (255.0 * alpha_mul) as u8);
                    let font = match bx.style.font_family.as_deref() {
                        Some(f) if f.to_ascii_lowercase().contains("mono") => t.fonts.mono,
                        _ => t.fonts.ui,
                    };
                    let fsz = (bx.style.font_size * zoom).max(8.0);
                    let ts = TextStyle::new(font, fsz, col);
                    let lm = ts.line_metrics();
                    let baseline = cr.y + lm.ascent as i32;
                    draw_text(c, g, &ts, Point::new(cr.x, baseline), txt);
                    if bx.style.underline {
                        let tw = measure(&ts, txt) as i32;
                        c.fill_rect(Rect::new(cr.x, baseline + 2, tw.max(1), 1), col);
                    }
                    if bx.style.line_through {
                        let tw = measure(&ts, txt) as i32;
                        c.fill_rect(Rect::new(cr.x, cr.y + cr.h / 2, tw.max(1), 1), col);
                    }
                }
            }
            BoxContent::Marker(m) => {
                let (fr, fg, fb) = bx.style.color;
                let col = Color::rgba(fr, fg, fb, (255.0 * alpha_mul) as u8);
                let fsz = (bx.style.font_size * zoom).max(8.0);
                let ts = TextStyle::new(t.fonts.ui, fsz, col);
                let lm = ts.line_metrics();
                draw_text(c, g, &ts, Point::new(cr.x, cr.y + lm.ascent as i32), m);
            }
            BoxContent::Image(nid) => {
                if cr.w > 0 && cr.h > 0 {
                    if let Some(surf) = node_images.get(nid) {
                        c.blit_scaled(&surf.view(), surf.bounds(), cr, Filter::Bilinear);
                    } else if cr.w >= 16 && cr.h >= 16 {
                        c.fill_rounded_rect(cr, 4.0, t.colors.surface);
                        c.stroke_rounded_rect(cr, 4.0, 1.0, t.colors.border);
                    }
                }
            }
            BoxContent::Widget(kind) => {
                paint_widget(c, t, cr, *kind);
            }
            BoxContent::Caret => {
                let (fr, fg, fb) = bx.style.color;
                let col = Color::rgba(fr, fg, fb, (255.0 * alpha_mul) as u8);
                if cr.w > 0 && cr.h > 0 {
                    c.fill_rect(Rect::new(cr.x, cr.y, cr.w.max(2), cr.h), col);
                }
            }
            BoxContent::Block | BoxContent::Inline | BoxContent::Anonymous | BoxContent::LineBreak => {}
        }
    }

    let prev_clip = c.clip();
    if bx.style.clips_overflow && r.w > 0 && r.h > 0 {
        c.intersect_clip(r);
    }
    for ch in &bx.children {
        paint_box(c, g, t, ch, node_images, bg_images, base_url, local_path, zoom, scroll_y, view_h);
    }
    if bx.style.clips_overflow && r.w > 0 && r.h > 0 {
        c.set_clip(prev_clip);
    }
}

fn paint_widget(c: &mut Canvas<'_>, t: &Theme, r: Rect, kind: WidgetKind) {
    match kind {
        WidgetKind::Checkbox { checked } => {
            c.fill_rounded_rect(r, 3.0, t.colors.surface);
            c.stroke_rounded_rect(r, 3.0, 1.0, t.colors.border_strong);
            if checked {
                c.fill_rounded_rect(r.inset(2, 2), 2.0, t.colors.accent);
            }
        }
        WidgetKind::Radio { checked } => {
            let cx = r.x as f32 + r.w as f32 * 0.5;
            let cy = r.y as f32 + r.h as f32 * 0.5;
            let rad = (r.w.min(r.h) as f32 * 0.45).max(3.0);
            c.stroke_circle(cx, cy, rad, 1.2, t.colors.border_strong);
            if checked {
                c.fill_circle(cx, cy, rad * 0.55, t.colors.accent);
            }
        }
        WidgetKind::Range { fraction } | WidgetKind::Progress { fraction: Some(fraction) } | WidgetKind::Meter { fraction } => {
            c.fill_rounded_rect(r, 4.0, t.colors.control);
            let fw = ((r.w as f32) * fraction.clamp(0.0, 1.0)) as i32;
            if fw > 0 {
                c.fill_rounded_rect(Rect::new(r.x, r.y, fw, r.h), 4.0, t.colors.accent);
            }
        }
        WidgetKind::Progress { fraction: None } => {
            c.fill_rounded_rect(r, 4.0, t.colors.control);
        }
        WidgetKind::Color { rgb: (cr, cg, cb) } => {
            c.fill_rounded_rect(r, 3.0, Color::rgb(cr, cg, cb));
            c.stroke_rounded_rect(r, 3.0, 1.0, t.colors.border_strong);
        }
    }
    let _ = Path::new();
}

pub fn paint_layout(
    c: &mut Canvas<'_>,
    g: &mut GlyphCache,
    t: &Theme,
    doc: &LayoutDoc,
    base_url: Option<&Url>,
    local_path: Option<&str>,
    zoom_pct: u16,
    scroll_y: i32,
    view_h: i32,
) {
    c.clear(doc.page_bg);
    let zoom = (zoom_pct as f32 / 100.0).max(0.5);
    paint_box(c, g, t, &doc.root, &doc.node_images, &doc.bg_images, base_url, local_path, zoom, scroll_y, view_h);

    if doc.content_h > view_h && view_h > 20 {
        let vw = c.size().w;
        let sb_w = t.px(6).max(4);
        let track = Rect::new(vw - sb_w - t.px(2), t.px(2), sb_w, view_h - t.px(4));
        let thumb_h = ((view_h as i64 * track.h as i64) / doc.content_h.max(1) as i64)
            .clamp(t.px(24) as i64, track.h as i64) as i32;
        let max_scroll = (doc.content_h - view_h).max(1);
        let thumb_y = track.y + ((scroll_y as i64 * (track.h - thumb_h) as i64) / max_scroll as i64) as i32;
        c.fill_rounded_rect(track, sb_w as f32 * 0.5, Color::rgba(128, 128, 128, 35));
        c.fill_rounded_rect(
            Rect::new(track.x, thumb_y, track.w, thumb_h),
            sb_w as f32 * 0.5,
            Color::rgba(128, 128, 128, 130),
        );
    }
}

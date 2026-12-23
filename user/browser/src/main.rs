//! browser (Vela): native MaxOS web browser (Hitos W-B1, W-B2, W-B3).

#![no_std]
#![no_main]

extern crate alloc;

mod html_render;
mod net;
mod storage;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use maxos_app::{Context, SourceId, WindowOptions};
use maxos_browser_dom::{NodeData, NodeId};
use maxos_gfx::{BlitMode, Color, GlyphCache, Path, Point, Rect, Surface, TextStyle, draw_text, measure};
use maxos_html::Page;
use maxos_html::url::{self, Url};
use maxos_i18n::{tr, tr_fmt};
use maxos_ui::*;

use html_render::{
    Document, InputHit, InputKind, LayoutDoc, LinkHit, apply_external_scripts, build_form_submit,
    collect_image_urls, cycle_select, extract_css_imports, layout_document, layout_plain,
    layout_reader, paint_layout, parse_html, select_radio, toggle_checkbox,
};
use net::{
    CookieJar, CssFetchHandle, FetchHandle, FetchOutcome, ImageFetchHandle, ScriptFetchHandle,
    new_cookie_jar, start_css_fetch, start_fetch, start_image_fetch, start_script_fetch,
};
use storage::{Bookmark, load_bookmarks, load_history, record_history, save_bookmarks};

maxos_rt::entry!(main);

const NEWTAB_URL: &str = "vela://newtab";
const HISTORY_URL: &str = "vela://history";
const BOOKMARKS_URL: &str = "vela://bookmarks";
const QUICK_LINKS: &[(&str, &str)] = &[
    ("Example Domain", "https://example.com"),
    ("CERN First Web", "http://info.cern.ch"),
    ("DuckDuckGo Lite", "https://lite.duckduckgo.com"),
    ("Wikipedia", "https://es.wikipedia.org"),
];

#[derive(Clone)]
enum Msg {
    Back,
    Forward,
    ReloadOrStop,
    Home,
    FocusUrl,
    NewTab,
    CloseTab,
    NextTab,
    SubmitUrl,
    ToggleBookmark,
    ToggleReader,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    PollNet,
    TabCanvas(CanvasEvent),
    ViewCanvas(CanvasEvent),
}

enum PageContent {
    NewTab,
    Loading(String),
    Html {
        doc: Document,
        reader: Page,
        base_url: Option<Url>,
        status: u16,
        cut: bool,
    },
    PlainText(String),
    Image(Surface<'static>),
    Downloaded { path: String, bytes: usize },
    Error(String),
}

struct Tab {
    id: u32,
    title: String,
    url: String,
    history: Vec<(String, i32)>,
    hist_idx: usize,
    pending_scroll: Option<i32>,
    reader_mode: bool,
    zoom_pct: u16,
    scroll_y: i32,
    max_scroll_y: i32,
    focused_node: Option<NodeId>,
    content: PageContent,
    layout: Option<LayoutDoc>,
    layout_key: (i32, u16, bool), // (width, zoom_pct, reader_mode)
}

impl Tab {
    fn new(id: u32) -> Self {
        Self {
            id,
            title: String::from(tr("New Tab")),
            url: String::from(NEWTAB_URL),
            history: vec![(String::from(NEWTAB_URL), 0)],
            hist_idx: 0,
            pending_scroll: None,
            reader_mode: false,
            zoom_pct: 100,
            scroll_y: 0,
            max_scroll_y: 0,
            focused_node: None,
            content: PageContent::NewTab,
            layout: None,
            layout_key: (0, 0, false),
        }
    }

    fn can_back(&self) -> bool {
        self.hist_idx > 0
    }

    fn can_forward(&self) -> bool {
        self.hist_idx + 1 < self.history.len()
    }

    fn is_loading(&self) -> bool {
        matches!(self.content, PageContent::Loading(_))
    }

    fn invalidate_layout(&mut self) {
        self.layout = None;
        self.layout_key = (0, 0, false);
    }

    fn ensure_layout(
        &mut self,
        width: i32,
        view_h: i32,
        t: &Theme,
        images: &[(String, Arc<Surface<'static>>)],
        external_css: &[(String, String)],
    ) {
        let key = (width, self.zoom_pct, self.reader_mode);
        if self.layout.is_some() && self.layout_key == key {
            return;
        }
        let doc = match &self.content {
            PageContent::Html { doc, reader, base_url, .. } => {
                if self.reader_mode {
                    layout_reader(reader, width, view_h, self.zoom_pct, t)
                } else {
                    layout_document(doc, base_url.as_ref(), images, external_css, self.focused_node, width, view_h, self.zoom_pct, t)
                }
            }
            PageContent::PlainText(txt) => layout_plain(txt, width, view_h, self.zoom_pct, t),
            _ => return,
        };
        self.max_scroll_y = (doc.content_h - view_h).max(0);
        if let Some(ps) = self.pending_scroll.take() {
            self.scroll_y = ps.clamp(0, self.max_scroll_y);
        } else {
            self.scroll_y = self.scroll_y.clamp(0, self.max_scroll_y);
        }
        self.layout = Some(doc);
        self.layout_key = key;
    }
}

struct Ids {
    tabs_canvas: WidgetId,
    back_btn: WidgetId,
    fwd_btn: WidgetId,
    reload_btn: WidgetId,
    stop_btn: WidgetId,
    url_field: WidgetId,
    bm_btn: WidgetId,
    zoom_label: WidgetId,
    view_canvas: WidgetId,
    status_label: WidgetId,
}

struct VelaApp {
    cx: Context<Msg>,
    ids: Ids,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u32,
    fetches: Vec<FetchHandle>,
    img_queue: Vec<(u32, String)>,
    img_fetches: Vec<(u32, ImageFetchHandle)>,
    img_cache: Vec<(String, Arc<Surface<'static>>)>,
    css_queue: Vec<(u32, String)>,
    css_fetches: Vec<(u32, CssFetchHandle)>,
    css_cache: Vec<(String, String)>,
    script_queue: Vec<(u32, String)>,
    script_fetches: Vec<(u32, ScriptFetchHandle)>,
    script_cache: Vec<(String, String)>,
    failed_urls: Vec<String>,
    cookie_jar: CookieJar,
    bookmarks: Vec<Bookmark>,
    history: Vec<Bookmark>,
    pending_img_relayout: bool,
    poll_ticks: u32,
    poll_timer: Option<SourceId>,
    tab_rects: Vec<(Rect, Rect)>,
    new_tab_rect: Rect,
    tab_hover: Option<usize>,
    card_rects: Vec<(Rect, String)>,
    card_hover: Option<usize>,
    link_hover: Option<String>,
    last_cursor: CursorShape,
    view_size: Size,
}

fn encode_query_component(s: &str) -> String {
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

fn normalize_input(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() || s == NEWTAB_URL {
        return String::from(NEWTAB_URL);
    }
    if s == HISTORY_URL || s == BOOKMARKS_URL {
        return String::from(s);
    }
    if s.starts_with("http://")
        || s.starts_with("https://")
        || s.starts_with("vela://")
        || s.starts_with("file://")
        || s.starts_with("view-source:")
        || s.starts_with('/')
    {
        return String::from(s);
    }
    if !s.contains(' ') && s.contains('.') {
        return format!("https://{s}");
    }
    let q = encode_query_component(s);
    format!("https://lite.duckduckgo.com/lite/?q={q}")
}

fn title_for_url(url: &str) -> String {
    if url == NEWTAB_URL {
        return String::from(tr("New Tab"));
    }
    if url == HISTORY_URL {
        return String::from(tr("History"));
    }
    if url == BOOKMARKS_URL {
        return String::from(tr("Bookmarks"));
    }
    let stripped = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let host = stripped.split('/').next().unwrap_or(stripped);
    if host.is_empty() {
        String::from(url)
    } else {
        String::from(host)
    }
}

fn draw_tab_bar(
    c: &mut Canvas<'_>,
    size: Size,
    t: &Theme,
    g: &mut GlyphCache,
    tabs: &[(String, bool)],
    active: usize,
    hover: Option<usize>,
    tab_rects: &mut Vec<(Rect, Rect)>,
    new_tab_rect: &mut Rect,
) {
    let px = |v: i32| t.px(v);
    let pxf = |v: f32| t.pxf(v);
    let colors = t.colors;
    c.clear(colors.chrome);

    tab_rects.clear();
    let pad = px(6);
    let btn_w = px(24);
    let avail = (size.w - pad * 2 - btn_w - px(8)).max(px(80));
    let count = tabs.len().max(1) as i32;
    let tab_w = (avail / count).clamp(px(90), px(210));
    let tab_h = (size.h - px(6)).clamp(px(20), px(30));
    let ts = TextStyle::new(t.fonts.ui, pxf(12.0), colors.text);
    let lm = ts.line_metrics();

    let mut x = pad;
    for (i, (title, loading)) in tabs.iter().enumerate() {
        let r = Rect::new(x, px(4), tab_w - px(4), tab_h);
        let is_act = i == active;
        let is_hov = hover == Some(i);
        let bg = if is_act {
            colors.surface
        } else if is_hov {
            colors.control_hover
        } else {
            colors.control.fade(120)
        };
        c.fill_rounded_rect(r, pxf(8.0), bg);
        if is_act {
            c.stroke_rounded_rect(r, pxf(8.0), t.line() as f32, colors.border_strong);
            let bar = Rect::new(r.x + px(10), r.bottom() - px(2), (r.w - px(20)).max(4), px(2));
            c.fill_rounded_rect(bar, pxf(1.0), colors.accent);
        }

        let close_sz = px(16);
        let close_r = Rect::new(r.right() - close_sz - px(6), r.y + (r.h - close_sz) / 2, close_sz, close_sz);

        let mut text_x = r.x + px(10);
        if *loading {
            c.fill_circle(text_x as f32 + pxf(4.0), r.y as f32 + r.h as f32 * 0.5, pxf(3.5), colors.accent);
            text_x += px(12);
        }

        let max_tw = (close_r.x - text_x - px(4)).max(12) as f32;
        let base_y = r.y + ((r.h - (lm.ascent - lm.descent) as i32) / 2) + lm.ascent as i32;
        let mut shown = String::new();
        for ch in title.chars() {
            let mut next = shown.clone();
            next.push(ch);
            if measure(&ts, &next) > max_tw {
                shown.push('\u{2026}');
                break;
            }
            shown = next;
        }
        let fg = if is_act { colors.text } else { colors.text_dim };
        let tts = TextStyle::new(t.fonts.ui, pxf(12.0), fg);
        draw_text(c, g, &tts, Point::new(text_x, base_y), &shown);

        let xcol = if is_act { colors.text_dim } else { colors.text_dim.fade(160) };
        let cx = close_r.x as f32 + close_r.w as f32 * 0.5;
        let cy = close_r.y as f32 + close_r.h as f32 * 0.5;
        let d = pxf(3.5);
        let mut xp = Path::new();
        xp.move_to(cx - d, cy - d);
        xp.line_to(cx + d, cy + d);
        xp.move_to(cx + d, cy - d);
        xp.line_to(cx - d, cy + d);
        c.stroke_path(&xp, pxf(1.5), xcol);

        tab_rects.push((r, close_r));
        x += tab_w;
    }

    let ny = (size.h - btn_w) / 2;
    let nr = Rect::new(x + px(4), ny, btn_w, btn_w);
    *new_tab_rect = nr;
    c.fill_rounded_rect(nr, pxf(8.0), colors.control);
    let ncx = nr.x as f32 + nr.w as f32 * 0.5;
    let ncy = nr.y as f32 + nr.h as f32 * 0.5;
    let nd = pxf(4.5);
    let mut np = Path::new();
    np.move_to(ncx - nd, ncy);
    np.line_to(ncx + nd, ncy);
    np.move_to(ncx, ncy - nd);
    np.line_to(ncx, ncy + nd);
    c.stroke_path(&np, pxf(1.7), colors.text);
}

fn draw_vela_emblem(c: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, t: &Theme) {
    let colors = t.colors;
    c.fill_circle(cx, cy, r, Color::hex(0x1E6AE1));
    c.stroke_circle(cx, cy, r, t.pxf(1.5), colors.accent.fade(160));
    let mut mer = Path::new();
    mer.ellipse(cx, cy, r * 0.44, r * 0.96);
    c.stroke_path(&mer, t.pxf(1.6), Color::hex(0x88E7F6));
    let mut eq = Path::new();
    eq.move_to(cx - r * 0.92, cy);
    eq.line_to(cx + r * 0.92, cy);
    c.stroke_path(&eq, t.pxf(1.6), Color::hex(0x88E7F6));
    c.fill_circle(cx + r * 0.72, cy - r * 0.52, r * 0.17, colors.accent);
}

fn draw_info_card(
    c: &mut Canvas<'_>,
    size: Size,
    t: &Theme,
    g: &mut GlyphCache,
    title: &str,
    sub: &str,
    accent: Color,
) {
    let px = |v: i32| t.px(v);
    let pxf = |v: f32| t.pxf(v);
    let colors = t.colors;
    c.clear(colors.bg);
    let card_w = (size.w - px(64)).clamp(px(280), px(600));
    let card_h = px(130);
    let r = Rect::new((size.w - card_w) / 2, px(48), card_w, card_h);
    c.fill_rounded_rect(r, pxf(12.0), colors.surface);
    c.stroke_rounded_rect(r, pxf(12.0), t.line() as f32, colors.border_strong);

    let h_ts = TextStyle::new(t.fonts.ui, pxf(16.0), accent);
    let b_ts = TextStyle::new(t.fonts.ui, pxf(13.0), colors.text_dim);
    let hlm = h_ts.line_metrics();
    let blm = b_ts.line_metrics();
    draw_text(c, g, &h_ts, Point::new(r.x + px(20), r.y + px(24) + hlm.ascent as i32), title);
    draw_text(c, g, &b_ts, Point::new(r.x + px(20), r.y + px(60) + blm.ascent as i32), sub);
}

fn draw_viewport(
    c: &mut Canvas<'_>,
    size: Size,
    t: &Theme,
    g: &mut GlyphCache,
    tab: &mut Tab,
    images: &[(String, Arc<Surface<'static>>)],
    external_css: &[(String, String)],
    bookmarks: &[Bookmark],
    card_hover: Option<usize>,
    card_rects: &mut Vec<(Rect, String)>,
) {
    let px = |v: i32| t.px(v);
    let pxf = |v: f32| t.pxf(v);
    let colors = t.colors;
    card_rects.clear();

    match &tab.content {
        PageContent::NewTab => {
            c.clear(colors.bg);
            let cx = size.w as f32 * 0.5;
            let top_y = px(44);
            draw_vela_emblem(c, cx, top_y as f32 + pxf(26.0), pxf(26.0), t);

            let title_ts = TextStyle::new(t.fonts.ui, pxf(24.0), colors.text);
            let tlm = title_ts.line_metrics();
            let brand = "Vela";
            let bw = measure(&title_ts, brand) as i32;
            draw_text(c, g, &title_ts, Point::new((size.w - bw) / 2, top_y + px(64) + tlm.ascent as i32), brand);

            let sub_ts = TextStyle::new(t.fonts.ui, pxf(13.0), colors.text_dim);
            let slm = sub_ts.line_metrics();
            let sub = tr("Fast, lightweight MaxOS web browser");
            let sw = measure(&sub_ts, sub) as i32;
            draw_text(c, g, &sub_ts, Point::new((size.w - sw) / 2, top_y + px(96) + slm.ascent as i32), sub);

            let cols = 2;
            let card_w = ((size.w - px(96)) / 2).clamp(px(160), px(250));
            let card_h = px(64);
            let gap = px(12);
            let grid_w = cols * card_w + gap;
            let start_x = (size.w - grid_w) / 2;
            let start_y = top_y + px(134);

            let name_ts = TextStyle::new(t.fonts.ui, pxf(13.5), colors.text);
            let url_ts = TextStyle::new(t.fonts.ui, pxf(11.0), colors.text_dim);
            let nlm = name_ts.line_metrics();
            let ulm = url_ts.line_metrics();

            for (i, &(name, url)) in QUICK_LINKS.iter().enumerate() {
                let col = (i as i32) % cols;
                let row = (i as i32) / cols;
                let r = Rect::new(
                    start_x + col * (card_w + gap),
                    start_y + row * (card_h + gap),
                    card_w,
                    card_h,
                );
                let idx = card_rects.len();
                let hov = card_hover == Some(idx);
                let bg = if hov { colors.control_hover } else { colors.surface };
                let bd = if hov { colors.accent } else { colors.border };
                c.fill_rounded_rect(r, pxf(12.0), bg);
                c.stroke_rounded_rect(r, pxf(12.0), t.line() as f32, bd);

                c.fill_circle(r.x as f32 + pxf(16.0), r.y as f32 + pxf(21.0), pxf(5.0), colors.accent);
                draw_text(c, g, &name_ts, Point::new(r.x + px(28), r.y + px(12) + nlm.ascent as i32), name);
                let short = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
                draw_text(c, g, &url_ts, Point::new(r.x + px(28), r.y + px(36) + ulm.ascent as i32), short);
                card_rects.push((r, String::from(url)));
            }

            if !bookmarks.is_empty() {
                let bm_y = start_y + 2 * (card_h + gap) + px(14);
                let hdr_ts = TextStyle::new(t.fonts.ui, pxf(12.5), colors.text_dim);
                let hlm = hdr_ts.line_metrics();
                draw_text(c, g, &hdr_ts, Point::new(start_x, bm_y + hlm.ascent as i32), tr("Bookmarks"));
                let chip_h = px(32);
                let chip_y0 = bm_y + px(24);
                for (i, bm) in bookmarks.iter().take(6).enumerate() {
                    let col = (i as i32) % cols;
                    let row = (i as i32) / cols;
                    let r = Rect::new(
                        start_x + col * (card_w + gap),
                        chip_y0 + row * (chip_h + px(8)),
                        card_w,
                        chip_h,
                    );
                    if r.bottom() > size.h - px(12) {
                        break;
                    }
                    let idx = card_rects.len();
                    let hov = card_hover == Some(idx);
                    let bg = if hov { colors.control_hover } else { colors.surface };
                    let bd = if hov { colors.accent } else { colors.border };
                    c.fill_rounded_rect(r, pxf(8.0), bg);
                    c.stroke_rounded_rect(r, pxf(8.0), t.line() as f32, bd);
                    draw_text(c, g, &url_ts, Point::new(r.x + px(12), r.y + px(9) + ulm.ascent as i32), &bm.title);
                    card_rects.push((r, bm.url.clone()));
                }
            }
        }
        PageContent::Loading(url) => {
            draw_info_card(c, size, t, g, tr("Loading\u{2026}"), url, colors.accent);
        }
        PageContent::Downloaded { path, bytes } => {
            let msg = tr_fmt("Saved to {0} ({1} bytes)", &[path.as_str(), &format!("{bytes}")]);
            draw_info_card(c, size, t, g, tr("Download complete"), &msg, colors.accent);
        }
        PageContent::Error(err) => {
            draw_info_card(c, size, t, g, tr("Could not load page"), err, colors.danger);
        }
        PageContent::Image(surf) => {
            c.clear(colors.bg);
            let sw = surf.width() as i32;
            let sh = surf.height() as i32;
            let x = ((size.w - sw) / 2).max(px(12));
            let y = ((size.h - sh) / 2).max(px(12)) - tab.scroll_y;
            c.blit(&surf.view(), surf.bounds(), Point::new(x, y), BlitMode::Over);
        }
        PageContent::Html { base_url, doc, .. } => {
            let bu = base_url.clone();
            let lp = doc.local_path.clone();
            tab.ensure_layout(size.w, size.h, t, images, external_css);
            if let Some(ldoc) = &tab.layout {
                paint_layout(c, g, t, ldoc, bu.as_ref(), lp.as_deref(), tab.zoom_pct, tab.scroll_y, size.h);
            }
        }
        PageContent::PlainText(_) => {
            tab.ensure_layout(size.w, size.h, t, images, external_css);
            if let Some(ldoc) = &tab.layout {
                paint_layout(c, g, t, ldoc, None, None, tab.zoom_pct, tab.scroll_y, size.h);
            }
        }
    }
}

impl VelaApp {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>) -> Self {
        let mut ids = Ids {
            tabs_canvas: WidgetId::default(),
            back_btn: WidgetId::default(),
            fwd_btn: WidgetId::default(),
            reload_btn: WidgetId::default(),
            stop_btn: WidgetId::default(),
            url_field: WidgetId::default(),
            bm_btn: WidgetId::default(),
            zoom_label: WidgetId::default(),
            view_canvas: WidgetId::default(),
            status_label: WidgetId::default(),
        };

        ui.build(|b| {
            b.column().fill().children(|b| {
                b.canvas(Color::TRANSPARENT)
                    .height(36)
                    .align(Align::Stretch)
                    .on_event(Msg::TabCanvas)
                    .bind(&mut ids.tabs_canvas);

                b.row().padding(8).spacing(6).align_items(Align::Center).children(|b| {
                    b.button("")
                        .icon(Icon::ArrowLeft)
                        .on_click(Msg::Back)
                        .bind(&mut ids.back_btn);
                    b.button("")
                        .icon(Icon::ArrowRight)
                        .on_click(Msg::Forward)
                        .bind(&mut ids.fwd_btn);
                    b.button("")
                        .icon(Icon::Refresh)
                        .on_click(Msg::ReloadOrStop)
                        .bind(&mut ids.reload_btn);
                    b.button("")
                        .icon(Icon::Close)
                        .on_click(Msg::ReloadOrStop)
                        .visible(false)
                        .bind(&mut ids.stop_btn);
                    b.button("")
                        .icon(Icon::Home)
                        .on_click(Msg::Home);
                    b.text_field(NEWTAB_URL)
                        .placeholder(tr("Enter URL or search..."))
                        .fill()
                        .on_submit(Msg::SubmitUrl)
                        .bind(&mut ids.url_field);
                    b.button(tr("Go"))
                        .primary()
                        .on_click(Msg::SubmitUrl);
                    b.button("")
                        .icon(Icon::Star)
                        .on_click(Msg::ToggleBookmark)
                        .bind(&mut ids.bm_btn);
                    b.button("")
                        .icon(Icon::FileText)
                        .on_click(Msg::ToggleReader);
                    b.button("")
                        .icon(Icon::Minus)
                        .on_click(Msg::ZoomOut);
                    b.button("100%")
                        .on_click(Msg::ZoomReset)
                        .bind(&mut ids.zoom_label);
                    b.button("")
                        .icon(Icon::Plus)
                        .on_click(Msg::ZoomIn);
                });

                b.canvas(Color::TRANSPARENT)
                    .fill()
                    .focusable()
                    .on_event(Msg::ViewCanvas)
                    .bind(&mut ids.view_canvas);

                b.row().padding(6).spacing(8).align_items(Align::Center).children(|b| {
                    b.label(tr("Ready"))
                        .small()
                        .dim()
                        .fill()
                        .bind(&mut ids.status_label);
                });
            });
        });

        ui.on_key(|key, mods, focused| {
            let ctrl = mods.ctrl;
            let alt = mods.alt;
            if ctrl && matches!(key, Key::Char('l') | Key::Char('L')) {
                return Some(Msg::FocusUrl);
            }
            if ctrl && matches!(key, Key::Char('t') | Key::Char('T')) {
                return Some(Msg::NewTab);
            }
            if ctrl && matches!(key, Key::Char('w') | Key::Char('W')) {
                return Some(Msg::CloseTab);
            }
            if (ctrl && matches!(key, Key::Char('r') | Key::Char('R'))) || key == Key::F(5) {
                return Some(Msg::ReloadOrStop);
            }
            if ctrl && key == Key::Tab {
                return Some(Msg::NextTab);
            }
            if alt && key == Key::Left {
                return Some(Msg::Back);
            }
            if alt && key == Key::Right {
                return Some(Msg::Forward);
            }
            let _ = focused;
            None
        });

        let mut app = Self {
            cx: cx.clone(),
            ids,
            tabs: vec![Tab::new(1)],
            active: 0,
            next_id: 2,
            fetches: Vec::new(),
            img_queue: Vec::new(),
            img_fetches: Vec::new(),
            img_cache: Vec::new(),
            css_queue: Vec::new(),
            css_fetches: Vec::new(),
            css_cache: Vec::new(),
            script_queue: Vec::new(),
            script_fetches: Vec::new(),
            script_cache: Vec::new(),
            failed_urls: Vec::new(),
            cookie_jar: new_cookie_jar(),
            bookmarks: load_bookmarks(),
            history: load_history(),
            pending_img_relayout: false,
            poll_ticks: 0,
            poll_timer: None,
            tab_rects: Vec::new(),
            new_tab_rect: Rect::EMPTY,
            tab_hover: None,
            card_rects: Vec::new(),
            card_hover: None,
            link_hover: None,
            last_cursor: CursorShape::Default,
            view_size: Size::new(920, 520),
        };
        app.sync_ui(ui);
        app
    }

    fn cancel_tab_fetch(&mut self, tab_id: u32) {
        self.fetches.retain(|f| {
            if f.tab_id == tab_id {
                f.cancel();
                false
            } else {
                true
            }
        });
        self.script_queue.retain(|(tid, _)| *tid != tab_id);
        self.script_fetches.retain(|(tid, f)| {
            if *tid == tab_id {
                f.cancel();
                false
            } else {
                true
            }
        });
        self.css_queue.retain(|(tid, _)| *tid != tab_id);
        self.css_fetches.retain(|(tid, f)| {
            if *tid == tab_id {
                f.cancel();
                false
            } else {
                true
            }
        });
        self.img_queue.retain(|(tid, _)| *tid != tab_id);
        self.img_fetches.retain(|(tid, f)| {
            if *tid == tab_id {
                f.cancel();
                false
            } else {
                true
            }
        });
        if self.fetches.is_empty()
            && self.img_fetches.is_empty()
            && self.img_queue.is_empty()
            && self.css_fetches.is_empty()
            && self.css_queue.is_empty()
            && self.script_fetches.is_empty()
            && self.script_queue.is_empty()
        {
            if let Some(t) = self.poll_timer.take() {
                self.cx.cancel(t);
            }
        }
    }

    fn record_failed_url(&mut self, url: String) {
        if !self.failed_urls.iter().any(|u| u == &url) {
            if self.failed_urls.len() >= 512 {
                self.failed_urls.remove(0);
            }
            self.failed_urls.push(url);
        }
    }

    fn pump_queues(&mut self) {
        while self.script_fetches.len() < 3 && !self.script_queue.is_empty() {
            let (tid, u) = self.script_queue.remove(0);
            if !self.failed_urls.iter().any(|x| x == &u)
                && !self.script_cache.iter().any(|(x, _)| x == &u)
                && !self.script_fetches.iter().any(|(_, f)| f.url == u)
            {
                self.script_fetches.push((tid, start_script_fetch(u, self.cookie_jar.clone())));
            }
        }
        while self.css_fetches.len() < 3 && !self.css_queue.is_empty() {
            let (tid, u) = self.css_queue.remove(0);
            if !self.failed_urls.iter().any(|x| x == &u)
                && !self.css_cache.iter().any(|(x, _)| x == &u)
                && !self.css_fetches.iter().any(|(_, f)| f.url == u)
            {
                self.css_fetches.push((tid, start_css_fetch(u, self.cookie_jar.clone())));
            }
        }
        while self.img_fetches.len() < 4 && !self.img_queue.is_empty() {
            let (tid, u) = self.img_queue.remove(0);
            if !self.failed_urls.iter().any(|x| x == &u)
                && !self.img_cache.iter().any(|(x, _)| x == &u)
                && !self.img_fetches.iter().any(|(_, f)| f.url == u)
            {
                self.img_fetches.push((tid, start_image_fetch(u, self.cookie_jar.clone())));
            }
        }
        if (!self.fetches.is_empty()
            || !self.img_fetches.is_empty()
            || !self.css_fetches.is_empty()
            || !self.script_fetches.is_empty())
            && self.poll_timer.is_none()
        {
            self.poll_timer = Some(self.cx.every(50, Msg::PollNet));
        }
    }

    fn build_internal_list_html(title: &str, items: &[Bookmark], empty_msg: &str) -> String {
        let mut h = format!(
            "<html><head><style>body{{max-width:780px;margin:28px auto;padding:0 20px;font-family:sans-serif;}}h1{{margin-bottom:8px;}}nav{{margin-bottom:16px;font-size:13px;}}ul{{list-style:none;padding:0;}}li{{padding:10px 12px;margin:6px 0;border-radius:8px;border:1px solid #8884;}}small{{display:block;opacity:0.7;font-size:12px;margin-top:2px;}}</style></head><body><h1>{title}</h1><nav><a href=\"vela://newtab\">New Tab</a> · <a href=\"vela://bookmarks\">Bookmarks</a> · <a href=\"vela://history\">History</a></nav>"
        );
        if items.is_empty() {
            h.push_str("<p>");
            h.push_str(empty_msg);
            h.push_str("</p>");
        } else {
            h.push_str("<ul>");
            for b in items {
                h.push_str("<li><a href=\"");
                for ch in b.url.chars() {
                    match ch {
                        '&' => h.push_str("&amp;"),
                        '<' => h.push_str("&lt;"),
                        '>' => h.push_str("&gt;"),
                        '"' => h.push_str("&quot;"),
                        _ => h.push(ch),
                    }
                }
                h.push_str("\">");
                for ch in b.title.chars() {
                    match ch {
                        '&' => h.push_str("&amp;"),
                        '<' => h.push_str("&lt;"),
                        '>' => h.push_str("&gt;"),
                        _ => h.push(ch),
                    }
                }
                h.push_str("</a><small>");
                for ch in b.url.chars() {
                    match ch {
                        '&' => h.push_str("&amp;"),
                        '<' => h.push_str("&lt;"),
                        '>' => h.push_str("&gt;"),
                        _ => h.push(ch),
                    }
                }
                h.push_str("</small></li>");
            }
            h.push_str("</ul>");
        }
        h.push_str("</body></html>");
        h
    }

    fn scroll_to_fragment(&mut self, ui: &mut Ui<Msg>, frag: &str) -> bool {
        let name = frag.strip_prefix('#').unwrap_or(frag);
        if name.is_empty() {
            return false;
        }
        let target_y = {
            let tab = &self.tabs[self.active];
            tab.layout.as_ref().and_then(|d| d.anchors.get(name).copied())
        };
        if let Some(y) = target_y {
            let tab = &mut self.tabs[self.active];
            tab.scroll_y = y.clamp(0, tab.max_scroll_y);
            self.redraw_view(ui);
            return true;
        }
        false
    }

    fn open_in_new_tab(&mut self, ui: &mut Ui<Msg>, url: String) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab::new(id));
        self.active = self.tabs.len() - 1;
        self.navigate(ui, url, true);
    }

    fn navigate(&mut self, ui: &mut Ui<Msg>, url: String, push_history: bool) {
        self.navigate_with_post(ui, url, None, push_history);
    }

    fn navigate_with_post(
        &mut self,
        ui: &mut Ui<Msg>,
        url: String,
        post_body: Option<Vec<u8>>,
        push_history: bool,
    ) {
        if url.starts_with('#') {
            self.scroll_to_fragment(ui, &url);
            return;
        }
        if let Some((base_part, frag)) = url.split_once('#') {
            let cur_base = self.tabs[self.active].url.split('#').next().unwrap_or("");
            if !frag.is_empty() && base_part == cur_base {
                if self.scroll_to_fragment(ui, frag) {
                    return;
                }
            }
        }

        let tab_id = self.tabs[self.active].id;
        self.cancel_tab_fetch(tab_id);

        let tab = &mut self.tabs[self.active];
        if push_history && tab.url != url {
            let cur_idx = tab.hist_idx;
            if let Some(entry) = tab.history.get_mut(cur_idx) {
                entry.1 = tab.scroll_y;
            }
            tab.history.truncate(tab.hist_idx + 1);
            tab.history.push((url.clone(), 0));
            tab.hist_idx = tab.history.len() - 1;
            tab.pending_scroll = None;
        }
        tab.url = url.clone();
        tab.title = title_for_url(&url);
        tab.scroll_y = 0;
        tab.max_scroll_y = 0;
        tab.focused_node = None;
        tab.invalidate_layout();

        if url == NEWTAB_URL {
            tab.content = PageContent::NewTab;
            self.sync_ui(ui);
            return;
        }
        if url == HISTORY_URL || url == BOOKMARKS_URL {
            let html = if url == HISTORY_URL {
                Self::build_internal_list_html(tr("History"), &self.history, "No history yet.")
            } else {
                Self::build_internal_list_html(tr("Bookmarks"), &self.bookmarks, "No bookmarks yet.")
            };
            let doc = parse_html(&html, None);
            let mut ex = maxos_html::Extractor::new(
                maxos_html::Kind::Html,
                maxos_html::Options::default(),
                Some("utf-8"),
            );
            ex.push(html.as_bytes());
            let reader = ex.finish();
            tab.content = PageContent::Html {
                doc,
                reader,
                base_url: None,
                status: 200,
                cut: false,
            };
            self.sync_ui(ui);
            return;
        }

        tab.content = PageContent::Loading(url.clone());
        let handle = start_fetch(tab_id, url, post_body, self.cookie_jar.clone());
        self.fetches.push(handle);
        if self.poll_timer.is_none() {
            self.poll_timer = Some(self.cx.every(50, Msg::PollNet));
        }
        self.sync_ui(ui);
    }

    fn apply_outcome(&mut self, ui: &mut Ui<Msg>, tab_id: u32, outcome: FetchOutcome) {
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        let tab = &mut self.tabs[idx];
        tab.invalidate_layout();
        tab.scroll_y = 0;
        match outcome {
            FetchOutcome::Html { final_url, title, doc, reader, status, cut } => {
                tab.url = final_url.clone();
                tab.title = title.clone();
                record_history(&mut self.history, &final_url, &title);
                let base_url = url::request(&final_url).ok();
                let refresh_target = doc.meta_refresh.clone();
                let css_urls = doc.stylesheet_urls.clone();
                let img_urls = collect_image_urls(&doc);
                let script_urls = doc.script_urls.clone();
                tab.content = PageContent::Html { doc, reader, base_url, status, cut };
                for su in script_urls {
                    if let Some((_, cached_js)) = self.script_cache.iter().find(|(u, _)| u == &su).cloned() {
                        if let PageContent::Html { doc, base_url, .. } = &mut self.tabs[idx].content {
                            apply_external_scripts(doc, base_url.as_ref(), &self.script_cache, &[cached_js]);
                        }
                    } else if !self.failed_urls.iter().any(|u| u == &su)
                        && !self.script_fetches.iter().any(|(t, f)| *t == tab_id && f.url == su)
                        && !self.script_queue.iter().any(|(t, u)| *t == tab_id && u == &su)
                    {
                        self.script_queue.push((tab_id, su));
                    }
                }
                for cu in css_urls {
                    if !self.failed_urls.iter().any(|u| u == &cu)
                        && !self.css_cache.iter().any(|(u, _)| u == &cu)
                        && !self.css_fetches.iter().any(|(_, f)| f.url == cu)
                        && !self.css_queue.iter().any(|(t, u)| *t == tab_id && u == &cu)
                    {
                        self.css_queue.push((tab_id, cu));
                    }
                }
                for iu in img_urls {
                    if !self.failed_urls.iter().any(|u| u == &iu)
                        && !self.img_cache.iter().any(|(u, _)| u == &iu)
                        && !self.img_fetches.iter().any(|(_, f)| f.url == iu)
                        && !self.img_queue.iter().any(|(t, u)| *t == tab_id && u == &iu)
                    {
                        self.img_queue.push((tab_id, iu));
                    }
                }
                self.pump_queues();
                if let Some(target) = refresh_target {
                    if idx == self.active && target != final_url {
                        self.navigate(ui, target, true);
                        return;
                    }
                }
            }
            FetchOutcome::PlainText { final_url, text } => {
                tab.url = final_url.clone();
                tab.title = title_for_url(&final_url);
                record_history(&mut self.history, &final_url, &tab.title);
                tab.content = PageContent::PlainText(text);
            }
            FetchOutcome::Image { final_url, surface } => {
                tab.url = final_url.clone();
                tab.title = title_for_url(&final_url);
                record_history(&mut self.history, &final_url, &tab.title);
                tab.content = PageContent::Image(surface);
            }
            FetchOutcome::Downloaded { final_url, path, bytes } => {
                tab.url = final_url;
                tab.title = String::from(tr("Download complete"));
                tab.content = PageContent::Downloaded { path, bytes };
            }
            FetchOutcome::Error { message } => {
                tab.content = PageContent::Error(message);
            }
        }
        if idx == self.active {
            self.sync_ui(ui);
        } else {
            self.redraw_tabs(ui);
        }
    }

    fn sync_ui(&mut self, ui: &mut Ui<Msg>) {
        let tab = &self.tabs[self.active];
        ui.set_enabled(self.ids.back_btn, tab.can_back());
        ui.set_enabled(self.ids.fwd_btn, tab.can_forward());
        let loading = tab.is_loading();
        ui.set_visible(self.ids.reload_btn, !loading);
        ui.set_visible(self.ids.stop_btn, loading);
        ui.set_text(self.ids.url_field, &tab.url);
        ui.set_enabled(self.ids.bm_btn, tab.url != NEWTAB_URL);
        ui.set_text(self.ids.zoom_label, &format!("{}%", tab.zoom_pct));
        let status = if tab.is_loading() {
            String::from(tr("Loading\u{2026}"))
        } else if let Some(h) = &self.link_hover {
            h.clone()
        } else if tab.url == NEWTAB_URL {
            String::from(tr("Ready"))
        } else {
            let pending_js = self.script_fetches.len() + self.script_queue.len();
            let pending_css = self.css_fetches.len() + self.css_queue.len();
            let pending_img = self.img_fetches.len() + self.img_queue.len();
            let mut extra = String::new();
            if let PageContent::Html { status: code, cut, .. } = &tab.content {
                if *code >= 400 {
                    extra.push_str(&format!(" [HTTP {code}]"));
                }
                if *cut {
                    extra.push_str(" [cut]");
                }
            }
            if pending_js > 0 || pending_css > 0 || pending_img > 0 {
                extra.push_str(&format!(" [js:{pending_js} css:{pending_css} img:{pending_img}]"));
            }
            format!("{}{}", tab.url, extra)
        };
        ui.set_text(self.ids.status_label, &status);
        self.redraw_tabs(ui);
        self.redraw_view(ui);
    }

    fn redraw_tabs(&mut self, ui: &mut Ui<Msg>) {
        let tabs: Vec<(String, bool)> = self
            .tabs
            .iter()
            .map(|t| (t.title.clone(), t.is_loading()))
            .collect();
        let active = self.active;
        let hover = self.tab_hover;
        let mut rects = Vec::new();
        let mut new_r = Rect::EMPTY;
        ui.draw_canvas(self.ids.tabs_canvas, |d| {
            let sz = d.size();
            draw_tab_bar(&mut d.canvas, sz, d.theme, d.glyphs, &tabs, active, hover, &mut rects, &mut new_r);
        });
        self.tab_rects = rects;
        self.new_tab_rect = new_r;
    }

    fn redraw_view(&mut self, ui: &mut Ui<Msg>) {
        let tab = &mut self.tabs[self.active];
        let hover = self.card_hover;
        let images = &self.img_cache;
        let external_css = &self.css_cache;
        let bookmarks = &self.bookmarks;
        let mut cards = Vec::new();
        let mut drawn_sz = self.view_size;
        ui.draw_canvas(self.ids.view_canvas, |d| {
            let sz = d.size();
            drawn_sz = sz;
            draw_viewport(&mut d.canvas, sz, d.theme, d.glyphs, tab, images, external_css, bookmarks, hover, &mut cards);
        });
        self.view_size = drawn_sz;
        self.card_rects = cards;
        let active_tid = self.tabs[self.active].id;
        let bg_urls = self.tabs[self.active]
            .layout
            .as_ref()
            .map(|l| l.bg_image_urls.clone())
            .unwrap_or_default();
        if !bg_urls.is_empty() {
            let mut queued_any = false;
            for iu in bg_urls {
                if !self.failed_urls.iter().any(|u| u == &iu)
                    && !self.img_cache.iter().any(|(u, _)| u == &iu)
                    && !self.img_fetches.iter().any(|(_, f)| f.url == iu)
                    && !self.img_queue.iter().any(|(t, u)| *t == active_tid && u == &iu)
                {
                    self.img_queue.push((active_tid, iu));
                    queued_any = true;
                }
            }
            if queued_any {
                self.pump_queues();
            }
        }
    }

    fn link_at(&self, pos: Point) -> Option<&LinkHit> {
        let tab = &self.tabs[self.active];
        let doc = tab.layout.as_ref()?;
        let doc_pos = Point::new(pos.x, pos.y + tab.scroll_y);
        doc.links.iter().find(|l| l.rect.contains(doc_pos))
    }

    fn input_at(&self, pos: Point) -> Option<&InputHit> {
        let tab = &self.tabs[self.active];
        let doc = tab.layout.as_ref()?;
        let doc_pos = Point::new(pos.x, pos.y + tab.scroll_y);
        doc.inputs.iter().find(|h| h.rect.contains(doc_pos))
    }

    fn submit_focused_form(&mut self, ui: &mut Ui<Msg>, control: NodeId) {
        let sub_opt = {
            let tab = &self.tabs[self.active];
            if let PageContent::Html { doc, base_url, .. } = &tab.content {
                build_form_submit(&doc.dom, control, base_url.as_ref())
            } else {
                None
            }
        };
        if let Some(sub) = sub_opt {
            self.navigate_with_post(ui, sub.url, sub.post_body, true);
        }
    }
}

impl App for VelaApp {
    type Msg = Msg;

    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        match msg {
            Msg::PollNet => {
                let mut done = Vec::new();
                for (i, f) in self.fetches.iter().enumerate() {
                    if let Some(out) = f.poll() {
                        done.push((i, f.tab_id, out));
                    }
                }
                for &(i, _, _) in done.iter().rev() {
                    self.fetches.remove(i);
                }

                let mut script_done = Vec::new();
                for (i, (tid, f)) in self.script_fetches.iter().enumerate() {
                    if let Some(res) = f.poll() {
                        script_done.push((i, *tid, f.url.clone(), res));
                    }
                }
                for &(i, _, _, _) in script_done.iter().rev() {
                    self.script_fetches.remove(i);
                }

                let mut css_done = Vec::new();
                for (i, (tid, f)) in self.css_fetches.iter().enumerate() {
                    if let Some(res) = f.poll() {
                        css_done.push((i, *tid, f.url.clone(), res));
                    }
                }
                for &(i, _, _, _) in css_done.iter().rev() {
                    self.css_fetches.remove(i);
                }

                let mut img_done = Vec::new();
                for (i, (tid, f)) in self.img_fetches.iter().enumerate() {
                    if let Some(res) = f.poll() {
                        img_done.push((i, *tid, f.url.clone(), res));
                    }
                }
                for &(i, _, _, _) in img_done.iter().rev() {
                    self.img_fetches.remove(i);
                }

                let had_done = !done.is_empty();
                for (_, tid, out) in done {
                    self.apply_outcome(ui, tid, out);
                }
                let mut relayout_css = false;
                for (_, tid, u, res) in script_done {
                    if let Some(js_text) = res {
                        if self.script_cache.len() >= 128 {
                            self.script_cache.remove(0);
                        }
                        self.script_cache.push((u, js_text.clone()));
                        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tid) {
                            if let PageContent::Html { doc, base_url, .. } = &mut t.content {
                                apply_external_scripts(doc, base_url.as_ref(), &self.script_cache, &[js_text]);
                                let new_css = doc.stylesheet_urls.clone();
                                let new_imgs = collect_image_urls(doc);
                                t.invalidate_layout();
                                if t.id == self.tabs[self.active].id {
                                    relayout_css = true;
                                }
                                for cu in new_css {
                                    if !self.failed_urls.iter().any(|x| x == &cu)
                                        && !self.css_cache.iter().any(|(x, _)| x == &cu)
                                        && !self.css_fetches.iter().any(|(_, f)| f.url == cu)
                                        && !self.css_queue.iter().any(|(qt, x)| *qt == tid && x == &cu)
                                    {
                                        self.css_queue.push((tid, cu));
                                    }
                                }
                                for iu in new_imgs {
                                    if !self.failed_urls.iter().any(|x| x == &iu)
                                        && !self.img_cache.iter().any(|(x, _)| x == &iu)
                                        && !self.img_fetches.iter().any(|(_, f)| f.url == iu)
                                        && !self.img_queue.iter().any(|(qt, x)| *qt == tid && x == &iu)
                                    {
                                        self.img_queue.push((tid, iu));
                                    }
                                }
                            }
                        }
                    } else {
                        self.record_failed_url(u);
                    }
                }
                for (_, tid, u, res) in css_done {
                    if let Some(css_text) = res {
                        for imp in extract_css_imports(&css_text, &u) {
                            if !self.failed_urls.iter().any(|x| x == &imp)
                                && !self.css_cache.iter().any(|(x, _)| x == &imp)
                                && !self.css_fetches.iter().any(|(_, f)| f.url == imp)
                                && !self.css_queue.iter().any(|(qt, x)| *qt == tid && x == &imp)
                            {
                                self.css_queue.push((tid, imp));
                            }
                        }
                        if self.css_cache.len() >= 128 {
                            self.css_cache.remove(0);
                        }
                        self.css_cache.push((u, css_text));
                        relayout_css = true;
                    } else {
                        self.record_failed_url(u);
                    }
                }
                for (_, _tid, u, res) in img_done {
                    if let Some(surf) = res {
                        if self.img_cache.len() >= 256 {
                            self.img_cache.remove(0);
                        }
                        self.img_cache.push((u, surf));
                        self.pending_img_relayout = true;
                    } else {
                        self.record_failed_url(u);
                    }
                }
                self.pump_queues();
                self.poll_ticks = self.poll_ticks.wrapping_add(1);
                let queues_empty = self.fetches.is_empty()
                    && self.img_fetches.is_empty()
                    && self.css_fetches.is_empty()
                    && self.script_fetches.is_empty();
                if queues_empty {
                    if let Some(t) = self.poll_timer.take() {
                        self.cx.cancel(t);
                    }
                }
                let do_img_relayout = self.pending_img_relayout && (queues_empty || self.poll_ticks % 8 == 0);
                if relayout_css || do_img_relayout {
                    self.pending_img_relayout = false;
                    self.tabs[self.active].invalidate_layout();
                    self.sync_ui(ui);
                } else if had_done {
                    self.sync_ui(ui);
                }
            }
            Msg::Back => {
                let next_entry = {
                    let tab = &mut self.tabs[self.active];
                    if tab.hist_idx > 0 {
                        let cur = tab.hist_idx;
                        if let Some(e) = tab.history.get_mut(cur) {
                            e.1 = tab.scroll_y;
                        }
                        tab.hist_idx -= 1;
                        let entry = tab.history[tab.hist_idx].clone();
                        tab.pending_scroll = Some(entry.1);
                        Some(entry.0)
                    } else {
                        None
                    }
                };
                if let Some(u) = next_entry {
                    self.navigate(ui, u, false);
                }
            }
            Msg::Forward => {
                let next_entry = {
                    let tab = &mut self.tabs[self.active];
                    if tab.hist_idx + 1 < tab.history.len() {
                        let cur = tab.hist_idx;
                        if let Some(e) = tab.history.get_mut(cur) {
                            e.1 = tab.scroll_y;
                        }
                        tab.hist_idx += 1;
                        let entry = tab.history[tab.hist_idx].clone();
                        tab.pending_scroll = Some(entry.1);
                        Some(entry.0)
                    } else {
                        None
                    }
                };
                if let Some(u) = next_entry {
                    self.navigate(ui, u, false);
                }
            }
            Msg::FocusUrl => {
                ui.focus(self.ids.url_field);
            }
            Msg::NewTab => {
                let id = self.next_id;
                self.next_id += 1;
                self.tabs.push(Tab::new(id));
                self.active = self.tabs.len() - 1;
                self.sync_ui(ui);
                ui.focus(self.ids.url_field);
            }
            Msg::CloseTab => {
                if self.tabs.len() > 1 {
                    let tid = self.tabs[self.active].id;
                    self.cancel_tab_fetch(tid);
                    self.tabs.remove(self.active);
                    if self.active >= self.tabs.len() {
                        self.active = self.tabs.len() - 1;
                    }
                    self.sync_ui(ui);
                }
            }
            Msg::NextTab => {
                if self.tabs.len() > 1 {
                    self.active = (self.active + 1) % self.tabs.len();
                    self.sync_ui(ui);
                }
            }
            Msg::ReloadOrStop => {
                let tab = &self.tabs[self.active];
                let tid = tab.id;
                let url = tab.url.clone();
                if tab.is_loading() {
                    self.cancel_tab_fetch(tid);
                    self.tabs[self.active].content = PageContent::Error(String::from(tr("Cancelled")));
                    self.sync_ui(ui);
                } else {
                    self.failed_urls.clear();
                    self.navigate(ui, url, false);
                }
            }
            Msg::Home => {
                self.navigate(ui, String::from(NEWTAB_URL), true);
            }
            Msg::SubmitUrl => {
                let raw = String::from(ui.text(self.ids.url_field));
                let url = normalize_input(&raw);
                self.navigate(ui, url, true);
            }
            Msg::ToggleBookmark => {
                let tab = &self.tabs[self.active];
                if tab.url == NEWTAB_URL {
                    return;
                }
                if let Some(pos) = self.bookmarks.iter().position(|b| b.url == tab.url) {
                    self.bookmarks.remove(pos);
                    ui.set_text(self.ids.status_label, tr("Bookmark removed"));
                } else {
                    self.bookmarks.insert(
                        0,
                        Bookmark {
                            title: tab.title.clone(),
                            url: tab.url.clone(),
                        },
                    );
                    ui.set_text(self.ids.status_label, tr("Bookmark added"));
                }
                save_bookmarks(&self.bookmarks);
            }
            Msg::ToggleReader => {
                let tab = &mut self.tabs[self.active];
                tab.reader_mode = !tab.reader_mode;
                tab.scroll_y = 0;
                tab.invalidate_layout();
                self.redraw_view(ui);
            }
            Msg::ZoomIn => {
                let tab = &mut self.tabs[self.active];
                tab.zoom_pct = (tab.zoom_pct + 10).min(200);
                tab.invalidate_layout();
                self.sync_ui(ui);
            }
            Msg::ZoomOut => {
                let tab = &mut self.tabs[self.active];
                tab.zoom_pct = tab.zoom_pct.saturating_sub(10).max(50);
                tab.invalidate_layout();
                self.sync_ui(ui);
            }
            Msg::ZoomReset => {
                let tab = &mut self.tabs[self.active];
                tab.zoom_pct = 100;
                tab.invalidate_layout();
                self.sync_ui(ui);
            }
            Msg::TabCanvas(ev) => match ev {
                CanvasEvent::PointerMove { pos, .. } => {
                    let h = self.tab_rects.iter().position(|(r, _)| r.contains(pos));
                    if h != self.tab_hover {
                        self.tab_hover = h;
                        self.redraw_tabs(ui);
                    }
                }
                CanvasEvent::PointerLeave => {
                    if self.tab_hover.take().is_some() {
                        self.redraw_tabs(ui);
                    }
                }
                CanvasEvent::PointerDown { pos, button: MouseButton::Left, .. } => {
                    if self.new_tab_rect.contains(pos) {
                        let id = self.next_id;
                        self.next_id += 1;
                        self.tabs.push(Tab::new(id));
                        self.active = self.tabs.len() - 1;
                        self.sync_ui(ui);
                        return;
                    }
                    for (i, (tr, cr)) in self.tab_rects.iter().enumerate() {
                        if cr.contains(pos) {
                            if self.tabs.len() > 1 {
                                let tid = self.tabs[i].id;
                                self.cancel_tab_fetch(tid);
                                self.tabs.remove(i);
                                if self.active >= self.tabs.len() {
                                    self.active = self.tabs.len() - 1;
                                } else if i < self.active {
                                    self.active -= 1;
                                }
                                self.sync_ui(ui);
                            }
                            return;
                        }
                        if tr.contains(pos) {
                            self.active = i;
                            self.sync_ui(ui);
                            return;
                        }
                    }
                }
                _ => {}
            },
            Msg::ViewCanvas(ev) => match ev {
                CanvasEvent::Resized(sz) => {
                    self.view_size = sz;
                    self.tabs[self.active].invalidate_layout();
                    self.redraw_view(ui);
                }
                CanvasEvent::Scroll { dy, .. } => {
                    let tab = &mut self.tabs[self.active];
                    let next = (tab.scroll_y - dy * 40).clamp(0, tab.max_scroll_y);
                    if next != tab.scroll_y {
                        tab.scroll_y = next;
                        self.redraw_view(ui);
                    }
                }
                CanvasEvent::KeyDown { key, mods } => {
                    if let Some(nid) = self.tabs[self.active].focused_node {
                        match key {
                            Key::Backspace => {
                                if let PageContent::Html { doc, .. } = &mut self.tabs[self.active].content {
                                    if let NodeData::Element(el) = &mut doc.dom.get_mut(nid).data {
                                        let mut val = el.current_value().unwrap_or("").to_string();
                                        val.pop();
                                        el.value = Some(val);
                                    }
                                    self.tabs[self.active].invalidate_layout();
                                    self.redraw_view(ui);
                                    return;
                                }
                            }
                            Key::Enter => {
                                self.submit_focused_form(ui, nid);
                                return;
                            }
                            Key::Escape => {
                                self.tabs[self.active].focused_node = None;
                                self.tabs[self.active].invalidate_layout();
                                self.redraw_view(ui);
                                return;
                            }
                            _ => {}
                        }
                    }
                    let next_opt = {
                        let tab = &self.tabs[self.active];
                        match key {
                            Key::Down => Some((tab.scroll_y + 48).clamp(0, tab.max_scroll_y)),
                            Key::Up => Some((tab.scroll_y - 48).clamp(0, tab.max_scroll_y)),
                            Key::PageDown => Some((tab.scroll_y + (self.view_size.h - 60).max(120)).clamp(0, tab.max_scroll_y)),
                            Key::PageUp => Some((tab.scroll_y - (self.view_size.h - 60).max(120)).clamp(0, tab.max_scroll_y)),
                            Key::Char(' ') => {
                                let pg = (self.view_size.h - 60).max(120);
                                let delta = if mods.shift { -pg } else { pg };
                                Some((tab.scroll_y + delta).clamp(0, tab.max_scroll_y))
                            }
                            Key::Home => Some(0),
                            Key::End => Some(tab.max_scroll_y),
                            _ => None,
                        }
                    };
                    if let Some(next) = next_opt {
                        let tab = &mut self.tabs[self.active];
                        if next != tab.scroll_y {
                            tab.scroll_y = next;
                            self.redraw_view(ui);
                        }
                    }
                }
                CanvasEvent::Text(ch) => {
                    if !ch.is_control() {
                        if let Some(nid) = self.tabs[self.active].focused_node {
                            if let PageContent::Html { doc, .. } = &mut self.tabs[self.active].content {
                                if let NodeData::Element(el) = &mut doc.dom.get_mut(nid).data {
                                    let mut val = el.current_value().unwrap_or("").to_string();
                                    val.push(ch);
                                    el.value = Some(val);
                                }
                                self.tabs[self.active].invalidate_layout();
                                self.redraw_view(ui);
                            }
                        }
                    }
                }
                CanvasEvent::Paste(text) => {
                    if let Some(nid) = self.tabs[self.active].focused_node {
                        if let PageContent::Html { doc, .. } = &mut self.tabs[self.active].content {
                            if let NodeData::Element(el) = &mut doc.dom.get_mut(nid).data {
                                let mut val = el.current_value().unwrap_or("").to_string();
                                val.push_str(&text);
                                el.value = Some(val);
                            }
                            self.tabs[self.active].invalidate_layout();
                            self.redraw_view(ui);
                        }
                    }
                }
                CanvasEvent::PointerMove { pos, .. } => {
                    let want_cursor;
                    if matches!(self.tabs[self.active].content, PageContent::NewTab) {
                        let h = self.card_rects.iter().position(|(r, _)| r.contains(pos));
                        want_cursor = if h.is_some() { CursorShape::Pointer } else { CursorShape::Default };
                        if h != self.card_hover {
                            self.card_hover = h;
                            let st = match h {
                                Some(i) => self.card_rects[i].1.as_str(),
                                None => tr("Ready"),
                            };
                            ui.set_text(self.ids.status_label, st);
                            self.redraw_view(ui);
                        }
                    } else {
                        let href = self.link_at(pos).map(|l| l.href.clone());
                        let over_input = self.input_at(pos).is_some();
                        want_cursor = if href.is_some() {
                            CursorShape::Pointer
                        } else if over_input {
                            CursorShape::Text
                        } else {
                            CursorShape::Default
                        };
                        if href != self.link_hover {
                            self.link_hover = href;
                            let st = self
                                .link_hover
                                .as_deref()
                                .unwrap_or(self.tabs[self.active].url.as_str());
                            ui.set_text(self.ids.status_label, st);
                        }
                    }
                    if want_cursor != self.last_cursor {
                        self.last_cursor = want_cursor;
                        ui.set_cursor(self.ids.view_canvas, want_cursor);
                    }
                }
                CanvasEvent::PointerLeave => {
                    if self.last_cursor != CursorShape::Default {
                        self.last_cursor = CursorShape::Default;
                        ui.set_cursor(self.ids.view_canvas, CursorShape::Default);
                    }
                    if self.card_hover.take().is_some() {
                        ui.set_text(self.ids.status_label, tr("Ready"));
                        self.redraw_view(ui);
                    }
                    if self.link_hover.take().is_some() {
                        ui.set_text(self.ids.status_label, &self.tabs[self.active].url);
                    }
                }
                CanvasEvent::PointerDown { pos, button: MouseButton::Middle, .. } => {
                    if matches!(self.tabs[self.active].content, PageContent::NewTab) {
                        if let Some(i) = self.card_rects.iter().position(|(r, _)| r.contains(pos)) {
                            let target = self.card_rects[i].1.clone();
                            self.open_in_new_tab(ui, target);
                        }
                    } else if let Some(hit) = self.link_at(pos).cloned() {
                        self.open_in_new_tab(ui, hit.href);
                    }
                }
                CanvasEvent::PointerDown { pos, button: MouseButton::Left, mods } => {
                    if matches!(self.tabs[self.active].content, PageContent::NewTab) {
                        if let Some(i) = self.card_rects.iter().position(|(r, _)| r.contains(pos)) {
                            let target = self.card_rects[i].1.clone();
                            self.card_hover = None;
                            if mods.ctrl {
                                self.open_in_new_tab(ui, target);
                            } else {
                                self.navigate(ui, target, true);
                            }
                        }
                    } else if pos.x >= self.view_size.w - 14 && self.tabs[self.active].max_scroll_y > 0 {
                        let tab = &mut self.tabs[self.active];
                        let vh = self.view_size.h.max(1);
                        let ratio = (pos.y as f32 / vh as f32).clamp(0.0, 1.0);
                        tab.scroll_y = (ratio * tab.max_scroll_y as f32) as i32;
                        self.redraw_view(ui);
                    } else if let Some(ih) = self.input_at(pos).cloned() {
                        match ih.kind {
                            InputKind::Submit => self.submit_focused_form(ui, ih.node),
                            InputKind::Text => {
                                self.tabs[self.active].focused_node = Some(ih.node);
                                self.tabs[self.active].invalidate_layout();
                                self.redraw_view(ui);
                            }
                            InputKind::Checkbox => {
                                if let PageContent::Html { doc, .. } = &mut self.tabs[self.active].content {
                                    toggle_checkbox(&mut doc.dom, ih.node);
                                    self.tabs[self.active].invalidate_layout();
                                    self.redraw_view(ui);
                                }
                            }
                            InputKind::Radio => {
                                if let PageContent::Html { doc, .. } = &mut self.tabs[self.active].content {
                                    select_radio(&mut doc.dom, ih.node);
                                    self.tabs[self.active].invalidate_layout();
                                    self.redraw_view(ui);
                                }
                            }
                            InputKind::Select => {
                                if let PageContent::Html { doc, .. } = &mut self.tabs[self.active].content {
                                    cycle_select(&mut doc.dom, ih.node);
                                    self.tabs[self.active].invalidate_layout();
                                    self.redraw_view(ui);
                                }
                            }
                        }
                    } else if let Some(hit) = self.link_at(pos).cloned() {
                        self.tabs[self.active].focused_node = None;
                        self.link_hover = None;
                        if hit.new_tab || mods.ctrl {
                            self.open_in_new_tab(ui, hit.href);
                        } else {
                            self.navigate(ui, hit.href, true);
                        }
                    } else if self.tabs[self.active].focused_node.take().is_some() {
                        self.tabs[self.active].invalidate_layout();
                        self.redraw_view(ui);
                    }
                }
                _ => {}
            },
        }
    }
}

fn main() {
    let mut opts = WindowOptions::new("Vela", 960, 640)
        .min_size(640, 440);
    opts.icon = Some(Icon::Globe);
    let _ = maxos_app::run(opts, |ui, cx: &Context<Msg>| VelaApp::new(ui, cx));
}

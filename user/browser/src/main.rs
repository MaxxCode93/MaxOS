//! browser (Vela): native MaxOS web browser shell (Hito W-B1).

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use maxos_app::{Context, WindowOptions};
use maxos_gfx::{Color, GlyphCache, Path, Point, Rect, TextStyle, draw_text, measure};
use maxos_i18n::tr;
use maxos_ui::*;

maxos_rt::entry!(main);

const NEWTAB_URL: &str = "vela://newtab";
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
    Reload,
    Home,
    SubmitUrl,
    ToggleReader,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    TabCanvas(CanvasEvent),
    ViewCanvas(CanvasEvent),
}

struct Tab {
    id: u32,
    title: String,
    url: String,
    history: Vec<String>,
    hist_idx: usize,
    reader_mode: bool,
    zoom_pct: u16,
}

impl Tab {
    fn new(id: u32) -> Self {
        Self {
            id,
            title: String::from(tr("New Tab")),
            url: String::from(NEWTAB_URL),
            history: vec![String::from(NEWTAB_URL)],
            hist_idx: 0,
            reader_mode: false,
            zoom_pct: 100,
        }
    }

    fn can_back(&self) -> bool {
        self.hist_idx > 0
    }

    fn can_forward(&self) -> bool {
        self.hist_idx + 1 < self.history.len()
    }
}

struct Ids {
    tabs_canvas: WidgetId,
    back_btn: WidgetId,
    fwd_btn: WidgetId,
    url_field: WidgetId,
    reader_btn: WidgetId,
    zoom_label: WidgetId,
    view_canvas: WidgetId,
    status_label: WidgetId,
}

struct VelaApp {
    ids: Ids,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u32,
    tab_rects: Vec<(Rect, Rect)>, // (tab_rect, close_rect)
    new_tab_rect: Rect,
    tab_hover: Option<usize>,
    card_rects: Vec<Rect>,
    card_hover: Option<usize>,
}

fn normalize_input(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() || s == NEWTAB_URL {
        return String::from(NEWTAB_URL);
    }
    if s.starts_with("http://") || s.starts_with("https://") || s.starts_with("vela://") {
        return String::from(s);
    }
    if !s.contains(' ') && s.contains('.') {
        return format!("https://{s}");
    }
    let q = s.replace(' ', "+");
    format!("https://lite.duckduckgo.com/lite/?q={q}")
}

fn title_for_url(url: &str) -> String {
    if url == NEWTAB_URL {
        return String::from(tr("New Tab"));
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
    tabs: &[Tab],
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
    for (i, tab) in tabs.iter().enumerate() {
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

        // Title
        let text_x = r.x + px(10);
        let max_tw = (close_r.x - text_x - px(4)).max(12) as f32;
        let base_y = r.y + ((r.h - (lm.ascent - lm.descent) as i32) / 2) + lm.ascent as i32;
        let mut shown = String::new();
        for ch in tab.title.chars() {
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

        // Close X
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

    // '+' New Tab button (compact 24x24 square, vertically centered)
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

fn draw_viewport(
    c: &mut Canvas<'_>,
    size: Size,
    t: &Theme,
    g: &mut GlyphCache,
    tab: &Tab,
    card_hover: Option<usize>,
    card_rects: &mut Vec<Rect>,
) {
    let px = |v: i32| t.px(v);
    let pxf = |v: f32| t.pxf(v);
    let colors = t.colors;
    c.clear(colors.bg);
    card_rects.clear();

    if tab.url == NEWTAB_URL {
        let cx = size.w as f32 * 0.5;
        let top_y = px(54);
        draw_vela_emblem(c, cx, top_y as f32 + pxf(28.0), pxf(28.0), t);

        let title_ts = TextStyle::new(t.fonts.ui, pxf(24.0), colors.text);
        let tlm = title_ts.line_metrics();
        let brand = "Vela";
        let bw = measure(&title_ts, brand) as i32;
        draw_text(
            c,
            g,
            &title_ts,
            Point::new((size.w - bw) / 2, top_y + px(70) + tlm.ascent as i32),
            brand,
        );

        let sub_ts = TextStyle::new(t.fonts.ui, pxf(13.0), colors.text_dim);
        let slm = sub_ts.line_metrics();
        let sub = tr("Fast, lightweight MaxOS web browser");
        let sw = measure(&sub_ts, sub) as i32;
        draw_text(
            c,
            g,
            &sub_ts,
            Point::new((size.w - sw) / 2, top_y + px(104) + slm.ascent as i32),
            sub,
        );

        // Quick-access 2x2 cards
        let cols = 2;
        let card_w = ((size.w - px(96)) / 2).clamp(px(160), px(250));
        let card_h = px(68);
        let gap = px(14);
        let grid_w = cols * card_w + gap;
        let start_x = (size.w - grid_w) / 2;
        let start_y = top_y + px(146);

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
            let hov = card_hover == Some(i);
            let bg = if hov { colors.control_hover } else { colors.surface };
            let bd = if hov { colors.accent } else { colors.border };
            c.fill_rounded_rect(r, pxf(12.0), bg);
            c.stroke_rounded_rect(r, pxf(12.0), t.line() as f32, bd);

            let dot_r = pxf(5.0);
            c.fill_circle(r.x as f32 + pxf(16.0), r.y as f32 + pxf(22.0), dot_r, colors.accent);
            draw_text(
                c,
                g,
                &name_ts,
                Point::new(r.x + px(28), r.y + px(13) + nlm.ascent as i32),
                name,
            );
            let short = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
            draw_text(
                c,
                g,
                &url_ts,
                Point::new(r.x + px(28), r.y + px(38) + ulm.ascent as i32),
                short,
            );
            card_rects.push(r);
        }
    } else {
        // Page preview card (Hito W-B2/W-B3 will plug live HTTP+HTML rendering here)
        let card_w = (size.w - px(64)).clamp(px(280), px(640));
        let card_h = px(180);
        let r = Rect::new((size.w - card_w) / 2, px(48), card_w, card_h);
        c.fill_rounded_rect(r, pxf(12.0), colors.surface);
        c.stroke_rounded_rect(r, pxf(12.0), t.line() as f32, colors.border_strong);

        let h_ts = TextStyle::new(t.fonts.ui, pxf(17.0), colors.text);
        let b_ts = TextStyle::new(t.fonts.ui, pxf(13.0), colors.text_dim);
        let a_ts = TextStyle::new(t.fonts.ui, pxf(12.5), colors.accent);
        let hlm = h_ts.line_metrics();
        let blm = b_ts.line_metrics();
        let alm = a_ts.line_metrics();

        draw_text(c, g, &h_ts, Point::new(r.x + px(20), r.y + px(22) + hlm.ascent as i32), &tab.title);
        draw_text(c, g, &a_ts, Point::new(r.x + px(20), r.y + px(52) + alm.ascent as i32), &tab.url);

        let mode = if tab.reader_mode {
            tr("Reader mode: On")
        } else {
            tr("Reader mode: Off")
        };
        draw_text(c, g, &b_ts, Point::new(r.x + px(20), r.y + px(88) + blm.ascent as i32), mode);
        let note = tr("Network fetch & HTML layout engine coming in the next milestone.");
        draw_text(c, g, &b_ts, Point::new(r.x + px(20), r.y + px(116) + blm.ascent as i32), note);
    }
}

impl VelaApp {
    fn new(ui: &mut Ui<Msg>) -> Self {
        let mut ids = Ids {
            tabs_canvas: WidgetId::default(),
            back_btn: WidgetId::default(),
            fwd_btn: WidgetId::default(),
            url_field: WidgetId::default(),
            reader_btn: WidgetId::default(),
            zoom_label: WidgetId::default(),
            view_canvas: WidgetId::default(),
            status_label: WidgetId::default(),
        };

        ui.build(|b| {
            b.column().fill().children(|b| {
                // Tab strip (fixed 36px height, stretched horizontally)
                b.canvas(Color::TRANSPARENT)
                    .height(36)
                    .align(Align::Stretch)
                    .on_event(Msg::TabCanvas)
                    .bind(&mut ids.tabs_canvas);

                // Navigation toolbar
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
                        .on_click(Msg::Reload);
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
                        .icon(Icon::FileText)
                        .on_click(Msg::ToggleReader)
                        .bind(&mut ids.reader_btn);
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

                // Main page viewport
                b.canvas(Color::TRANSPARENT)
                    .fill()
                    .focusable()
                    .on_event(Msg::ViewCanvas)
                    .bind(&mut ids.view_canvas);

                // Status bar
                b.row().padding(6).spacing(8).align_items(Align::Center).children(|b| {
                    b.label(tr("Ready"))
                        .small()
                        .dim()
                        .fill()
                        .bind(&mut ids.status_label);
                });
            });
        });

        let mut app = Self {
            ids,
            tabs: vec![Tab::new(1)],
            active: 0,
            next_id: 2,
            tab_rects: Vec::new(),
            new_tab_rect: Rect::EMPTY,
            tab_hover: None,
            card_rects: Vec::new(),
            card_hover: None,
        };
        app.sync_ui(ui);
        app
    }

    fn navigate(&mut self, ui: &mut Ui<Msg>, url: String) {
        let tab = &mut self.tabs[self.active];
        if tab.url != url {
            tab.history.truncate(tab.hist_idx + 1);
            tab.history.push(url.clone());
            tab.hist_idx = tab.history.len() - 1;
        }
        tab.url = url.clone();
        tab.title = title_for_url(&url);
        self.sync_ui(ui);
    }

    fn sync_ui(&mut self, ui: &mut Ui<Msg>) {
        let tab = &self.tabs[self.active];
        ui.set_enabled(self.ids.back_btn, tab.can_back());
        ui.set_enabled(self.ids.fwd_btn, tab.can_forward());
        ui.set_text(self.ids.url_field, &tab.url);
        ui.set_text(self.ids.zoom_label, &format!("{}%", tab.zoom_pct));
        ui.set_text(self.ids.status_label, if tab.url == NEWTAB_URL { tr("Ready") } else { &tab.url });
        self.redraw_tabs(ui);
        self.redraw_view(ui);
    }

    fn redraw_tabs(&mut self, ui: &mut Ui<Msg>) {
        let tabs: Vec<Tab> = self
            .tabs
            .iter()
            .map(|t| Tab {
                id: t.id,
                title: t.title.clone(),
                url: t.url.clone(),
                history: Vec::new(),
                hist_idx: t.hist_idx,
                reader_mode: t.reader_mode,
                zoom_pct: t.zoom_pct,
            })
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
        let t = &self.tabs[self.active];
        let tab = Tab {
            id: t.id,
            title: t.title.clone(),
            url: t.url.clone(),
            history: Vec::new(),
            hist_idx: t.hist_idx,
            reader_mode: t.reader_mode,
            zoom_pct: t.zoom_pct,
        };
        let hover = self.card_hover;
        let mut cards = Vec::new();
        ui.draw_canvas(self.ids.view_canvas, |d| {
            let sz = d.size();
            draw_viewport(&mut d.canvas, sz, d.theme, d.glyphs, &tab, hover, &mut cards);
        });
        self.card_rects = cards;
    }
}

impl App for VelaApp {
    type Msg = Msg;

    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        match msg {
            Msg::Back => {
                let tab = &mut self.tabs[self.active];
                if tab.hist_idx > 0 {
                    tab.hist_idx -= 1;
                    tab.url = tab.history[tab.hist_idx].clone();
                    tab.title = title_for_url(&tab.url);
                    self.sync_ui(ui);
                }
            }
            Msg::Forward => {
                let tab = &mut self.tabs[self.active];
                if tab.hist_idx + 1 < tab.history.len() {
                    tab.hist_idx += 1;
                    tab.url = tab.history[tab.hist_idx].clone();
                    tab.title = title_for_url(&tab.url);
                    self.sync_ui(ui);
                }
            }
            Msg::Reload => {
                self.sync_ui(ui);
            }
            Msg::Home => {
                self.navigate(ui, String::from(NEWTAB_URL));
            }
            Msg::SubmitUrl => {
                let raw = String::from(ui.text(self.ids.url_field));
                let url = normalize_input(&raw);
                self.navigate(ui, url);
            }
            Msg::ToggleReader => {
                self.tabs[self.active].reader_mode = !self.tabs[self.active].reader_mode;
                self.redraw_view(ui);
            }
            Msg::ZoomIn => {
                let z = &mut self.tabs[self.active].zoom_pct;
                *z = (*z + 10).min(200);
                self.sync_ui(ui);
            }
            Msg::ZoomOut => {
                let z = &mut self.tabs[self.active].zoom_pct;
                *z = (*z).saturating_sub(10).max(50);
                self.sync_ui(ui);
            }
            Msg::ZoomReset => {
                self.tabs[self.active].zoom_pct = 100;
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
                CanvasEvent::PointerMove { pos, .. } => {
                    let h = self.card_rects.iter().position(|r| r.contains(pos));
                    if h != self.card_hover {
                        self.card_hover = h;
                        let st = match h {
                            Some(i) => QUICK_LINKS[i].1,
                            None => if self.tabs[self.active].url == NEWTAB_URL { tr("Ready") } else { &self.tabs[self.active].url },
                        };
                        ui.set_text(self.ids.status_label, st);
                        self.redraw_view(ui);
                    }
                }
                CanvasEvent::PointerLeave => {
                    if self.card_hover.take().is_some() {
                        let url = &self.tabs[self.active].url;
                        ui.set_text(self.ids.status_label, if url == NEWTAB_URL { tr("Ready") } else { url });
                        self.redraw_view(ui);
                    }
                }
                CanvasEvent::PointerDown { pos, button: MouseButton::Left, .. } => {
                    if let Some(i) = self.card_rects.iter().position(|r| r.contains(pos)) {
                        self.card_hover = None;
                        self.navigate(ui, String::from(QUICK_LINKS[i].1));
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
    let _ = maxos_app::run(opts, |ui, _cx: &Context<Msg>| VelaApp::new(ui));
}

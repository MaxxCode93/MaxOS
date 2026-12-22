//! The desktop shell built into the compositor: panel (launcher button, taskbar, status,
//! keyboard layout, clock, power), the app launcher, the quick-settings / power menu and the
//! Alt-Tab window switcher.
//!
//! Each element owns a small cached surface re-rendered only when its state changes; the
//! compositor blits it every frame it is damaged.

use maxos_i18n::tr;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use maxos_gfx::{
    draw_text, draw_text_elided, measure, BlitMode, Canvas, Color, Filter, GlyphCache, Path, Point, Rect, Size,
    Surface, TextStyle,
};
use maxos_ui::{ColorIcons, Icon, IconCache, Scale};

use crate::keymap::Layout;
use crate::look::{Look, PANEL_H, PANEL_H_COMPACT, PANEL_MARGIN};
use crate::window::Window;
use crate::{AppEntry, ClientId, NetworkKind, NetworkStatus, Status};

// ---------------------------------------------------------------------------------------------
// Small drawing helpers

/// A fixed-capacity string for formatting without allocation.
pub(crate) struct Buf<const N: usize> {
    b: [u8; N],
    n: usize,
}

impl<const N: usize> Buf<N> {
    pub fn new() -> Self {
        Buf { b: [0; N], n: 0 }
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n]).unwrap_or("")
    }
}

impl<const N: usize> Write for Buf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = N - self.n;
        let take = if s.len() <= room {
            s.len()
        } else {
            // Cut on a char boundary.
            (0..=room).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0)
        };
        self.b[self.n..self.n + take].copy_from_slice(&s.as_bytes()[..take]);
        self.n += take;
        Ok(())
    }
}

/// A UI-font style; `size` is logical (scaled here).
fn style(look: &Look, size: f32, color: Color) -> TextStyle<'static> {
    TextStyle::new(look.ui.fonts.ui, look.pxf(size), color)
}

/// Baseline that vertically centres a line of `st` in a box of height `h` starting at `y`.
fn baseline(st: &TextStyle<'_>, y: i32, h: i32) -> i32 {
    let lm = st.line_metrics();
    y + ((h as f32 + lm.ascent - lm.descent) / 2.0) as i32
}

fn text_centered(c: &mut Canvas<'_>, g: &mut GlyphCache, st: &TextStyle<'_>, r: Rect, s: &str) {
    let e = maxos_gfx::elide(st, s, r.w as f32);
    let x = r.x + ((r.w as f32 - e.width) / 2.0) as i32;
    draw_text_elided(c, g, st, Point::new(x, baseline(st, r.y, r.h)), s, r.w as f32);
}

/// Soft tints for launcher tiles, picked by app index: (background, icon) per theme.
fn tint(i: usize, dark: bool) -> (Color, Color) {
    const LIGHT: [(u32, u32); 6] = [
        (0xD5EEEA, 0x0C877C),
        (0xDCE8F7, 0x2F6DB5),
        (0xF6E8D3, 0xB86E12),
        (0xF5DEE2, 0xB83A55),
        (0xE6E1F4, 0x6650B0),
        (0xDDEDDA, 0x3C8A3A),
    ];
    const DARK: [(u32, u32); 6] = [
        (0x173D3A, 0x4FD1C0),
        (0x1B2E45, 0x7FB2EE),
        (0x3A2E1C, 0xEAB062),
        (0x3D2129, 0xEE8BA0),
        (0x2B2642, 0xB3A2F0),
        (0x203621, 0x8BD488),
    ];
    let (a, b) = if dark { DARK[i % 6] } else { LIGHT[i % 6] };
    (Color::hex(a), Color::hex(b))
}

// ---------------------------------------------------------------------------------------------
// Clock

/// Civil date from days since 1970-01-01 (proleptic Gregorian): (year, month 1..=12, day).
pub(crate) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    civil(days)
}

fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

/// What the clock shows for a given time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClockFace {
    /// Wall time: minutes since the epoch (local).
    Wall(i64),
    /// The same on a 12-hour clock ("2:05 PM").
    Wall12(i64),
    /// No real-time clock: minutes of uptime.
    Uptime(i64),
}

impl ClockFace {
    pub fn lines(self) -> (Buf<16>, Buf<24>) {
        let (mut a, mut b) = (Buf::new(), Buf::new());
        match self {
            ClockFace::Wall(min) | ClockFace::Wall12(min) => {
                let days = min.div_euclid(1440);
                let m = min.rem_euclid(1440);
                if let ClockFace::Wall12(_) = self {
                    let h = (m / 60 + 11) % 12 + 1;
                    let _ = write!(a, "{}:{:02} {}", h, m % 60, if m < 720 { "AM" } else { "PM" });
                } else {
                    let _ = write!(a, "{:02}:{:02}", m / 60, m % 60);
                }
                let wd = [tr("Thu"), tr("Fri"), tr("Sat"), tr("Sun"), tr("Mon"), tr("Tue"), tr("Wed")];
                let mo_names = [tr("Jan"), "Feb", "Mar", tr("Apr"), "May", "Jun", "Jul", tr("Aug"), "Sep", "Oct", "Nov", tr("Dec")];
                let (_, mo, d) = civil(days);
                let _ = write!(b, "{} {} {}", wd[days.rem_euclid(7) as usize], d, mo_names[(mo as usize - 1) % 12]);
            }
            ClockFace::Uptime(min) => {
                let _ = write!(a, "{}:{:02}", min / 60, min % 60);
                let _ = write!(b, "{}", tr("uptime"));
            }
        }
        (a, b)
    }
}

// ---------------------------------------------------------------------------------------------
// Panel

/// Something on the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelHit {
    /// The bar itself (no item).
    Bar,
    Launcher,
    Task(u32),
    Layout,
    Network,
    Status,
    Battery,
    Clock,
    Bell,
    Power,
}

pub(crate) struct Panel {
    pub rect: Rect,
    pub cache: Surface<'static>,
    /// The whole cache must be re-rendered.
    pub dirty: bool,
    /// Part of the cache (local) to re-render when not `dirty`: the bands of items whose
    /// look changed (a clock tick, a status gauge, a hover), so a tick repaints its item only.
    pub part: Rect,
    pub tasks: Vec<(u32, Rect)>,
    /// A battery item sits between the status meters and the clock (geometry shifts).
    pub battery: bool,
    pub compact: bool,
    pub hover: Option<PanelHit>,
    pub pressed: Option<PanelHit>,
    /// The UI scale its geometry is computed for.
    pub s: Scale,
}

const P_BTN: i32 = 38;

impl Panel {
    pub fn new(screen: Size, s: Scale) -> Panel {
        let mut p = Panel { rect: Rect::EMPTY, cache: Surface::new(0, 0), dirty: true, part: Rect::EMPTY, tasks: Vec::new(), battery: false, compact: false, hover: None, pressed: None, s };
        p.place(screen, s);
        p
    }

    pub fn place(&mut self, screen: Size, s: Scale) {
        self.place_mode(screen, s, self.compact);
    }

    pub fn place_mode(&mut self, screen: Size, s: Scale, compact: bool) {
        self.s = s;
        self.compact = compact;
        let h_logical = if compact { PANEL_H_COMPACT } else { PANEL_H };
        let (m, h) = (s.px(PANEL_MARGIN), s.px(h_logical));
        self.rect = Rect::new(m, screen.h - m - h, screen.w - 2 * m, h);
        self.dirty = true;
    }

    fn px(&self, v: i32) -> i32 {
        self.s.px(v)
    }

    fn y0(&self) -> i32 {
        let h = if self.compact { PANEL_H_COMPACT } else { PANEL_H };
        (self.px(h) - self.px(P_BTN)) / 2
    }

    pub fn launcher_btn(&self) -> Rect {
        Rect::new(self.px(6), self.y0(), self.px(P_BTN + 4), self.px(P_BTN))
    }
    pub fn power_btn(&self) -> Rect {
        let b = self.px(P_BTN);
        Rect::new(self.rect.w - self.px(6) - b, self.y0(), b, b)
    }
    /// Notification bell, between the clock and power (the approved order
    /// meters, battery, clock, power is preserved; the clock shifts left).
    pub fn bell_rect(&self) -> Rect {
        let p = self.power_btn();
        Rect::new(p.x - self.px(4 + P_BTN), self.y0(), self.px(P_BTN), self.px(P_BTN))
    }
    pub fn clock_rect(&self) -> Rect {
        let b = self.bell_rect();
        Rect::new(b.x - self.px(4 + 84), self.y0(), self.px(84), self.px(P_BTN))
    }
    /// Battery item, between network and the clock; only when present.
    pub fn battery_rect(&self) -> Option<Rect> {
        if !self.battery {
            return None;
        }
        let c = self.clock_rect();
        Some(Rect::new(c.x - self.px(4 + 78), self.y0(), self.px(78), self.px(P_BTN)))
    }
    /// Network item, always visible between the layout chip / status meters and battery (or clock).
    pub fn network_rect(&self) -> Rect {
        let anchor = self.battery_rect().map_or(self.clock_rect().x, |b| b.x);
        Rect::new(anchor - self.px(4 + P_BTN), self.y0(), self.px(P_BTN), self.px(P_BTN))
    }
    pub fn layout_rect(&self) -> Rect {
        // Without a battery: layout chip left of network, meters left of it.
        // With one: battery left of clock, network left of battery, meters left of network, chip left of them.
        let anchor = if self.battery { self.status_rect().x } else { self.network_rect().x };
        Rect::new(anchor - self.px(4 + 40), self.y0(), self.px(40), self.px(P_BTN))
    }
    pub fn status_rect(&self) -> Rect {
        let anchor = if self.battery { self.network_rect().x } else { self.layout_rect().x };
        Rect::new(anchor - self.px(4 + 64), self.y0(), self.px(64), self.px(P_BTN))
    }

    /// What an item draws into (panel-local): its rect, `None` for the bare bar.
    fn item_rect(&self, h: PanelHit) -> Option<Rect> {
        match h {
            PanelHit::Bar => None,
            PanelHit::Launcher => Some(self.launcher_btn()),
            PanelHit::Task(id) => self.tasks.iter().find(|(i, _)| *i == id).map(|(_, r)| *r),
            PanelHit::Layout => Some(self.layout_rect()),
            PanelHit::Network => Some(self.network_rect()),
            PanelHit::Status => Some(self.status_rect()),
            PanelHit::Battery => self.battery_rect(),
            PanelHit::Clock => Some(self.clock_rect()),
            PanelHit::Bell => Some(self.bell_rect()),
            PanelHit::Power => Some(self.power_btn()),
        }
    }

    /// The panel-local band repainted when only item `h` changes: the item's columns (plus
    /// a margin for text overhang) over the full panel height (task indicators sit below
    /// the button).
    pub fn band(&self, h: PanelHit) -> Option<Rect> {
        let r = self.item_rect(h)?;
        let m = self.px(4);
        Some(Rect::new(r.x - m, 0, r.w + 2 * m, self.rect.h).intersect(&Rect::new(0, 0, self.rect.w, self.rect.h)))
    }

    /// Lays out taskbar buttons: `items` are (window id, preferred width) in taskbar order.
    /// Buttons keep their preferred width when they fit, else share the room equally.
    pub fn layout_tasks(&mut self, items: &[(u32, i32)]) {
        self.tasks.clear();
        let x0 = self.launcher_btn().right() + self.px(10);
        let x1 = self.layout_rect().x.min(self.status_rect().x) - self.px(12);
        let n = items.len() as i32;
        if n == 0 {
            return;
        }
        let gap = self.px(4);
        let room = x1 - x0 - (n - 1) * gap;
        let total: i32 = items.iter().map(|(_, w)| *w).sum();
        let fair = (room / n).max(self.px(44));
        let mut x = x0;
        for &(id, pref) in items {
            let w = if total <= room { pref } else { pref.min(fair) };
            if x + w > x1 {
                break; // no room: the switcher still lists every window
            }
            self.tasks.push((id, Rect::new(x, self.y0(), w, self.px(P_BTN))));
            x += w + gap;
        }
    }

    /// Preferred width of a taskbar button showing `title`.
    pub fn task_width(look: &Look, title: &str) -> i32 {
        let st = style(look, 13.5, look.ui.colors.text);
        (look.px(10 + 18 + 8) + measure(&st, title) as i32 + look.px(14)).clamp(look.px(44), look.px(220))
    }

    /// Screen rect of a task button.
    pub fn task_rect(&self, id: u32) -> Option<Rect> {
        self.tasks.iter().find(|(i, _)| *i == id).map(|(_, r)| r.translate(self.rect.x, self.rect.y))
    }

    pub fn hit(&self, p: Point) -> Option<PanelHit> {
        if !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        if self.launcher_btn().contains(l) {
            return Some(PanelHit::Launcher);
        }
        if self.power_btn().contains(l) {
            return Some(PanelHit::Power);
        }
        if self.clock_rect().contains(l) {
            return Some(PanelHit::Clock);
        }
        if self.bell_rect().contains(l) {
            return Some(PanelHit::Bell);
        }
        if self.battery_rect().is_some_and(|r| r.contains(l)) {
            return Some(PanelHit::Battery);
        }
        if self.network_rect().contains(l) {
            return Some(PanelHit::Network);
        }
        if self.layout_rect().contains(l) {
            return Some(PanelHit::Layout);
        }
        if self.status_rect().contains(l) {
            return Some(PanelHit::Status);
        }
        Some(self.tasks.iter().find(|(_, r)| r.contains(l)).map_or(PanelHit::Bar, |(id, _)| PanelHit::Task(*id)))
    }
}

/// Everything the panel shows, gathered by the engine.
pub(crate) struct PanelState<'a> {
    pub wins: &'a [Window],
    pub focus: Option<u32>,
    pub launcher_open: bool,
    pub menu_open: bool,
    pub status: Status,
    pub clock: ClockFace,
    pub layout: Layout,
    /// Unread notifications (bell badge; hidden when zero).
    pub unread: usize,
    /// Do-not-disturb on (bell dimmed and slashed).
    pub dnd: bool,
    pub center_open: bool,
    pub net_flyout_open: bool,
    pub cal_open: bool,
}

/// Re-renders the panel cache: all of it when `p.dirty` (or resized), else only `p.part`
/// (everything is drawn clipped to it, so those pixels come out exactly as in a full render).
/// Draws the mini MaxOS "M" + turquoise node mark inside `r` for the Start button.
fn draw_mini_maxos_mark(c: &mut Canvas<'_>, r: Rect, look: &Look, active: bool) {
    let side = look.pxf(22.0);
    let ox = r.x as f32 + (r.w as f32 - side) * 0.5;
    let oy = r.y as f32 + (r.h as f32 - side) * 0.5;
    let pt = |gx: f32, gy: f32| (ox + gx * (side / 256.0), oy + gy * (side / 256.0));
    let mut p = Path::new();
    let (x0, y0) = pt(52.0, 212.0);
    let (x1, y1) = pt(52.0, 84.0);
    let (x2, y2) = pt(128.0, 160.0);
    let (x3, y3) = pt(204.0, 44.0);
    let (x4, y4) = pt(204.0, 212.0);
    p.move_to(x0, y0);
    p.line_to(x1, y1);
    p.line_to(x2, y2);
    p.line_to(x3, y3);
    p.line_to(x4, y4);
    let m_col = if active { look.ui.colors.accent } else { look.ui.colors.text };
    c.stroke_path(&p, (side * (28.0 / 256.0)).max(1.8), m_col);
    let (nx, ny) = pt(128.0, 160.0);
    c.fill_circle(nx, ny, (side * (26.0 / 256.0)).max(2.0), look.ui.colors.accent);
}

pub(crate) fn render_panel(
    p: &mut Panel,
    st: &PanelState<'_>,
    look: &Look,
    g: &mut GlyphCache,
    icons: &mut IconCache,
    color_icons: &mut ColorIcons,
) {
    let size = p.rect.size();
    let mut area = if p.dirty { Rect::new(0, 0, size.w, size.h) } else { p.part };
    if p.cache.size() != size {
        p.cache = Surface::new(size.w, size.h);
        area = Rect::new(0, 0, size.w, size.h);
    }
    p.dirty = false;
    p.part = Rect::EMPTY;
    if area.is_empty() {
        return;
    }
    let (hover, pressed) = (p.hover, p.pressed);
    let lb = p.launcher_btn();
    let (pw, cr, lr, nr, sr, br, bell) = (p.power_btn(), p.clock_rect(), p.layout_rect(), p.network_rect(), p.status_rect(), p.battery_rect(), p.bell_rect());
    let tasks = p.tasks.clone();
    let colors = look.ui.colors;
    let mut c = p.cache.canvas();
    // Nothing below resets the clip: every operation stays inside `area`.
    c.set_clip(area);
    c.clear(Color::TRANSPARENT);
    let bg_for = |h: PanelHit, active: bool| -> Option<Color> {
        if pressed == Some(h) {
            Some(look.btn_press)
        } else if active {
            Some(colors.accent_soft)
        } else if hover == Some(h) {
            Some(look.btn_hover)
        } else {
            None
        }
    };
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let l = look.line;
    // Launcher button (MaxOS mark).
    if let Some(bg) = bg_for(PanelHit::Launcher, st.launcher_open) {
        c.fill_rounded_rect(lb, pxf(11.0), bg);
    }
    draw_mini_maxos_mark(&mut c, lb, look, st.launcher_open);
    // Separator between launcher and tasks.
    let sep_h = if p.compact { PANEL_H_COMPACT - 22 } else { PANEL_H - 28 };
    c.fill_rect(Rect::new(lb.right() + px(5), (p.rect.h - px(sep_h)) / 2, l, px(sep_h)), look.border);
    // Taskbar.
    for (id, r) in &tasks {
        let Some(w) = st.wins.iter().find(|w| w.id == *id) else { continue };
        let active = st.focus == Some(*id) && !w.minimized;
        if let Some(bg) = bg_for(PanelHit::Task(*id), active) {
            c.fill_rounded_rect(*r, pxf(10.0), bg);
            if active {
                c.stroke_rounded_rect(*r, pxf(10.0), l as f32, colors.accent.fade(90));
            }
        }
        let dim = w.minimized;
        let ic = if active { colors.accent } else if dim { colors.text_disabled } else { colors.text_dim };
        let tc = if dim { colors.text_dim } else { colors.text };
        let icon_r = Rect::new(r.x + px(10), r.y, px(20), r.h);
        if dim || !color_icons.draw_centered(&mut c, w.icon, false, icon_r, px(20)) {
            icons.draw_centered(&mut c, w.icon, icon_r, px(18), ic);
        }
        if r.w > px(64) {
            let s = style(look, 13.5, tc);
            let x = icon_r.right() + px(8);
            draw_text_elided(&mut c, g, &s, Point::new(x, baseline(&s, r.y, r.h)), &w.title, (r.right() - px(10) - x) as f32);
        }
        // Running indicator: a short bar, accent and wider when active.
        let (iw, col) = if active { (px(16), colors.accent) } else { (px(6), colors.border_strong) };
        let ih = px(3);
        c.fill_rounded_rect(Rect::new(r.x + (r.w - iw) / 2, r.bottom() + l, iw, ih), ih as f32 * 0.5, col);
    }
    // Status meters: CPU and memory as two slim vertical gauges.
    if let Some(bg) = bg_for(PanelHit::Status, false) {
        c.fill_rounded_rect(sr, pxf(10.0), bg);
    }
    let mem = (st.status.mem_used.min(st.status.mem_total).saturating_mul(100)).checked_div(st.status.mem_total).unwrap_or(0) as i32;
    for (k, (icon, v)) in [(Icon::Cpu, st.status.cpu.min(100) as i32), (Icon::Memory, mem)].iter().enumerate() {
        let x = sr.x + px(6) + k as i32 * px(30);
        icons.draw_centered(&mut c, *icon, Rect::new(x, sr.y, px(16), sr.h), px(16), colors.text_dim);
        let (tw, m) = (px(5), px(9));
        let track = Rect::new(x + px(19), sr.y + m, tw, sr.h - 2 * m);
        c.fill_rounded_rect(track, tw as f32 * 0.5, look.btn_press);
        let h = (track.h * v / 100).clamp(if *v > 0 { px(2) } else { 0 }, track.h);
        let col = if *v >= 90 { colors.danger } else if *v >= 70 { colors.warning } else { colors.accent };
        c.fill_rounded_rect(Rect::new(track.x, track.bottom() - h, track.w, h), tw as f32 * 0.5, col);
    }
    // Keyboard layout chip.
    if let Some(bg) = bg_for(PanelHit::Layout, false) {
        c.fill_rounded_rect(lr, pxf(10.0), bg);
    }
    let (cx5, cy9) = (px(5), px(9));
    let chip = Rect::new(lr.x + cx5, lr.y + cy9, lr.w - 2 * cx5, lr.h - 2 * cy9);
    c.stroke_rounded_rect(chip, pxf(5.0), l as f32, colors.border_strong);
    text_centered(&mut c, g, &style(look, 11.5, colors.text_dim), chip, st.layout.short_name());
    // Network icon, always visible beside the layout chip / battery.
    if let Some(bg) = bg_for(PanelHit::Network, st.net_flyout_open) {
        c.fill_rounded_rect(nr, pxf(10.0), bg);
    }
    let net = st.status.network;
    let net_connected = !net.disabled && ((net.kind == NetworkKind::Wifi) || (net.eth_present && net.eth_link_up));
    let net_icon = match net.kind {
        NetworkKind::Wifi => Icon::Wifi,
        NetworkKind::Ethernet => Icon::Ethernet,
        NetworkKind::None => {
            if net.eth_present {
                Icon::Ethernet
            } else if net.wifi_present {
                Icon::Wifi
            } else {
                Icon::Ethernet
            }
        }
    };
    let net_col = if st.net_flyout_open {
        colors.accent
    } else if net_connected {
        colors.text
    } else {
        colors.text_disabled
    };
    icons.draw_centered(&mut c, net_icon, nr, px(18), net_col);
    if !net_connected {
        // Small disconnection badge in bottom-right with a popup-bg halo.
        let (bx, by) = (nr.right() - px(10), nr.bottom() - px(10));
        c.fill_circle(bx as f32, by as f32, pxf(5.5), look.popup_bg);
        let r = px(3);
        for d in -r..=r {
            c.fill_rect(Rect::new(bx + d, by + d, px(1).max(1), px(1).max(1)), colors.danger);
            c.fill_rect(Rect::new(bx + d, by - d, px(1).max(1), px(1).max(1)), colors.danger);
        }
    } else if net.is_waiting_ip() {
        // Waiting for DHCP/IP: subtle amber indicator dot.
        let (bx, by) = (nr.right() - px(10), nr.bottom() - px(10));
        c.fill_circle(bx as f32, by as f32, pxf(5.0), look.popup_bg);
        c.fill_circle(bx as f32, by as f32, pxf(3.2), colors.warning);
    }
    // Battery, between the status meters and the clock: proportional fill + percent.
    if let (Some(br), Some(bat)) = (br, st.status.battery) {
        if let Some(bg) = bg_for(PanelHit::Battery, false) {
            c.fill_rounded_rect(br, pxf(10.0), bg);
        }
        let pct = bat.percent.min(100);
        let col = if bat.charging {
            colors.accent
        } else if pct <= 20 {
            colors.danger
        } else {
            colors.text_dim
        };
        // Body + terminal nub, vertically centred; fill width is the charge.
        let (bw, bh) = (px(24), px(12));
        let body = Rect::new(br.x + px(6), br.y + (br.h - bh) / 2, bw, bh);
        c.stroke_rounded_rect(body, pxf(3.5), pxf(1.5), col);
        c.fill_rounded_rect(
            Rect::new(body.right() + px(1), body.y + px(3), px(2), bh - px(6)),
            pxf(1.0),
            col,
        );
        let inner = Rect::new(body.x + px(2), body.y + px(2), bw - px(4), bh - px(4));
        let fw = inner.w * pct as i32 / 100;
        if fw > 0 {
            c.fill_rounded_rect(Rect::new(inner.x, inner.y, fw, inner.h), pxf(1.5), col);
        }
        if bat.charging {
            // A small bolt over the body: two slanted bars.
            let (bx, by) = (body.x + bw / 2, body.y + px(1));
            c.fill_rect(Rect::new(bx, by, px(2), px(5)), colors.text);
            c.fill_rect(Rect::new(bx - px(2), by + px(5), px(2), px(5)), colors.text);
        }
        let mut txt = Buf::<8>::new();
        let _ = write!(txt, "{}%", pct);
        let tr = Rect::new(body.right() + px(6), br.y, br.right() - body.right() - px(8), br.h);
        text_centered(&mut c, g, &style(look, 12.5, colors.text), tr, txt.as_str());
    }
    // Clock.
    if let Some(bg) = bg_for(PanelHit::Clock, st.cal_open) {
        c.fill_rounded_rect(cr, pxf(10.0), bg);
    }
    let (l1, l2) = st.clock.lines();
    let s1 = style(look, 14.5, colors.text);
    let s2 = style(look, 11.0, colors.text_dim);
    let top = Rect::new(cr.x, cr.y + px(2), cr.w, px(19));
    let bot = Rect::new(cr.x, cr.y + px(19), cr.w, px(16));
    text_centered(&mut c, g, &s1, top, l1.as_str());
    text_centered(&mut c, g, &s2, bot, l2.as_str());
    // Notification bell + unread badge (between clock and power).
    if let Some(bg) = bg_for(PanelHit::Bell, st.center_open) {
        c.fill_rounded_rect(bell, pxf(11.0), bg);
    }
    let bell_col = if st.dnd { colors.text_disabled } else if st.unread > 0 { colors.text } else { colors.text_dim };
    if st.dnd {
        // Soft disc behind the muted bell so the state reads at panel size.
        c.fill_circle((bell.x + bell.w / 2) as f32, (bell.y + bell.h / 2) as f32, pxf(13.0), look.btn_hover);
    }
    icons.draw_centered(&mut c, Icon::Bell, bell, px(18), bell_col);
    if st.dnd {
        // Clean diagonal slash, top-right to bottom-left, with a popup-bg
        // halo so it cuts through the bell strokes instead of muddying them.
        let (cx, cy, r) = (bell.x + bell.w / 2, bell.y + bell.h / 2, px(8));
        for d in -r..=r {
            c.fill_rect(Rect::new(cx + d - px(2), cy - d - px(2), px(4).max(2), px(4).max(2)), look.popup_bg);
        }
        for d in -r..=r {
            c.fill_rect(Rect::new(cx + d - px(1), cy - d - px(1), px(2).max(1), px(2).max(1)), colors.danger);
        }
    }
    if st.unread > 0 {
        let mut txt = Buf::<8>::new();
        if st.unread > 99 {
            let _ = write!(txt, "99+");
        } else {
            let _ = write!(txt, "{}", st.unread);
        }
        let bw = (px(16)).max(measure(&style(look, 10.5, colors.text), txt.as_str()) as i32 + px(8));
        let badge = Rect::new(bell.right() - bw + px(2), bell.y + px(1), bw, px(15));
        c.fill_rounded_rect(badge, pxf(7.5), colors.danger);
        text_centered(&mut c, g, &style(look, 10.5, Color::WHITE), badge, txt.as_str());
    }
    // Power / quick settings.
    if let Some(bg) = bg_for(PanelHit::Power, st.menu_open) {
        c.fill_rounded_rect(pw, pxf(11.0), bg);
    }
    icons.draw_centered(&mut c, Icon::Power, pw, px(18), colors.text_dim);
}

// ---------------------------------------------------------------------------------------------
// Launcher

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LauncherHit {
    App(usize),
    Profile,
    Lock,
    Logout,
    Power,
    Inside,
}

pub(crate) struct Launcher {
    pub open: bool,
    /// Open/close fade: (start, opening).
    pub anim: Option<(u64, bool)>,
    pub rect: Rect,
    pub query: String,
    pub matches: Vec<usize>,
    pub sel: usize,
    pub hover: Option<LauncherHit>,
    pub cache: Surface<'static>,
    pub dirty: bool,
    /// The UI scale its geometry is computed for.
    pub s: Scale,
}

const L_W: i32 = 572;
const L_COLS: i32 = 5;
const L_ROWS: i32 = 3;
const L_TILE: Size = Size::new(104, 104);
const L_PAD: i32 = 26;
const L_GRID_Y: i32 = 112;
const L_FOOT: i32 = 60;
pub(crate) const L_ANIM_MS: u32 = 140;

impl Launcher {
    pub fn new() -> Launcher {
        Launcher {
            open: false,
            anim: None,
            rect: Rect::EMPTY,
            query: String::new(),
            matches: Vec::new(),
            sel: 0,
            hover: None,
            cache: Surface::new(0, 0),
            dirty: true,
            s: Scale::ONE,
        }
    }

    fn px(&self, v: i32) -> i32 {
        self.s.px(v)
    }

    pub fn size(&self) -> Size {
        let px = |v: i32| self.px(v);
        Size::new(px(L_W), px(L_GRID_Y) + L_ROWS * px(L_TILE.h) + px(12 + L_FOOT))
    }

    pub fn place(&mut self, panel: Rect, s: Scale) {
        if s != self.s {
            self.s = s;
            self.dirty = true;
        }
        let size = self.size();
        self.rect = Rect::new(panel.x, panel.y - self.px(10) - size.h, size.w, size.h);
    }

    pub fn filter(&mut self, apps: &[AppEntry]) {
        self.matches.clear();
        let q = self.query.as_str();
        for (i, a) in apps.iter().enumerate() {
            if q.is_empty() || contains_ci(&a.name, q) || contains_ci(app_name(&a.name), q) {
                self.matches.push(i);
            }
        }
        self.matches.truncate((L_COLS * L_ROWS) as usize);
        self.sel = self.sel.min(self.matches.len().saturating_sub(1));
        self.dirty = true;
    }

    fn tile(&self, k: usize) -> Rect {
        let col = k as i32 % L_COLS;
        let row = k as i32 / L_COLS;
        let (tw, th) = (self.px(L_TILE.w), self.px(L_TILE.h));
        let x0 = (self.px(L_W) - L_COLS * tw) / 2;
        Rect::new(x0 + col * tw, self.px(L_GRID_Y) + row * th, tw, th)
    }

    fn power_btn(&self) -> Rect {
        let h = self.rect.h;
        let (b, foot) = (self.px(34), self.px(L_FOOT));
        Rect::new(self.px(L_W - L_PAD - 34 + 6), h - foot + (foot - b) / 2, b, b)
    }

    fn logout_btn(&self) -> Rect {
        let p = self.power_btn();
        Rect::new(p.x - self.px(4) - p.w, p.y, p.w, p.h)
    }

    fn lock_btn(&self) -> Rect {
        let l = self.logout_btn();
        Rect::new(l.x - self.px(4) - l.w, l.y, l.w, l.h)
    }

    fn profile_btn(&self) -> Rect {
        let h = self.rect.h;
        let foot = self.px(L_FOOT);
        let x0 = self.px(L_PAD - 10);
        let right = self.lock_btn().x - self.px(8);
        Rect::new(x0, h - foot + self.px(8), (right - x0).max(self.px(80)), foot - self.px(16))
    }

    pub fn hit(&self, p: Point) -> Option<LauncherHit> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        if self.power_btn().contains(l) {
            return Some(LauncherHit::Power);
        }
        if self.logout_btn().contains(l) {
            return Some(LauncherHit::Logout);
        }
        if self.lock_btn().contains(l) {
            return Some(LauncherHit::Lock);
        }
        if self.profile_btn().contains(l) {
            return Some(LauncherHit::Profile);
        }
        let i = self.px(4);
        for k in 0..self.matches.len() {
            if self.tile(k).inset(i, i).contains(l) {
                return Some(LauncherHit::App(k));
            }
        }
        Some(LauncherHit::Inside)
    }

    /// Moves the selection by `dx` columns / `dy` rows (clamped).
    pub fn nav(&mut self, dx: i32, dy: i32) {
        let n = self.matches.len() as i32;
        if n == 0 {
            return;
        }
        let s = (self.sel as i32 + dx + dy * L_COLS).clamp(0, n - 1);
        if s as usize != self.sel {
            self.sel = s as usize;
            self.dirty = true;
        }
    }
}

/// Case-insensitive (ASCII + Latin-1 lower-casing via `char::to_lowercase`) substring test,
/// without allocating.
/// Translated name of a stock app (`apps.conf` holds the English one).
fn app_name(name: &str) -> &str {
    match name {
        "About MaxOS" => tr("About MaxOS"),
        "Agent" => tr("Agent"),
        "Files" => tr("Files"),
        "Calculator" => tr("Calculator"),
        "System Monitor" => tr("System Monitor"),
        "Settings" => tr("Settings"),
        other => other,
    }
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let hs: Vec<char> = hay.chars().map(lower).collect();
    let ns: Vec<char> = needle.chars().map(lower).collect();
    if ns.is_empty() {
        return true;
    }
    hs.windows(ns.len()).any(|w| w == ns.as_slice())
}

pub(crate) fn render_launcher(
    l: &mut Launcher,
    apps: &[AppEntry],
    look: &Look,
    g: &mut GlyphCache,
    icons: &mut IconCache,
    color_icons: &mut ColorIcons,
    active_user: Option<&crate::lock::SessionUser>,
) {
    l.dirty = false;
    let size = l.rect.size();
    if l.cache.size() != size {
        l.cache = Surface::new(size.w, size.h);
    }
    let colors = look.ui.colors;
    let tiles: Vec<Rect> = (0..l.matches.len()).map(|k| l.tile(k)).collect();
    let power = l.power_btn();
    let logout = l.logout_btn();
    let lock_r = l.lock_btn();
    let prof_r = l.profile_btn();
    let (hover, sel, matches) = (l.hover, l.sel, l.matches.clone());
    let mut c = l.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let lw = look.line;
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(18.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(18.0), lw as f32, look.popup_border);
    // Search field.
    let field = Rect::new(px(L_PAD), px(24), size.w - 2 * px(L_PAD), px(44));
    c.fill_rounded_rect(field, pxf(12.0), colors.input);
    c.stroke_rounded_rect(field, pxf(12.0), px(2) as f32, colors.accent);
    icons.draw_centered(&mut c, Icon::Search, Rect::new(field.x + px(12), field.y, px(20), field.h), px(18), colors.text_dim);
    let tx = field.x + px(44);
    let s = style(look, 15.0, colors.text);
    let by = baseline(&s, field.y, field.h);
    let w = if l.query.is_empty() {
        draw_text(&mut c, g, &style(look, 15.0, colors.text_dim), Point::new(tx + px(4), by), tr("Search apps"));
        0.0
    } else {
        draw_text_elided(&mut c, g, &s, Point::new(tx, by), &l.query, (field.right() - px(20) - tx) as f32)
    };
    // Caret (static: no blinking, so an open launcher costs nothing while idle).
    let m12 = px(12);
    c.fill_rect(Rect::new(tx + w as i32 + lw, field.y + m12, px(2), field.h - 2 * m12), colors.accent);
    // Section caption.
    let cap = style(look, 12.0, colors.text_dim);
    let caption = if l.query.is_empty() { tr("Applications") } else { tr("Results") };
    draw_text(&mut c, g, &cap, Point::new(px(L_PAD + 2), px(98)), caption);
    // Grid.
    if matches.is_empty() {
        let r = Rect::new(0, px(L_GRID_Y), size.w, L_ROWS * px(L_TILE.h));
        let mut msg: Buf<96> = Buf::new();
        let _ = write!(msg, "{} \u{201C}{}\u{201D}", tr("No app matches"), l.query);
        text_centered(&mut c, g, &style(look, 14.0, colors.text_dim), r, msg.as_str());
    }
    for (k, (&app, t)) in matches.iter().zip(&tiles).enumerate() {
        let Some(a) = apps.get(app) else { continue };
        let i4 = px(4);
        let cell = t.inset(i4, i4);
        if k == sel {
            c.fill_rounded_rect(cell, pxf(14.0), colors.accent_soft.fade(if look.dark { 200 } else { 255 }));
            c.stroke_rounded_rect(cell, pxf(14.0), pxf(1.5), colors.accent.fade(150));
        } else if hover == Some(LauncherHit::App(k)) {
            c.fill_rounded_rect(cell, pxf(14.0), look.btn_hover);
        }
        let bs = px(52);
        let badge = Rect::new(cell.x + (cell.w - bs) / 2, cell.y + px(10), bs, bs);
        if !color_icons.draw_centered(&mut c, a.icon, false, badge, px(46)) {
            let (bg, fg) = tint(app, look.dark);
            c.fill_rounded_rect(badge, pxf(15.0), bg);
            icons.draw_centered(&mut c, a.icon, badge, px(26), fg);
        }
        let name = Rect::new(cell.x + i4, badge.bottom() + px(6), cell.w - 2 * i4, px(20));
        text_centered(&mut c, g, &style(look, 13.0, colors.text), name, app_name(&a.name));
    }
    // Footer.
    let foot = px(L_FOOT);
    let fy = size.h - foot;
    let foot_bg = if look.dark { Color::rgba(0, 0, 0, 40) } else { Color::rgba(20, 60, 60, 10) };
    c.set_clip(Rect::new(0, fy, size.w, foot));
    c.fill_rounded_rect(full, pxf(18.0), foot_bg);
    c.reset_clip();
    c.fill_rect(Rect::new(lw, fy, size.w - 2 * lw, lw), look.popup_border);
    if hover == Some(LauncherHit::Profile) {
        c.fill_rounded_rect(prof_r, pxf(10.0), look.btn_hover);
    }
    let av = px(32);
    let avatar = Rect::new(px(L_PAD - 4), fy + (foot - av) / 2, av, av);
    if let Some(u) = active_user {
        crate::lock::draw_avatar(&mut c, g, look, avatar, &u.initials(), u.is_admin, pxf(12.5));
        let n1 = style(look, 13.5, colors.text);
        let max_nw = (lock_r.x - px(8) - (avatar.right() + px(10))).max(px(60)) as f32;
        draw_text_elided(&mut c, g, &n1, Point::new(avatar.right() + px(10), fy + px(26)), &u.display_name, max_nw);
        let role_sub = if u.is_admin { tr("Admin") } else { tr("Standard") };
        draw_text_elided(&mut c, g, &style(look, 11.5, colors.text_dim), Point::new(avatar.right() + px(10), fy + px(43)), role_sub, max_nw);
    } else {
        let ar = av as f32 * 0.5;
        c.fill_circle(avatar.x as f32 + ar, avatar.y as f32 + ar, ar, colors.accent);
        icons.draw_centered(&mut c, Icon::User, avatar, px(18), colors.on_accent);
        let n1 = style(look, 14.0, colors.text);
        draw_text(&mut c, g, &n1, Point::new(avatar.right() + px(10), fy + px(26)), "MaxOS");
        draw_text(&mut c, g, &style(look, 11.5, colors.text_dim), Point::new(avatar.right() + px(10), fy + px(43)), tr("Lagoon desktop"));
    }
    if hover == Some(LauncherHit::Lock) {
        c.fill_rounded_rect(lock_r, pxf(10.0), look.btn_hover);
    }
    icons.draw_centered(&mut c, Icon::Lock, lock_r, px(17), colors.text_dim);
    if hover == Some(LauncherHit::Logout) {
        c.fill_rounded_rect(logout, pxf(10.0), look.btn_hover);
    }
    icons.draw_centered(&mut c, Icon::ArrowRight, logout, px(17), colors.text_dim);
    if hover == Some(LauncherHit::Power) {
        c.fill_rounded_rect(power, pxf(10.0), look.btn_hover);
    }
    icons.draw_centered(&mut c, Icon::Power, power, px(18), colors.text_dim);
}

// ---------------------------------------------------------------------------------------------
// Quick settings / power menu

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuItem {
    Dark,
    Layout,
    Motion,
    Restart,
    PowerOff,
    Settings,
}

const MENU: [Option<MenuItem>; 7] = [
    Some(MenuItem::Dark),
    Some(MenuItem::Layout),
    Some(MenuItem::Motion),
    Some(MenuItem::Settings),
    None,
    Some(MenuItem::Restart),
    Some(MenuItem::PowerOff),
];
const M_W: i32 = 248;
const M_ROW: i32 = 38;
const M_SEP: i32 = 11;
const M_PAD: i32 = 6;

pub(crate) struct Menu {
    pub open: bool,
    pub rect: Rect,
    pub hover: Option<usize>,
    pub sel: Option<usize>,
    pub cache: Surface<'static>,
    pub dirty: bool,
    /// The UI scale its geometry is computed for.
    pub s: Scale,
}

/// Values shown in the menu.
pub(crate) struct MenuState {
    pub dark: bool,
    pub layout: Layout,
    pub reduce_motion: bool,
}

impl Menu {
    pub fn new() -> Menu {
        Menu { open: false, rect: Rect::EMPTY, hover: None, sel: None, cache: Surface::new(0, 0), dirty: true, s: Scale::ONE }
    }

    fn rows(s: Scale) -> impl Iterator<Item = (usize, Option<MenuItem>, Rect)> {
        let pad = s.px(M_PAD);
        let mut y = pad;
        MENU.iter().enumerate().map(move |(i, m)| {
            let h = s.px(if m.is_some() { M_ROW } else { M_SEP });
            let r = Rect::new(pad, y, s.px(M_W) - 2 * pad, h);
            y += h;
            (i, *m, r)
        })
    }

    pub fn size(&self) -> Size {
        let h: i32 = Menu::rows(self.s).map(|(_, _, r)| r.h).sum();
        Size::new(self.s.px(M_W), h + 2 * self.s.px(M_PAD))
    }

    /// Opens above `anchor` (screen rect), right-aligned with it.
    pub fn place(&mut self, anchor: Rect, screen: Size, scale: Scale) {
        self.s = scale;
        let s = self.size();
        let m = scale.px(4);
        let x = (anchor.right() - s.w).clamp(m, (screen.w - s.w - m).max(m));
        self.rect = Rect::new(x, anchor.y - scale.px(10) - s.h, s.w, s.h);
    }

    pub fn hit(&self, p: Point) -> Option<Option<usize>> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        Some(Menu::rows(self.s).find(|(_, m, r)| m.is_some() && r.contains(l)).map(|(i, _, _)| i))
    }

    pub fn item(i: usize) -> Option<MenuItem> {
        MENU.get(i).copied().flatten()
    }

    /// Moves the keyboard selection to the next/previous item.
    pub fn nav(&mut self, d: i32) {
        let n = MENU.len() as i32;
        let mut i = self.sel.map_or(if d > 0 { -1 } else { n }, |s| s as i32);
        for _ in 0..n {
            i = (i + d).rem_euclid(n);
            if MENU[i as usize].is_some() {
                break;
            }
        }
        self.sel = Some(i as usize);
        self.dirty = true;
    }
}

pub(crate) fn render_menu(m: &mut Menu, st: &MenuState, look: &Look, g: &mut GlyphCache, icons: &mut IconCache) {
    m.dirty = false;
    let size = m.rect.size();
    if m.cache.size() != size {
        m.cache = Surface::new(size.w, size.h);
    }
    let colors = look.ui.colors;
    let (hover, sel) = (m.hover, m.sel);
    let scale = m.s;
    let mut c = m.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let lw = look.line;
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(14.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(14.0), lw as f32, look.popup_border);
    for (i, item, r) in Menu::rows(scale) {
        let Some(item) = item else {
            c.fill_rect(Rect::new(r.x + px(8), r.y + (r.h - lw + 1) / 2, r.w - px(16), lw), look.border);
            continue;
        };
        if hover == Some(i) || sel == Some(i) {
            c.fill_rounded_rect(r, pxf(9.0), look.btn_hover);
        }
        let danger = item == MenuItem::PowerOff;
        let (icon, label) = match item {
            MenuItem::Dark => (if st.dark { Icon::Moon } else { Icon::Sun }, tr("Dark appearance")),
            MenuItem::Layout => (Icon::More, tr("Keyboard layout")),
            MenuItem::Motion => (Icon::Eye, tr("Reduce motion")),
            MenuItem::Settings => (Icon::Settings, tr("All settings\u{2026}")),
            MenuItem::Restart => (Icon::Refresh, tr("Restart")),
            MenuItem::PowerOff => (Icon::Power, tr("Shut down")),
        };
        let fg = if danger { colors.danger } else { colors.text };
        let ir = Rect::new(r.x + px(10), r.y, px(18), r.h);
        if item == MenuItem::Layout {
            // No keyboard icon in the set: a small keycap grid drawn in the icon style.
            let kh = px(13);
            let k = Rect::new(ir.x, ir.y + (ir.h - kh) / 2, px(18), kh);
            c.stroke_rounded_rect(k, pxf(2.5), pxf(1.5), colors.text_dim);
            for (dx, dy) in [(4, 3), (8, 3), (12, 3), (4, 6), (8, 6), (12, 6)] {
                c.fill_rect(Rect::new(k.x + px(dx), k.y + px(dy), px(2), px(2)), colors.text_dim);
            }
            c.fill_rect(Rect::new(k.x + px(5), k.y + px(9), px(8), lw), colors.text_dim);
        } else {
            icons.draw_centered(&mut c, icon, ir, px(18), if danger { colors.danger } else { colors.text_dim });
        }
        let s = style(look, 14.0, fg);
        draw_text(&mut c, g, &s, Point::new(r.x + px(40), baseline(&s, r.y, r.h)), label);
        let toggle = match item {
            MenuItem::Dark => Some(st.dark),
            MenuItem::Motion => Some(st.reduce_motion),
            _ => None,
        };
        if let Some(on) = toggle {
            // A miniature switch, matching maxos-ui's.
            let (tw, th) = (px(32), px(18));
            let t = Rect::new(r.right() - px(10) - tw, r.y + (r.h - th) / 2, tw, th);
            let half = th / 2;
            c.fill_rounded_rect(t, th as f32 * 0.5, if on { colors.accent } else { colors.border_strong });
            let kx = if on { t.right() - half } else { t.x + half };
            c.fill_circle(kx as f32, t.y as f32 + th as f32 * 0.5, pxf(7.0), Color::WHITE);
        }
        if item == MenuItem::Layout {
            let s = style(look, 13.0, colors.accent);
            let txt = st.layout.short_name();
            let w = measure(&s, txt) as i32;
            draw_text(&mut c, g, &s, Point::new(r.right() - px(12) - w, baseline(&s, r.y, r.h)), txt);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Window switcher

pub(crate) struct Switcher {
    pub open: bool,
    pub order: Vec<u32>,
    pub sel: usize,
    pub rect: Rect,
    pub tiles: Vec<Rect>,
    pub cache: Surface<'static>,
    pub dirty: bool,
    /// Thumbnails must be (re)rendered from the windows' pixels.
    pub thumbs_dirty: bool,
    /// Tiles (local) to re-render when not `dirty`: selection / hover moves and live
    /// thumbnails repaint their own tiles only.
    pub part: Rect,
    pub hover: Option<usize>,
    /// The UI scale its geometry is computed for.
    pub s: Scale,
}

const S_TILE: Size = Size::new(208, 176);
const S_THUMB: Size = Size::new(184, 120);
const S_PAD: i32 = 18;

impl Switcher {
    pub fn new() -> Switcher {
        Switcher {
            open: false,
            order: Vec::new(),
            sel: 0,
            rect: Rect::EMPTY,
            tiles: Vec::new(),
            cache: Surface::new(0, 0),
            dirty: true,
            thumbs_dirty: true,
            part: Rect::EMPTY,
            hover: None,
            s: Scale::ONE,
        }
    }

    /// Tile `k` (local), if it shows a window.
    pub fn tile(&self, k: usize) -> Option<Rect> {
        if k < self.order.len() { self.tiles.get(k).copied() } else { None }
    }

    pub fn place(&mut self, screen: Size, s: Scale) {
        self.s = s;
        let n = self.order.len().max(1) as i32;
        let (tw, th, pad) = (s.px(S_TILE.w), s.px(S_TILE.h), s.px(S_PAD));
        let per_row = ((screen.w - 2 * pad - s.px(80)) / tw).clamp(1, 6);
        let cols = n.min(per_row);
        let rows = (n + per_row - 1) / per_row;
        let size = Size::new(cols * tw + 2 * pad, rows * th + 2 * pad);
        self.rect = crate::look::center_in(size, Rect::new(0, 0, screen.w, screen.h - s.px(crate::look::PANEL_RESERVE)));
        self.tiles = (0..n).map(|i| Rect::new(pad + (i % per_row) * tw, pad + (i / per_row) * th, tw, th)).collect();
        self.dirty = true;
        self.thumbs_dirty = true;
    }

    pub fn hit(&self, p: Point) -> Option<Option<usize>> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        Some(self.tiles.iter().take(self.order.len()).position(|t| t.contains(l)))
    }
}

/// Re-renders the switcher cache: all of it when dirty (or resized), else only the tiles in
/// `s.part` (drawn clipped, so they come out exactly as in a full render).
pub(crate) fn render_switcher(s: &mut Switcher, wins: &[Window], look: &Look, g: &mut GlyphCache, icons: &mut IconCache) {
    let size = s.rect.size();
    let mut area = if s.dirty || s.thumbs_dirty { Rect::new(0, 0, size.w, size.h) } else { s.part };
    if s.cache.size() != size {
        s.cache = Surface::new(size.w, size.h);
        area = Rect::new(0, 0, size.w, size.h);
    }
    s.dirty = false;
    s.thumbs_dirty = false;
    s.part = Rect::EMPTY;
    if area.is_empty() {
        return;
    }
    let colors = look.ui.colors;
    let (sel, hover) = (s.sel, s.hover);
    let tiles = s.tiles.clone();
    let order = s.order.clone();
    let mut c = s.cache.canvas();
    // Nothing below resets the clip: every operation stays inside `area`.
    c.set_clip(area);
    c.clear(Color::TRANSPARENT);
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let lw = look.line;
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(20.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(20.0), lw as f32, look.popup_border);
    for (k, (id, t)) in order.iter().zip(&tiles).enumerate() {
        if !t.intersects(&area) {
            continue;
        }
        let Some(w) = wins.iter().find(|w| w.id == *id) else { continue };
        let i6 = px(6);
        let cell = t.inset(i6, i6);
        if k == sel {
            c.fill_rounded_rect(cell, pxf(14.0), colors.accent_soft);
            c.stroke_rounded_rect(cell, pxf(14.0), px(2) as f32, colors.accent);
        } else if hover == Some(k) {
            c.fill_rounded_rect(cell, pxf(14.0), look.btn_hover);
        }
        // Thumbnail: the window content scaled to fit, on a neutral card.
        let (thw, thh) = (px(S_THUMB.w), px(S_THUMB.h));
        let area = Rect::new(t.x + (t.w - thw) / 2, t.y + px(14), thw, thh);
        let src = w.pixels.size();
        if src.w > 0 && src.h > 0 {
            let k = (area.w as f32 / src.w as f32).min(area.h as f32 / src.h as f32).min(1.0);
            let (tw, th) = (((src.w as f32 * k) as i32).max(1), ((src.h as f32 * k) as i32).max(1));
            let dst = Rect::new(area.x + (area.w - tw) / 2, area.y + (area.h - th) / 2, tw, th);
            c.fill_rect(dst.outset(lw), look.border);
            c.blit_scaled(&w.pixels.view(), w.pixels.bounds(), dst, Filter::Bilinear);
            if w.minimized {
                c.fill_rect(dst, look.popup_bg.fade(110));
            }
        } else {
            c.fill_rounded_rect(area, pxf(8.0), look.content_bg);
        }
        let label = Rect::new(t.x + px(14), area.bottom() + px(8), t.w - px(28), px(22));
        icons.draw_centered(&mut c, w.icon, Rect::new(label.x, label.y, px(16), label.h), px(16), if k == sel { colors.accent } else { colors.text_dim });
        let st = style(look, 13.0, colors.text);
        let tx = px(22);
        draw_text_elided(&mut c, g, &st, Point::new(label.x + tx, baseline(&st, label.y, label.h)), &w.title, (label.w - tx) as f32);
    }
}

/// Blits a cached overlay surface with an opacity and vertical offset.

// ---------------------------------------------------------------------------------------------
// Notification toasts

pub(crate) const TOAST_W: i32 = 350;
pub(crate) const TOAST_GAP: i32 = 10;
pub(crate) const TOAST_MAX: usize = 3;
pub(crate) const TOAST_MS: u64 = 10_000;
pub(crate) const T_ANIM_MS: u32 = 140;

pub(crate) struct Toast {
    pub id: u64,
    pub icon: Icon,
    pub app: String,
    pub title: String,
    /// Body wrapped to at most 3 lines (ellipsis on the last when cut).
    pub lines: Vec<String>,
    pub critical: bool,
    pub rect: Rect,
    pub cache: Surface<'static>,
    pub dirty: bool,
    pub hover: bool,
    /// Entry animation start; `None` once settled.
    pub anim_in: Option<u64>,
    /// Exit animation start (expiring or closed); removed when it finishes.
    pub closing: Option<u64>,
    /// Absolute expiry (normal urgency only).
    pub expires: Option<u64>,
    /// Expiry delay once visible (0 = [`TOAST_MS`] default).
    pub timeout_ms: u64,
    /// Owning client and its notification id, for protocol toasts.
    pub owner: Option<(ClientId, u32)>,
}

impl Toast {
    pub fn height(&self, s: Scale) -> i32 {
        s.px(14 + 20 + 22) + self.lines.len() as i32 * s.px(18) + s.px(12)
    }
    fn close_rect(&self, s: Scale) -> Rect {
        let b = s.px(24);
        Rect::new(self.rect.w - s.px(8) - b, s.px(8), b, b)
    }
}

/// The toast stack: up to [`TOAST_MAX`] visible above the panel's right edge, newest at
/// the bottom, the rest queued. Pure geometry/state; the engine owns time and damage.
#[derive(Default)]
pub(crate) struct Toasts {
    pub visible: Vec<Toast>,
    pub queue: Vec<Toast>,
    pub next_id: u64,
}

impl Toasts {
    pub fn new() -> Toasts {
        Toasts { visible: Vec::new(), queue: Vec::new(), next_id: 1 }
    }

    /// Adds a toast, visible at once if a slot is free. Returns its id.
    pub fn push(&mut self, mut t: Toast, now: u64) -> u64 {
        t.id = self.next_id;
        self.next_id += 1;
        let id = t.id;
        if self.visible.len() < TOAST_MAX {
            Self::arm(&mut t, now);
            self.visible.push(t);
        } else {
            self.queue.push(t);
        }
        id
    }

    fn arm(t: &mut Toast, now: u64) {
        t.anim_in = Some(now);
        t.expires = if t.critical { None } else { Some(now + if t.timeout_ms == 0 { TOAST_MS } else { t.timeout_ms }) };
    }

    /// Promotes queued toasts into free slots. True if any moved.
    pub fn promote(&mut self, now: u64) -> bool {
        let mut moved = false;
        while self.visible.len() < TOAST_MAX && !self.queue.is_empty() {
            let mut t = self.queue.remove(0);
            Self::arm(&mut t, now);
            self.visible.push(t);
            moved = true;
        }
        moved
    }

    /// Stack geometry: right-aligned with the panel, newest at the bottom, growing up
    /// from just above the panel. Returns the union of the old and new rects.
    pub fn layout(&mut self, panel: Rect, s: Scale) -> Rect {
        let mut area = Rect::EMPTY;
        let w = s.px(TOAST_W).min(panel.w);
        let x = panel.right() - w;
        let mut bottom = panel.y - s.px(TOAST_GAP);
        for t in self.visible.iter_mut().rev() {
            let h = t.height(s);
            let r = Rect::new(x, bottom - h, w, h);
            if r != t.rect {
                for old in [t.rect, r] {
                    if !old.is_empty() {
                        area = if area.is_empty() { old } else { area.union(&old) };
                    }
                }
                t.rect = r;
                t.dirty = true;
            }
            bottom -= h + s.px(TOAST_GAP);
        }
        area
    }

    pub fn bounds(&self) -> Rect {
        self.visible.iter().fold(Rect::EMPTY, |a, t| if a.is_empty() { t.rect } else { a.union(&t.rect) })
    }

    /// (id, on the close X) under `p`, topmost (newest) first.
    pub fn hit(&self, p: Point, s: Scale, panel_hidden: bool) -> Option<(u64, bool)> {
        for t in self.visible.iter().rev() {
            if t.closing.is_some() || (panel_hidden && !t.critical) {
                continue;
            }
            if t.rect.contains(p) {
                let l = Point::new(p.x - t.rect.x, p.y - t.rect.y);
                return Some((t.id, t.close_rect(s).contains(l)));
            }
        }
        None
    }

    pub fn next_expiry(&self) -> Option<u64> {
        self.visible.iter().filter(|t| t.closing.is_none()).filter_map(|t| t.expires).min()
    }

    pub fn animating(&self) -> bool {
        self.visible.iter().any(|t| t.anim_in.is_some() || t.closing.is_some())
    }
}

/// Wraps `body` to the toast text width: at most 3 lines, the last elided when cut.
pub(crate) fn wrap_body(look: &Look, body: &str) -> Vec<String> {
    let st = style(look, 13.0, look.ui.colors.text_dim);
    let max_w = look.px(TOAST_W - 28 - 30) as f32;
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in body.split_whitespace() {
        let cand = if cur.is_empty() { String::from(word) } else { alloc::format!("{cur} {word}") };
        if measure(&st, &cand) <= max_w || cur.is_empty() {
            cur = cand;
        } else {
            lines.push(core::mem::take(&mut cur));
            cur = String::from(word);
            if lines.len() == 3 {
                break;
            }
        }
    }
    if lines.len() < 3 && !cur.is_empty() {
        lines.push(cur);
    }
    if lines.len() == 3 {
        // Mark truncation when words were left over.
        let shown: usize = lines.iter().map(|l| l.split_whitespace().count()).sum();
        if shown < body.split_whitespace().count() {
            let last = lines[2].clone();
            lines[2] = alloc::format!("{last}\u{2026}");
        }
    }
    lines
}

pub(crate) fn render_toast(t: &mut Toast, look: &Look, g: &mut GlyphCache, icons: &mut IconCache) {
    t.dirty = false;
    let size = t.rect.size();
    if t.cache.size() != size {
        t.cache = Surface::new(size.w, size.h);
    }
    let colors = look.ui.colors;
    let (hover, critical) = (t.hover, t.critical);
    let xr = t.close_rect(look.s);
    let mut c = t.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(14.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(14.0), look.line as f32, if critical { colors.danger } else { look.popup_border });
    if critical {
        c.fill_rounded_rect(Rect::new(px(6), px(10), px(3), size.h - px(20)), pxf(1.5), colors.danger);
    }
    // Header: app icon + name, close X on hover.
    let ir = Rect::new(px(14), px(10), px(18), px(18));
    icons.draw_centered(&mut c, t.icon, ir, px(18), colors.accent);
    let s = style(look, 12.0, colors.text_dim);
    draw_text_elided(&mut c, g, &s, Point::new(px(40), baseline(&s, px(10), px(18))), &t.app, px(TOAST_W - 90) as f32);
    if hover {
        let (cx, cy, r) = (xr.x + xr.w / 2, xr.y + xr.h / 2, px(5));
        for d in -r..=r {
            c.fill_rect(Rect::new(cx + d, cy + d, px(2).max(1), px(2).max(1)), colors.text_dim);
            c.fill_rect(Rect::new(cx + d, cy - d, px(2).max(1), px(2).max(1)), colors.text_dim);
        }
    }
    // Title, then body lines.
    let s = style(look, 14.5, colors.text);
    draw_text_elided(&mut c, g, &s, Point::new(px(14), baseline(&s, px(32), px(22))), &t.title, px(TOAST_W - 28) as f32);
    let s = style(look, 13.0, colors.text_dim);
    let mut y = px(56);
    for line in &t.lines {
        draw_text_elided(&mut c, g, &s, Point::new(px(14), baseline(&s, y, px(18))), line, px(TOAST_W - 28) as f32);
        y += px(18);
    }
}

pub(crate) fn blit_overlay(c: &mut Canvas<'_>, s: &Surface<'_>, at: Point, opacity: u8) {
    let mode = if opacity == 255 { BlitMode::Over } else { BlitMode::Opacity(opacity) };
    c.blit(&s.view(), s.bounds(), at, mode);
}

// ---------------------------------------------------------------------------------------------
// Notification center (N3): history list above the panel's right edge.

pub(crate) const HISTORY_MAX: usize = 50;
const C_W: i32 = 380;
const C_HEAD: i32 = 46;
const C_ENTRY: i32 = 86; // slot: 78 card + 8 gap between cards
const C_EMPTY: i32 = 64;
const C_MAX_LIST: i32 = 5 * C_ENTRY;

/// One notification kept in the history (newest first in the engine's list).
/// Memory only: nothing persists across sessions.
#[derive(Clone)]
pub(crate) struct NotifEntry {
    pub id: u64,
    /// Monotonic arrival (ms).
    pub at_ms: u64,
    /// Wall-clock arrival (minutes since the epoch, local), when known.
    pub wall_min: Option<i64>,
    pub icon: Icon,
    pub app: String,
    pub title: String,
    pub lines: Vec<String>,
    pub critical: bool,
    pub read: bool,
    pub owner: Option<(ClientId, u32)>,
}

impl NotifEntry {
    /// Arrival time as shown in the center ("14:32" / "2:32 PM" / uptime "2:05").
    pub fn time_text(&self, clock_24h: bool) -> Buf<16> {
        let mut b = Buf::new();
        match self.wall_min {
            Some(min) => {
                let m = min.rem_euclid(1440);
                if clock_24h {
                    let _ = write!(b, "{:02}:{:02}", m / 60, m % 60);
                } else {
                    let _ = write!(b, "{}:{:02} {}", (m / 60 + 11) % 12 + 1, m % 60, if m < 720 { "AM" } else { "PM" });
                }
            }
            None => {
                let min = (self.at_ms / 60_000) as i64;
                let _ = write!(b, "{}:{:02}", min / 60, min % 60);
            }
        }
        b
    }
}

/// Something clickable in the notification center.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CenterHit {
    Entry(u64),
    ClearAll,
    Dnd,
    Inside,
}

pub(crate) struct Center {
    pub open: bool,
    pub rect: Rect,
    pub cache: Surface<'static>,
    pub dirty: bool,
    pub hover: Option<CenterHit>,
    /// List scroll offset (physical px, >= 0).
    pub scroll: i32,
    pub s: Scale,
}

/// Values shown in the center.
pub(crate) struct CenterState<'a> {
    pub entries: &'a [NotifEntry],
    pub dnd: bool,
    pub clock_24h: bool,
}

impl Center {
    pub fn new() -> Center {
        Center { open: false, rect: Rect::EMPTY, cache: Surface::new(0, 0), dirty: true, hover: None, scroll: 0, s: Scale::ONE }
    }

    fn list_h(&self, count: usize) -> i32 {
        if count == 0 {
            self.s.px(C_EMPTY)
        } else {
            (count as i32 * self.s.px(C_ENTRY)).min(self.s.px(C_MAX_LIST))
        }
    }

    /// Opens above the panel, right-aligned with it (like the toasts).
    pub fn place(&mut self, panel: Rect, screen: Size, scale: Scale, count: usize) {
        self.s = scale;
        let w = scale.px(C_W).min(screen.w - scale.px(8)).max(scale.px(200));
        let mut h = scale.px(C_HEAD) + self.list_h(count);
        let max_h = (panel.y - scale.px(14)).max(scale.px(160));
        h = h.min(max_h);
        let x = (panel.right() - w).clamp(scale.px(4), (screen.w - w - scale.px(4)).max(scale.px(4)));
        self.rect = Rect::new(x, panel.y - scale.px(10) - h, w, h);
        self.clamp_scroll(count);
        self.dirty = true;
    }

    fn list_rect(&self) -> Rect {
        let top = self.s.px(C_HEAD);
        Rect::new(0, top, self.rect.w, (self.rect.h - top).max(0))
    }

    /// Clear-history trash chip: twin of the moon chip, rightmost in the header.
    fn clear_rect(&self) -> Rect {
        Rect::new(self.rect.w - self.s.px(12 + 34), self.s.px(6), self.s.px(34), self.s.px(34))
    }

    /// Do-not-disturb moon chip in the header, left of the trash chip: a round
    /// toggle, deliberately unlike the notification cards below it.
    fn moon_rect(&self) -> Rect {
        Rect::new(self.rect.w - self.s.px(12 + 34 + 8 + 34), self.s.px(6), self.s.px(34), self.s.px(34))
    }

    /// Card rect of entry `i` (the 8px gap between cards is not clickable).
    fn entry_rect(&self, i: usize) -> Rect {
        let l = self.list_rect();
        Rect::new(
            self.s.px(10),
            l.y + i as i32 * self.s.px(C_ENTRY) + self.s.px(4) - self.scroll,
            self.rect.w - self.s.px(20),
            self.s.px(C_ENTRY - 8),
        )
    }

    pub fn max_scroll(&self, count: usize) -> i32 {
        (count as i32 * self.s.px(C_ENTRY) - self.list_rect().h).max(0)
    }

    pub fn clamp_scroll(&mut self, count: usize) {
        self.scroll = self.scroll.clamp(0, self.max_scroll(count));
    }

    pub fn hit(&self, p: Point, entries: &[NotifEntry]) -> Option<CenterHit> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        if !entries.is_empty() && self.clear_rect().contains(l) {
            return Some(CenterHit::ClearAll);
        }
        if self.moon_rect().contains(l) {
            return Some(CenterHit::Dnd);
        }
        if self.list_rect().contains(l) {
            for (i, e) in entries.iter().enumerate() {
                if self.entry_rect(i).contains(l) {
                    return Some(CenterHit::Entry(e.id));
                }
            }
        }
        Some(CenterHit::Inside)
    }
}

pub(crate) fn render_center(ct: &mut Center, st: &CenterState<'_>, look: &Look, g: &mut GlyphCache, icons: &mut IconCache) {
    ct.dirty = false;
    let size = ct.rect.size();
    if ct.cache.size() != size {
        ct.cache = Surface::new(size.w, size.h);
    }
    let colors = look.ui.colors;
    let (hover, scroll, scale) = (ct.hover, ct.scroll, ct.s);
    let clear_r = ct.clear_rect();
    let moon_r = ct.moon_rect();
    let list_r = ct.list_rect();
    let mut c = ct.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(14.0), look.popup_bg);
    // Header: title with a soft count pill, then the chip pair at the right
    // (moon = do-not-disturb, trash = clear history). DND changes nothing
    // else in the center: only the moon chip itself fills in.
    c.stroke_rounded_rect(full, pxf(14.0), look.line as f32, look.popup_border);
    let s = style(look, 15.0, colors.text);
    let title = tr("Notifications");
    let title_w = measure(&s, title) as i32;
    draw_text(&mut c, g, &s, Point::new(px(16), baseline(&s, 0, px(C_HEAD))), title);
    if !st.entries.is_empty() {
        let mut b: Buf<8> = Buf::new();
        let _ = write!(b, "{}", st.entries.len());
        let cs = style(look, 12.0, colors.text_dim);
        let pill = Rect::new(px(16) + title_w + px(8), (px(C_HEAD) - px(20)) / 2, measure(&cs, b.as_str()) as i32 + px(16), px(20));
        c.fill_rounded_rect(pill, pxf(10.0), look.btn_hover);
        text_centered(&mut c, g, &cs, pill, b.as_str());
    }
    // Moon chip: quiet outline when off, filled night disc when on.
    let moon_hover = hover == Some(CenterHit::Dnd);
    let (mcx, mcy) = ((moon_r.x + moon_r.w / 2) as f32, (moon_r.y + moon_r.h / 2) as f32);
    if st.dnd {
        c.fill_circle(mcx, mcy, pxf(17.0), Color::hex(if moon_hover { 0x4A5396 } else { 0x3B4378 }));
        c.stroke_rounded_rect(moon_r, pxf(17.0), look.line as f32, colors.accent.fade(160));
        icons.draw_centered(&mut c, Icon::Moon, moon_r, px(18), Color::WHITE);
        c.fill_circle(mcx + pxf(9.0), mcy - pxf(9.0), pxf(1.8), Color::WHITE);
        c.fill_circle(mcx + pxf(12.0), mcy - pxf(3.0), pxf(1.1), Color::WHITE.fade(190));
    } else {
        if moon_hover {
            c.fill_circle(mcx, mcy, pxf(17.0), look.btn_hover);
        }
        c.stroke_rounded_rect(moon_r, pxf(17.0), look.line as f32, if moon_hover { colors.border_strong } else { look.border });
        icons.draw_centered(&mut c, Icon::Moon, moon_r, px(18), if moon_hover { colors.text } else { colors.text_dim });
    }
    // Trash chip: same round shape; muted and inert when the history is empty.
    let clear_hover = hover == Some(CenterHit::ClearAll) && !st.entries.is_empty();
    let (tcx, tcy) = ((clear_r.x + clear_r.w / 2) as f32, (clear_r.y + clear_r.h / 2) as f32);
    if clear_hover {
        c.fill_circle(tcx, tcy, pxf(17.0), look.btn_hover);
    }
    let trash_border = if st.entries.is_empty() {
        look.border.fade(120)
    } else if clear_hover {
        colors.border_strong
    } else {
        look.border
    };
    c.stroke_rounded_rect(clear_r, pxf(17.0), look.line as f32, trash_border);
    let trash_col = if st.entries.is_empty() {
        colors.text_disabled
    } else if clear_hover {
        colors.danger
    } else {
        colors.text_dim
    };
    icons.draw_centered(&mut c, Icon::Trash, clear_r, px(18), trash_col);
    c.fill_rect(Rect::new(px(16), px(C_HEAD) - look.line, size.w - px(32), look.line), look.border);
    // History, newest first, clipped to the list viewport.
    if st.entries.is_empty() {
        text_centered(&mut c, g, &style(look, 13.5, colors.text_dim), list_r, tr("No notifications"));
        return;
    }
    c.set_clip(list_r);
    for (i, e) in st.entries.iter().enumerate() {
        // Card inside its slot: soft fill + hairline, 8px of air between cards.
        let r = Rect::new(px(10), list_r.y + i as i32 * px(C_ENTRY) + px(4) - scroll, size.w - px(20), px(C_ENTRY - 8));
        if !r.intersects(&list_r) {
            continue;
        }
        let hovered = hover == Some(CenterHit::Entry(e.id));
        c.fill_rounded_rect(r, pxf(12.0), if hovered { look.btn_press } else { look.btn_hover });
        c.stroke_rounded_rect(r, pxf(12.0), look.line as f32, if hovered { look.popup_border } else { look.border });
        if e.critical {
            c.fill_rounded_rect(Rect::new(r.x + px(5), r.y + px(12), px(3), r.h - px(24)), pxf(1.5), colors.danger);
        }
        // Header row: app icon + name left, time right, unread dot by the time.
        icons.draw_centered(&mut c, e.icon, Rect::new(r.x + px(14), r.y + px(5), px(18), px(18)), px(18), colors.accent);
        let time = e.time_text(st.clock_24h);
        let ts = style(look, 11.5, colors.text_dim);
        let tw2 = measure(&ts, time.as_str()) as i32;
        draw_text(&mut c, g, &ts, Point::new(r.right() - px(14) - tw2, baseline(&ts, r.y + px(5), px(18))), time.as_str());
        if !e.read {
            c.fill_circle((r.right() - px(20) - tw2) as f32, (r.y + px(14)) as f32, pxf(3.5), colors.accent);
        }
        let s = style(look, 12.0, colors.text_dim);
        draw_text_elided(&mut c, g, &s, Point::new(r.x + px(40), baseline(&s, r.y + px(5), px(18))), &e.app, (r.w - px(40) - tw2 - px(34)) as f32);
        let s = style(look, 14.0, colors.text);
        draw_text_elided(&mut c, g, &s, Point::new(r.x + px(14), baseline(&s, r.y + px(24), px(18))), &e.title, (r.w - px(28)) as f32);
        let s = style(look, 12.5, colors.text_dim);
        let mut y = r.y + px(43);
        for line in e.lines.iter().take(2) {
            draw_text_elided(&mut c, g, &s, Point::new(r.x + px(14), baseline(&s, y, px(15))), line, (r.w - px(28)) as f32);
            y += px(15);
        }
    }
    c.reset_clip();
    // Scrollbar thumb when the list overflows.
    let total = st.entries.len() as i32 * px(C_ENTRY);
    if total > list_r.h && list_r.h > 0 {
        let thumb_h = (list_r.h * list_r.h / total).max(px(24));
        let max_scroll = (total - list_r.h).max(1);
        let thumb_y = list_r.y + (list_r.h - thumb_h) * scroll / max_scroll;
        c.fill_rounded_rect(Rect::new(size.w - px(7), thumb_y, px(4), thumb_h), pxf(2.0), colors.border_strong);
    }
    let _ = scale;
}

// ---------------------------------------------------------------------------------------------
// Network tooltip & flyout

const NF_W: i32 = 380;
const NF_HEAD: i32 = 46;
const NF_TABS: i32 = 42;
const NF_CARD_BASE: i32 = 64;
const NF_ROW_H: i32 = 22;
const NF_AP_ROW_H: i32 = 34;
const NF_FOOT: i32 = 46;
const NF_GAP: i32 = 10;

fn fmt_ipv4(ip: [u8; 4]) -> Buf<16> {
    let mut b = Buf::new();
    let _ = write!(b, "{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]);
    b
}

/// Returns `(title, subtitle)` for the taskbar network tooltip.
pub(crate) fn network_tooltip_lines(net: &NetworkStatus) -> (String, String) {
    if net.disabled {
        return (String::from(tr("Networking is off")), String::from(tr("No Internet access")));
    }
    let ip_s = if net.has_ip { Some(fmt_ipv4(net.ipv4)) } else { None };
    match net.kind {
        NetworkKind::Wifi => {
            let ssid = net.wifi_ssid_str();
            let title = if ssid.is_empty() { String::from(tr("Wi-Fi")) } else { String::from(ssid) };
            let sub = if net.has_internet() {
                match ip_s {
                    Some(ip) => alloc::format!("{} \u{b7} {}", tr("Internet access"), ip.as_str()),
                    None => String::from(tr("Internet access")),
                }
            } else if net.is_waiting_ip() {
                String::from(tr("Getting IP address\u{2026}"))
            } else {
                String::from(tr("No Internet access"))
            };
            (title, sub)
        }
        NetworkKind::Ethernet => {
            let title = String::from(tr("Ethernet (eth0)"));
            let sub = if net.has_internet() {
                match ip_s {
                    Some(ip) => alloc::format!("{} \u{b7} {}", tr("Internet access"), ip.as_str()),
                    None => String::from(tr("Internet access")),
                }
            } else if net.is_waiting_ip() {
                String::from(tr("Getting IP address\u{2026}"))
            } else {
                match ip_s {
                    Some(ip) => alloc::format!("{} \u{b7} {}", tr("No Internet access"), ip.as_str()),
                    None => String::from(tr("No Internet access")),
                }
            };
            (title, sub)
        }
        NetworkKind::None => (
            String::from(tr("Not connected")),
            String::from(tr("No Internet access")),
        ),
    }
}

/// Returns `(title, subtitle)` for the taskbar Battery tooltip.
pub(crate) fn battery_tooltip_lines(bat: &crate::Battery) -> (String, String) {
    let pct = bat.percent.min(100);
    let title = alloc::format!("{} \u{b7} {}%", tr("Battery"), pct);
    let sub = if bat.charging {
        String::from(tr("Charging"))
    } else if pct == 100 {
        String::from(tr("Full"))
    } else {
        String::from(tr("On battery"))
    };
    (title, sub)
}

/// Returns `(title, subtitle)` for the taskbar CPU/RAM status tooltip (side by side).
pub(crate) fn status_tooltip_lines(st: &crate::Status) -> (String, String) {
    let cpu = st.cpu.min(100);
    let used_mib = st.mem_used / (1024 * 1024);
    let total_mib = st.mem_total / (1024 * 1024);
    let mem_pct = (st.mem_used.min(st.mem_total).saturating_mul(100))
        .checked_div(st.mem_total)
        .unwrap_or(0);
    let line = if total_mib > 0 {
        alloc::format!(
            "CPU: {}%  \u{b7}  RAM: {} / {} MiB ({}%)",
            cpu, used_mib, total_mib, mem_pct
        )
    } else {
        alloc::format!("CPU: {}%  \u{b7}  RAM: {}%", cpu, mem_pct)
    };
    (line, String::new())
}

/// Compact hover tooltip anchored above a right-tray panel item.
pub(crate) struct NetworkTooltip {
    pub open: bool,
    pub hit: PanelHit,
    pub rect: Rect,
    pub cache: Surface<'static>,
    pub dirty: bool,
    pub l1: String,
    pub l2: String,
}

impl NetworkTooltip {
    pub fn new() -> NetworkTooltip {
        NetworkTooltip {
            open: false,
            hit: PanelHit::Network,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
            dirty: true,
            l1: String::new(),
            l2: String::new(),
        }
    }

    pub fn place_lines(
        &mut self,
        panel: Rect,
        anchor_local: Rect,
        screen: Size,
        s: Scale,
        l1: &str,
        l2: &str,
        look: &Look,
    ) {
        let s1 = style(look, 12.5, look.ui.colors.text);
        let s2 = style(look, 11.5, look.ui.colors.text_dim);
        let tw = (measure(&s1, l1).max(measure(&s2, l2)) as i32 + s.px(24)).clamp(s.px(110), s.px(360));
        let th = if l2.is_empty() { s.px(32) } else { s.px(48) };
        let anchor_cx = panel.x + anchor_local.x + anchor_local.w / 2;
        let x = (anchor_cx - tw / 2).clamp(panel.x, (panel.right() - tw).max(panel.x));
        let y = (panel.y - s.px(8) - th).max(s.px(8));
        let _ = screen;
        let r = Rect::new(x, y, tw, th);
        if r != self.rect || self.l1 != l1 || self.l2 != l2 {
            self.rect = r;
            self.l1 = String::from(l1);
            self.l2 = String::from(l2);
            self.dirty = true;
        }
    }
}

pub(crate) fn render_network_tooltip(
    tt: &mut NetworkTooltip,
    look: &Look,
    g: &mut GlyphCache,
) {
    tt.dirty = false;
    let size = tt.rect.size();
    if size.w <= 0 || size.h <= 0 {
        return;
    }
    if tt.cache.size() != size {
        tt.cache = Surface::new(size.w, size.h);
    }
    let colors = look.ui.colors;
    let mut c = tt.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(10.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(10.0), look.line as f32, look.popup_border);
    let s1 = style(look, 12.5, colors.text);
    let s2 = style(look, 11.5, colors.text_dim);
    let max_w = (size.w - px(20)) as f32;
    if tt.l2.is_empty() {
        draw_text_elided(&mut c, g, &s1, Point::new(px(10), baseline(&s1, 0, size.h)), &tt.l1, max_w);
    } else {
        draw_text_elided(&mut c, g, &s1, Point::new(px(10), baseline(&s1, px(6), px(18))), &tt.l1, max_w);
        draw_text_elided(&mut c, g, &s2, Point::new(px(10), baseline(&s2, px(24), px(18))), &tt.l2, max_w);
    }
}

/// Active tab inside [`NetworkFlyout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NetworkTab {
    Wifi,
    Ethernet,
}

/// Clickable regions inside [`NetworkFlyout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NetworkHit {
    Tab(NetworkTab),
    WifiAp(usize),
    Settings,
    Inside,
}

/// Windows-style network flyout anchored above the right tray, with Wi-Fi and Ethernet tabs.
pub(crate) struct NetworkFlyout {
    pub open: bool,
    pub tab: NetworkTab,
    pub rect: Rect,
    pub cache: Surface<'static>,
    pub dirty: bool,
    pub hover: Option<NetworkHit>,
    pub pressed: Option<NetworkHit>,
    pub s: Scale,
    pub ap_rects: [Rect; 6],
    pub ap_count: usize,
}

impl NetworkFlyout {
    pub fn new() -> NetworkFlyout {
        NetworkFlyout {
            open: false,
            tab: NetworkTab::Ethernet,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
            dirty: true,
            hover: None,
            pressed: None,
            s: Scale::ONE,
            ap_rects: [Rect::EMPTY; 6],
            ap_count: 0,
        }
    }

    pub fn sync_default_tab(&mut self, net: &NetworkStatus) {
        self.tab = if net.kind == NetworkKind::Wifi || (net.wifi_present && !net.eth_present) {
            NetworkTab::Wifi
        } else {
            NetworkTab::Ethernet
        };
    }

    fn detail_row_count(net: &NetworkStatus, tab: NetworkTab) -> i32 {
        if net.disabled {
            return 0;
        }
        let active_on_tab = match tab {
            NetworkTab::Ethernet => net.eth_present && net.eth_link_up,
            NetworkTab::Wifi => net.wifi_present && net.kind == NetworkKind::Wifi,
        };
        if !active_on_tab {
            return 0;
        }
        let mut n = 0;
        if net.has_ip {
            n += 1;
        }
        if net.has_gateway {
            n += 1;
        }
        if net.dns_count > 0 {
            n += 1;
        }
        n
    }

    fn card_height(&self, net: &NetworkStatus) -> i32 {
        let rows = Self::detail_row_count(net, self.tab);
        let logical = if rows > 0 { NF_CARD_BASE + 14 + rows * NF_ROW_H } else { NF_CARD_BASE };
        self.s.px(logical)
    }

    fn wifi_ap_count(&self, net: &NetworkStatus) -> usize {
        if self.tab == NetworkTab::Wifi && net.wifi_present && !net.disabled {
            (net.wifi_ap_count as usize).min(6)
        } else {
            0
        }
    }

    pub fn place(&mut self, panel: Rect, screen: Size, s: Scale, net: &NetworkStatus) {
        self.s = s;
        let w = s.px(NF_W).min(panel.w);
        let card_h = self.card_height(net);
        let ap_n = self.wifi_ap_count(net);
        let ap_h = if ap_n > 0 { s.px(10 + ap_n as i32 * NF_AP_ROW_H) } else { 0 };
        let h = s.px(NF_HEAD + NF_TABS + 10) + card_h + ap_h + s.px(12 + NF_FOOT);
        let x = panel.right() - w;
        let y = (panel.y - s.px(NF_GAP) - h).max(s.px(NF_GAP));
        let _ = screen;
        let r = Rect::new(x, y, w, h);
        self.ap_count = ap_n;
        let ap_y0 = s.px(NF_HEAD + NF_TABS + 4) + card_h + s.px(10);
        for k in 0..6 {
            self.ap_rects[k] = if k < ap_n {
                Rect::new(s.px(16), ap_y0 + k as i32 * s.px(NF_AP_ROW_H), w - s.px(32), s.px(NF_AP_ROW_H - 4))
            } else {
                Rect::EMPTY
            };
        }
        if r != self.rect {
            self.rect = r;
            self.dirty = true;
        }
    }

    fn tab_rect(&self, tab: NetworkTab) -> Rect {
        let m = self.s.px(16);
        let y = self.s.px(NF_HEAD + 8);
        let h = self.s.px(30);
        let total_w = self.rect.w - 2 * m;
        let gap = self.s.px(6);
        let w = (total_w - gap) / 2;
        let x = match tab {
            NetworkTab::Wifi => m,
            NetworkTab::Ethernet => m + w + gap,
        };
        Rect::new(x, y, w, h)
    }

    fn settings_rect(&self) -> Rect {
        let m = self.s.px(12);
        let bh = self.s.px(32);
        let fy = self.rect.h - self.s.px(NF_FOOT);
        Rect::new(m, fy + (self.s.px(NF_FOOT) - bh) / 2, self.rect.w - 2 * m, bh)
    }

    pub fn hit(&self, p: Point) -> Option<NetworkHit> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        if self.tab_rect(NetworkTab::Wifi).contains(l) {
            return Some(NetworkHit::Tab(NetworkTab::Wifi));
        }
        if self.tab_rect(NetworkTab::Ethernet).contains(l) {
            return Some(NetworkHit::Tab(NetworkTab::Ethernet));
        }
        if self.settings_rect().contains(l) {
            return Some(NetworkHit::Settings);
        }
        for k in 0..self.ap_count {
            if self.ap_rects[k].contains(l) {
                return Some(NetworkHit::WifiAp(k));
            }
        }
        Some(NetworkHit::Inside)
    }
}

pub(crate) fn render_network_flyout(
    nf: &mut NetworkFlyout,
    net: &NetworkStatus,
    look: &Look,
    g: &mut GlyphCache,
    icons: &mut IconCache,
) {
    nf.dirty = false;
    let size = nf.rect.size();
    if size.w <= 0 || size.h <= 0 {
        return;
    }
    if nf.cache.size() != size {
        nf.cache = Surface::new(size.w, size.h);
    }
    let colors = look.ui.colors;
    let (hover, pressed, tab) = (nf.hover, nf.pressed, nf.tab);
    let wifi_tab_r = nf.tab_rect(NetworkTab::Wifi);
    let eth_tab_r = nf.tab_rect(NetworkTab::Ethernet);
    let card_h = nf.card_height(net);
    let set_r = nf.settings_rect();
    let mut c = nf.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(14.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(14.0), look.line as f32, look.popup_border);

    // Header: title + overall status pill.
    let head_h = px(NF_HEAD);
    let title_s = style(look, 15.0, colors.text);
    draw_text(&mut c, g, &title_s, Point::new(px(16), baseline(&title_s, 0, head_h)), tr("Network & Internet"));
    let (badge_txt, badge_fg, badge_bg) = if net.disabled {
        (tr("Networking is off"), colors.text_dim, look.btn_hover)
    } else if net.has_internet() {
        (tr("Connected"), colors.accent, colors.accent_soft)
    } else if net.is_waiting_ip() {
        (tr("Connecting\u{2026}"), colors.warning, colors.warning.fade(38))
    } else if net.kind != NetworkKind::None || (net.eth_present && net.eth_link_up) {
        (tr("No Internet access"), colors.text_dim, look.btn_hover)
    } else {
        (tr("No connection"), colors.text_dim, look.btn_hover)
    };
    let bs = style(look, 11.5, badge_fg);
    let bw = measure(&bs, badge_txt) as i32 + px(16);
    let pill = Rect::new(size.w - px(16) - bw, (head_h - px(22)) / 2, bw, px(22));
    c.fill_rounded_rect(pill, pxf(11.0), badge_bg);
    text_centered(&mut c, g, &bs, pill, badge_txt);
    c.fill_rect(Rect::new(px(16), head_h - look.line, size.w - px(32), look.line), look.border);

    // Segmented tabs: Wi-Fi | Ethernet.
    for (t, r, icon, label) in [
        (NetworkTab::Wifi, wifi_tab_r, Icon::Wifi, tr("Wi-Fi")),
        (NetworkTab::Ethernet, eth_tab_r, Icon::Ethernet, tr("Ethernet")),
    ] {
        let active = tab == t;
        let is_hover = hover == Some(NetworkHit::Tab(t));
        let is_press = pressed == Some(NetworkHit::Tab(t));
        let bg = if active {
            colors.accent_soft
        } else if is_press {
            look.btn_press
        } else if is_hover {
            look.btn_hover
        } else {
            Color::TRANSPARENT
        };
        if bg != Color::TRANSPARENT {
            c.fill_rounded_rect(r, pxf(8.0), bg);
        }
        c.stroke_rounded_rect(
            r,
            pxf(8.0),
            look.line as f32,
            if active { colors.accent.fade(150) } else { look.border },
        );
        let fg = if active { colors.accent } else if is_hover { colors.text } else { colors.text_dim };
        let ts = style(look, 12.5, fg);
        let tw = px(16 + 6) + measure(&ts, label) as i32;
        let sx = r.x + (r.w - tw) / 2;
        icons.draw_centered(&mut c, icon, Rect::new(sx, r.y, px(16), r.h), px(15), fg);
        draw_text(&mut c, g, &ts, Point::new(sx + px(22), baseline(&ts, r.y, r.h)), label);
    }

    // Tab content card(s).
    let card_x = px(16);
    let card_w = size.w - 2 * card_x;
    let card_y = head_h + px(NF_TABS + 4);
    let card_r = Rect::new(card_x, card_y, card_w, card_h);
    c.fill_rounded_rect(card_r, pxf(12.0), look.btn_hover);
    c.stroke_rounded_rect(card_r, pxf(12.0), look.line as f32, look.border);

    let icon_box = Rect::new(card_r.x + px(14), card_r.y + px(14), px(36), px(36));
    let tx = icon_box.right() + px(12);
    let tw = (card_r.right() - px(14) - tx) as f32;
    let ns = style(look, 14.0, colors.text);

    let (present, up, card_icon, card_title, card_sub, sub_col) = match tab {
        NetworkTab::Ethernet => {
            let up = !net.disabled && net.eth_present && net.eth_link_up;
            let title = if net.eth_present { tr("Ethernet \u{b7} eth0") } else { tr("No Ethernet adapter") };
            let (sub, col) = if net.disabled {
                (tr("Networking is off"), colors.text_dim)
            } else if !net.eth_present {
                (tr("No wired network card detected."), colors.text_dim)
            } else if !net.eth_link_up {
                (tr("Cable unplugged"), colors.text_dim)
            } else if net.is_waiting_ip() {
                (tr("Getting IP address\u{2026}"), colors.warning)
            } else if net.has_internet() {
                (tr("Internet access"), colors.accent)
            } else {
                (tr("No Internet access"), colors.text_dim)
            };
            (net.eth_present, up, Icon::Ethernet, String::from(title), String::from(sub), col)
        }
        NetworkTab::Wifi => {
            let up = !net.disabled && net.wifi_present && net.kind == NetworkKind::Wifi;
            let title = if !net.wifi_present {
                String::from(tr("No Wi-Fi adapter"))
            } else if !net.wifi_ssid_str().is_empty() {
                String::from(net.wifi_ssid_str())
            } else {
                String::from(tr("Wi-Fi"))
            };
            let (sub, col) = if net.disabled {
                (tr("Networking is off"), colors.text_dim)
            } else if !net.wifi_present {
                (tr("No wireless network card detected."), colors.text_dim)
            } else if !up {
                (tr("Ready"), colors.text_dim)
            } else if net.is_waiting_ip() {
                (tr("Getting IP address\u{2026}"), colors.warning)
            } else if net.has_internet() {
                (tr("Internet access"), colors.accent)
            } else {
                (tr("No Internet access"), colors.text_dim)
            };
            (net.wifi_present, up, Icon::Wifi, title, String::from(sub), col)
        }
    };

    c.fill_rounded_rect(icon_box, pxf(9.0), if up { colors.accent_soft } else { look.popup_bg });
    icons.draw_centered(
        &mut c,
        card_icon,
        icon_box,
        px(20),
        if up { colors.accent } else if present { colors.text_dim } else { colors.text_disabled },
    );
    let ss = style(look, 12.0, sub_col);
    draw_text_elided(&mut c, g, &ns, Point::new(tx, baseline(&ns, card_r.y + px(13), px(20))), &card_title, tw);
    draw_text_elided(&mut c, g, &ss, Point::new(tx, baseline(&ss, card_r.y + px(33), px(18))), &card_sub, tw);

    // Detail rows: shown ONLY when there is IP/gateway/DNS on this tab, and never truncated.
    let rows_n = NetworkFlyout::detail_row_count(net, tab);
    if rows_n > 0 {
        let div_y = card_r.y + px(NF_CARD_BASE);
        c.fill_rect(Rect::new(card_r.x + px(14), div_y, card_r.w - px(28), look.line), look.border);

        let mut rows: Vec<(&'static str, String)> = Vec::new();
        if net.has_ip {
            let ip = fmt_ipv4(net.ipv4);
            rows.push((tr("IPv4"), alloc::format!("{}/{}", ip.as_str(), net.prefix)));
        }
        if net.has_gateway {
            rows.push((tr("Gateway"), String::from(fmt_ipv4(net.gateway).as_str())));
        }
        if net.dns_count > 0 {
            let mut s = String::from(fmt_ipv4(net.dns[0]).as_str());
            if net.dns_count > 1 {
                s.push_str(", ");
                s.push_str(fmt_ipv4(net.dns[1]).as_str());
            }
            rows.push((tr("DNS"), s));
        }

        let ks = style(look, 12.0, colors.text_dim);
        let vs = style(look, 12.0, colors.text);
        for (idx, (k, v)) in rows.iter().enumerate() {
            let ry = div_y + px(7) + idx as i32 * px(NF_ROW_H);
            let kw = measure(&ks, k) as i32;
            draw_text(&mut c, g, &ks, Point::new(card_r.x + px(14), baseline(&ks, ry, px(20))), k);
            let avail = (card_r.w - px(28) - kw - px(12)).max(px(40));
            let vw = (measure(&vs, v) as i32).min(avail);
            draw_text_elided(
                &mut c,
                g,
                &vs,
                Point::new(card_r.right() - px(14) - vw, baseline(&vs, ry, px(20))),
                v,
                avail as f32,
            );
        }
    }

    // Wi-Fi AP list (when on Wi-Fi tab and scanned APs exist).
    if nf.ap_count > 0 {
        let active_ssid = net.wifi_ssid_str();
        for k in 0..nf.ap_count {
            let ap = &net.wifi_aps[k];
            let r = nf.ap_rects[k];
            let is_active = net.kind == NetworkKind::Wifi && !active_ssid.is_empty() && ap.ssid_str() == active_ssid;
            let hit = Some(NetworkHit::WifiAp(k));
            let row_bg = if pressed == hit {
                look.btn_press
            } else if hover == hit {
                look.btn_hover
            } else if is_active {
                colors.accent_soft
            } else {
                Color::TRANSPARENT
            };
            if row_bg != Color::TRANSPARENT {
                c.fill_rounded_rect(r, pxf(8.0), row_bg);
            }
            let fg = if is_active { colors.accent } else { colors.text };
            icons.draw_centered(&mut c, Icon::Wifi, Rect::new(r.x + px(8), r.y, px(16), r.h), px(14), fg);
            let mut tx = r.x + px(30);
            let btn_txt = if is_active { tr("Connected") } else { tr("Connect") };
            let bs = style(look, 11.5, if is_active { colors.accent } else { colors.text });
            let bw = measure(&bs, btn_txt) as i32 + px(14);
            let br = Rect::new(r.right() - bw - px(6), r.y + (r.h - px(22)) / 2, bw, px(22));
            if !is_active {
                c.fill_rounded_rect(br, pxf(6.0), if hover == hit { colors.accent_soft } else { look.btn_hover });
                c.stroke_rounded_rect(br, pxf(6.0), look.line as f32, look.border);
            }
            text_centered(&mut c, g, &bs, br, btn_txt);

            let sig_txt = alloc::format!("{}%", ap.signal.min(100));
            let ss = style(look, 11.0, colors.text_dim);
            let sw = measure(&ss, &sig_txt) as i32;
            let sx = br.x - sw - px(8);
            draw_text(&mut c, g, &ss, Point::new(sx, baseline(&ss, r.y, r.h)), &sig_txt);

            let lock_w = if ap.secured {
                icons.draw_centered(&mut c, Icon::Lock, Rect::new(sx - px(18), r.y, px(14), r.h), px(12), colors.text_dim);
                px(20)
            } else {
                0
            };
            let max_ssid_w = (sx - lock_w - tx - px(6)).max(px(40)) as f32;
            let ns = style(look, 12.5, fg);
            draw_text_elided(&mut c, g, &ns, Point::new(tx, baseline(&ns, r.y, r.h)), ap.ssid_str(), max_ssid_w);
            let _ = &mut tx;
        }
    }

    // Footer: Network settings button.
    let foot_y = size.h - px(NF_FOOT);
    c.fill_rect(Rect::new(px(16), foot_y, size.w - px(32), look.line), look.border);
    let btn_bg = if pressed == Some(NetworkHit::Settings) {
        look.btn_press
    } else if hover == Some(NetworkHit::Settings) {
        look.btn_hover
    } else {
        Color::TRANSPARENT
    };
    if btn_bg != Color::TRANSPARENT {
        c.fill_rounded_rect(set_r, pxf(8.0), btn_bg);
    }
    let set_col = if hover == Some(NetworkHit::Settings) { colors.accent } else { colors.text };
    let set_s = style(look, 13.0, set_col);
    let label = tr("Network settings");
    let total_w = px(16 + 8) + measure(&set_s, label) as i32;
    let sx = set_r.x + (set_r.w - total_w) / 2;
    icons.draw_centered(&mut c, Icon::Settings, Rect::new(sx, set_r.y, px(16), set_r.h), px(16), set_col);
    draw_text(&mut c, g, &set_s, Point::new(sx + px(24), baseline(&set_s, set_r.y, set_r.h)), label);
}

// ---------------------------------------------------------------------------------------------
// Calendar & clock flyout

const CF_W: i32 = 324;
const CF_HEAD: i32 = 66;
const CF_MONTH_H: i32 = 38;
const CF_WD_H: i32 = 24;
const CF_CELL_W: i32 = 42;
const CF_CELL_H: i32 = 30;
const CF_FOOT: i32 = 46;
const CF_GAP: i32 = 10;

pub(crate) fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 30,
    }
}

pub(crate) fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Clickable regions inside [`CalendarFlyout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CalendarHit {
    PrevMonth,
    NextMonth,
    Today,
    Settings,
    Inside,
}

/// Live clock + monthly calendar flyout anchored above the panel's right edge.
pub(crate) struct CalendarFlyout {
    pub open: bool,
    pub view_year: i32,
    pub view_month: u32,
    pub rect: Rect,
    pub cache: Surface<'static>,
    pub dirty: bool,
    pub hover: Option<CalendarHit>,
    pub pressed: Option<CalendarHit>,
    pub s: Scale,
}

pub(crate) struct CalendarState {
    /// Local Unix time in seconds (`None` when no RTC is available).
    pub local_secs: Option<i64>,
    /// Monotonic uptime in seconds (fallback when no RTC).
    pub uptime_secs: u64,
    pub clock_24h: bool,
}

impl CalendarFlyout {
    pub fn new() -> CalendarFlyout {
        CalendarFlyout {
            open: false,
            view_year: 2026,
            view_month: 1,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
            dirty: true,
            hover: None,
            pressed: None,
            s: Scale::ONE,
        }
    }

    pub fn jump_to_today(&mut self, local_secs: Option<i64>) {
        if let Some(secs) = local_secs {
            let (y, m, _) = civil(secs.div_euclid(86_400));
            self.view_year = y as i32;
            self.view_month = m;
        }
    }

    pub fn step_month(&mut self, delta: i32) {
        let idx = self.view_year * 12 + (self.view_month as i32 - 1) + delta;
        self.view_year = idx.div_euclid(12);
        self.view_month = (idx.rem_euclid(12) + 1) as u32;
        self.dirty = true;
    }

    pub fn place(&mut self, panel: Rect, screen: Size, s: Scale) {
        self.s = s;
        let w = s.px(CF_W).min(panel.w);
        let h = s.px(CF_HEAD + CF_MONTH_H + CF_WD_H + 6 * CF_CELL_H + 14 + CF_FOOT);
        let x = panel.right() - w;
        let y = (panel.y - s.px(CF_GAP) - h).max(s.px(CF_GAP));
        let _ = screen;
        let r = Rect::new(x, y, w, h);
        if r != self.rect {
            self.rect = r;
            self.dirty = true;
        }
    }

    fn next_rect(&self) -> Rect {
        let b = self.s.px(28);
        let y = self.s.px(CF_HEAD) + (self.s.px(CF_MONTH_H) - b) / 2;
        Rect::new(self.rect.w - self.s.px(16) - b, y, b, b)
    }

    fn prev_rect(&self) -> Rect {
        let n = self.next_rect();
        Rect::new(n.x - self.s.px(4) - n.w, n.y, n.w, n.h)
    }

    fn today_rect(&self) -> Rect {
        let p = self.prev_rect();
        let w = self.s.px(52);
        Rect::new(p.x - self.s.px(8) - w, p.y, w, p.h)
    }

    fn settings_rect(&self) -> Rect {
        let m = self.s.px(12);
        let bh = self.s.px(32);
        let fy = self.rect.h - self.s.px(CF_FOOT);
        Rect::new(m, fy + (self.s.px(CF_FOOT) - bh) / 2, self.rect.w - 2 * m, bh)
    }

    pub fn hit(&self, p: Point) -> Option<CalendarHit> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        if self.prev_rect().contains(l) {
            return Some(CalendarHit::PrevMonth);
        }
        if self.next_rect().contains(l) {
            return Some(CalendarHit::NextMonth);
        }
        if self.today_rect().contains(l) {
            return Some(CalendarHit::Today);
        }
        if self.settings_rect().contains(l) {
            return Some(CalendarHit::Settings);
        }
        Some(CalendarHit::Inside)
    }
}

pub(crate) fn month_full_name(m: u32) -> &'static str {
    match m {
        1 => tr("January"),
        2 => tr("February"),
        3 => tr("March"),
        4 => tr("April"),
        5 => tr("May"),
        6 => tr("June"),
        7 => tr("July"),
        8 => tr("August"),
        9 => tr("September"),
        10 => tr("October"),
        11 => tr("November"),
        _ => tr("December"),
    }
}

pub(crate) fn weekday_full_name(wd_thu0: i64) -> &'static str {
    match wd_thu0.rem_euclid(7) {
        0 => tr("Thursday"),
        1 => tr("Friday"),
        2 => tr("Saturday"),
        3 => tr("Sunday"),
        4 => tr("Monday"),
        5 => tr("Tuesday"),
        _ => tr("Wednesday"),
    }
}

pub(crate) fn render_calendar_flyout(
    cf: &mut CalendarFlyout,
    st: &CalendarState,
    look: &Look,
    g: &mut GlyphCache,
    icons: &mut IconCache,
) {
    cf.dirty = false;
    let size = cf.rect.size();
    if size.w <= 0 || size.h <= 0 {
        return;
    }
    if cf.cache.size() != size {
        cf.cache = Surface::new(size.w, size.h);
    }
    let colors = look.ui.colors;
    let (hover, pressed) = (cf.hover, cf.pressed);
    let prev_r = cf.prev_rect();
    let next_r = cf.next_rect();
    let today_r = cf.today_rect();
    let set_r = cf.settings_rect();
    let mut c = cf.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(14.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(14.0), look.line as f32, look.popup_border);

    // Header: big live time + full date.
    let mut time_buf: Buf<24> = Buf::new();
    let mut date_buf: Buf<48> = Buf::new();
    let today_ymd = if let Some(secs) = st.local_secs {
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        let (hh, mm, ss) = (rem / 3600, (rem / 60) % 60, rem % 60);
        if st.clock_24h {
            let _ = write!(time_buf, "{:02}:{:02}:{:02}", hh, mm, ss);
        } else {
            let h12 = (hh + 11) % 12 + 1;
            let _ = write!(time_buf, "{}:{:02}:{:02} {}", h12, mm, ss, if hh < 12 { "AM" } else { "PM" });
        }
        let (y, m, d) = civil(days);
        let _ = write!(date_buf, "{}, {} {} {}", weekday_full_name(days), d, month_full_name(m), y);
        Some((y, m, d))
    } else {
        let s = st.uptime_secs;
        let _ = write!(time_buf, "{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60);
        let _ = write!(date_buf, "{}", tr("uptime"));
        None
    };

    let ts = style(look, 22.0, colors.text);
    let ds = style(look, 12.5, colors.text_dim);
    draw_text(&mut c, g, &ts, Point::new(px(16), baseline(&ts, px(10), px(28))), time_buf.as_str());
    draw_text_elided(&mut c, g, &ds, Point::new(px(16), baseline(&ds, px(40), px(18))), date_buf.as_str(), (size.w - px(32)) as f32);
    let head_h = px(CF_HEAD);
    c.fill_rect(Rect::new(px(16), head_h - look.line, size.w - px(32), look.line), look.border);

    // Month header + Today / Prev / Next controls.
    let mut m_buf: Buf<32> = Buf::new();
    let _ = write!(m_buf, "{} {}", month_full_name(cf.view_month), cf.view_year);
    let ms = style(look, 13.5, colors.text);
    draw_text_elided(
        &mut c,
        g,
        &ms,
        Point::new(px(16), baseline(&ms, head_h, px(CF_MONTH_H))),
        m_buf.as_str(),
        (today_r.x - px(24)) as f32,
    );

    let today_bg = if pressed == Some(CalendarHit::Today) {
        look.btn_press
    } else if hover == Some(CalendarHit::Today) {
        look.btn_hover
    } else {
        Color::TRANSPARENT
    };
    if today_bg != Color::TRANSPARENT {
        c.fill_rounded_rect(today_r, pxf(7.0), today_bg);
    }
    c.stroke_rounded_rect(today_r, pxf(7.0), look.line as f32, look.border);
    let today_s = style(look, 11.5, if hover == Some(CalendarHit::Today) { colors.accent } else { colors.text_dim });
    text_centered(&mut c, g, &today_s, today_r, tr("Today"));

    for (hit, r, arrow) in [
        (CalendarHit::PrevMonth, prev_r, "\u{2039}"),
        (CalendarHit::NextMonth, next_r, "\u{203a}"),
    ] {
        let bg = if pressed == Some(hit) {
            look.btn_press
        } else if hover == Some(hit) {
            look.btn_hover
        } else {
            Color::TRANSPARENT
        };
        if bg != Color::TRANSPARENT {
            c.fill_rounded_rect(r, pxf(7.0), bg);
        }
        let as_ = style(look, 16.0, if hover == Some(hit) { colors.text } else { colors.text_dim });
        text_centered(&mut c, g, &as_, r, arrow);
    }

    // Weekday headers (Monday-first).
    let grid_x = (size.w - 7 * px(CF_CELL_W)) / 2;
    let wd_y = head_h + px(CF_MONTH_H);
    let wds = style(look, 11.5, colors.text_dim);
    for (col, lbl) in ["L", "M", "X", "J", "V", "S", "D"].iter().enumerate() {
        let r = Rect::new(grid_x + col as i32 * px(CF_CELL_W), wd_y, px(CF_CELL_W), px(CF_WD_H));
        text_centered(&mut c, g, &wds, r, lbl);
    }

    // 6x7 day grid.
    let first_days = days_from_civil(cf.view_year, cf.view_month, 1);
    // 1970-01-01 was Thursday (offset 3 from Monday).
    let first_wd = (first_days + 3).rem_euclid(7) as i32; // 0 = Mon .. 6 = Sun
    let dim = days_in_month(cf.view_year, cf.view_month) as i32;
    let prev_idx = cf.view_year * 12 + (cf.view_month as i32 - 1) - 1;
    let prev_dim = days_in_month(prev_idx.div_euclid(12), (prev_idx.rem_euclid(12) + 1) as u32) as i32;
    let grid_y = wd_y + px(CF_WD_H);

    for slot in 0..42i32 {
        let row = slot / 7;
        let col = slot % 7;
        let cell = Rect::new(
            grid_x + col * px(CF_CELL_W) + px(2),
            grid_y + row * px(CF_CELL_H) + px(1),
            px(CF_CELL_W - 4),
            px(CF_CELL_H - 2),
        );
        let day_offset = slot - first_wd + 1;
        let (day_num, in_month) = if day_offset < 1 {
            (prev_dim + day_offset, false)
        } else if day_offset > dim {
            (day_offset - dim, false)
        } else {
            (day_offset, true)
        };
        let is_today = in_month
            && today_ymd == Some((cf.view_year as i64, cf.view_month, day_num as u32));
        if is_today {
            c.fill_rounded_rect(cell, pxf(8.0), colors.accent);
        }
        let mut db: Buf<4> = Buf::new();
        let _ = write!(db, "{}", day_num);
        let col_fg = if is_today {
            colors.on_accent
        } else if in_month {
            colors.text
        } else {
            colors.text_disabled
        };
        let ds = style(look, 12.5, col_fg);
        text_centered(&mut c, g, &ds, cell, db.as_str());
    }

    // Footer: Date & time settings button.
    let foot_y = size.h - px(CF_FOOT);
    c.fill_rect(Rect::new(px(16), foot_y, size.w - px(32), look.line), look.border);
    let btn_bg = if pressed == Some(CalendarHit::Settings) {
        look.btn_press
    } else if hover == Some(CalendarHit::Settings) {
        look.btn_hover
    } else {
        Color::TRANSPARENT
    };
    if btn_bg != Color::TRANSPARENT {
        c.fill_rounded_rect(set_r, pxf(8.0), btn_bg);
    }
    let set_col = if hover == Some(CalendarHit::Settings) { colors.accent } else { colors.text };
    let set_s = style(look, 13.0, set_col);
    let label = tr("Date & time settings");
    let total_w = px(16 + 8) + measure(&set_s, label) as i32;
    let sx = set_r.x + (set_r.w - total_w) / 2;
    icons.draw_centered(&mut c, Icon::Clock, Rect::new(sx, set_r.y, px(16), set_r.h), px(16), set_col);
    draw_text(&mut c, g, &set_s, Point::new(sx + px(24), baseline(&set_s, set_r.y, set_r.h)), label);
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_faces() {
        // 2026-11-30 14:32 UTC: 20_787 days since the epoch.
        let min = 20_787 * 1440 + 14 * 60 + 32;
        let (a, b) = ClockFace::Wall(min).lines();
        assert_eq!(a.as_str(), "14:32");
        assert_eq!(b.as_str(), "Mon 30 Nov");
        let (a, _) = ClockFace::Wall12(min).lines();
        assert_eq!(a.as_str(), "2:32 PM");
        let midnight = 20_787 * 1440 + 5;
        assert_eq!(ClockFace::Wall12(midnight).lines().0.as_str(), "12:05 AM");
        assert_eq!(ClockFace::Wall12(midnight + 12 * 60).lines().0.as_str(), "12:05 PM");
        let (a, b) = ClockFace::Uptime(125).lines();
        assert_eq!((a.as_str(), b.as_str()), ("2:05", "uptime"));
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(-1), (1969, 12, 31));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }

    #[test]
    fn battery_sits_between_status_and_clock() {
        let mut p = Panel::new(Size::new(1280, 800), Scale::ONE);
        // No battery: network sits left of clock, layout left of network, status left of layout.
        assert_eq!(p.battery_rect(), None);
        let (clock, net, layout, status) = (p.clock_rect(), p.network_rect(), p.layout_rect(), p.status_rect());
        assert!(status.right() <= layout.x && layout.right() <= net.x && net.right() <= clock.x);
        assert_eq!(p.hit(Point::new(p.rect.x + net.x + 4, p.rect.y + net.y + 4)), Some(PanelHit::Network));
        // With one: power, clock, battery, network, status meters, layout chip.
        p.battery = true;
        let b = p.battery_rect().unwrap();
        let net = p.network_rect();
        assert_eq!((p.clock_rect().x, p.clock_rect().w), (clock.x, clock.w));
        assert!(b.right() <= clock.x);
        assert!(net.right() <= b.x);
        assert!(p.status_rect().right() <= net.x);
        assert!(p.layout_rect().right() <= p.status_rect().x);
        assert_eq!(p.hit(Point::new(p.rect.x + b.x + 4, p.rect.y + b.y + 4)), Some(PanelHit::Battery));
        assert_eq!(p.hit(Point::new(p.rect.x + net.x + 4, p.rect.y + net.y + 4)), Some(PanelHit::Network));
    }

    fn toast(title: &str, critical: bool) -> Toast {
        Toast {
            id: 0,
            icon: Icon::Settings,
            app: String::from("MaxOS"),
            title: String::from(title),
            lines: alloc::vec![String::from("cuerpo")],
            critical,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
            dirty: true,
            hover: false,
            anim_in: None,
            closing: None,
            expires: None,
            timeout_ms: 0,
            owner: None,
        }
    }

    #[test]
    fn toast_stack_geometry_and_queue() {
        let panel = Panel::new(Size::new(1280, 800), Scale::ONE);
        let mut ts = Toasts::new();
        for i in 0..5 {
            ts.push(toast("t", i == 4), 1000);
        }
        // Max 3 visible, the rest queued; normal ones expire, critical does not.
        assert_eq!((ts.visible.len(), ts.queue.len()), (3, 2));
        assert_eq!(ts.next_expiry(), Some(1000 + TOAST_MS));
        ts.layout(panel.rect, Scale::ONE);
        // Right-aligned with the panel, above it, newest at the bottom, no overlaps.
        let newest = ts.visible.last().unwrap().rect;
        assert_eq!(newest.right(), panel.rect.right());
        assert_eq!(newest.bottom(), panel.rect.y - TOAST_GAP);
        for w in ts.visible.windows(2) {
            assert!(w[0].rect.bottom() <= w[1].rect.y - TOAST_GAP + 1);
            assert_eq!(w[0].rect.x, w[1].rect.x);
        }
        // Hit only on the toast itself; X reported separately.
        let c = Point::new(newest.x + 10, newest.y + 10);
        assert_eq!(ts.hit(c, Scale::ONE, false), Some((ts.visible[2].id, false)));
        let x = Point::new(newest.right() - 12, newest.y + 12);
        assert_eq!(ts.hit(x, Scale::ONE, false), Some((ts.visible[2].id, true)));
        assert_eq!(ts.hit(Point::new(10, 10), Scale::ONE, false), None);
        // Fullscreen hides normal toasts, critical ones still hit.
        assert_eq!(ts.hit(c, Scale::ONE, true), None);
        // Promotion after a slot frees (critical queued toast keeps no expiry).
        ts.visible.remove(0);
        assert!(ts.promote(2000));
        assert_eq!((ts.visible.len(), ts.queue.len()), (3, 1));
        ts.visible.remove(0);
        assert!(ts.promote(3000));
        assert!(ts.visible.last().unwrap().critical);
        assert_eq!(ts.visible.last().unwrap().expires, None);
    }

    fn entry(id: u64, read: bool) -> NotifEntry {
        NotifEntry {
            id,
            at_ms: 3_600_000,
            wall_min: Some(20_787 * 1440 + 14 * 60 + 32),
            icon: Icon::Info,
            app: String::from("Test"),
            title: String::from("Hola"),
            lines: alloc::vec![String::from("cuerpo")],
            critical: false,
            read,
            owner: None,
        }
    }

    #[test]
    fn center_geometry_hit_and_scroll() {
        let panel = Panel::new(Size::new(1280, 800), Scale::ONE);
        // Bell sits between clock and power; approved order is preserved.
        assert!(panel.clock_rect().right() <= panel.bell_rect().x);
        assert!(panel.bell_rect().right() <= panel.power_btn().x);
        assert_eq!(
            panel.hit(Point::new(panel.rect.x + panel.bell_rect().x + 4, panel.rect.y + panel.bell_rect().y + 4)),
            Some(PanelHit::Bell)
        );
        let entries: Vec<NotifEntry> = (0..8).map(|i| entry(i + 1, i > 0)).collect();
        let mut ct = Center::new();
        ct.open = true;
        ct.place(panel.rect, Size::new(1280, 800), Scale::ONE, entries.len());
        // Right-aligned with the panel, above it, list capped at 5 entries.
        assert_eq!(ct.rect.right(), panel.rect.right());
        assert_eq!(ct.rect.bottom(), panel.rect.y - 10);
        assert_eq!(ct.list_rect().h, 5 * C_ENTRY);
        // Header chip pair (moon, trash) / entry hits; outside is None. The list
        // starts right under the header (no DND row in it any more).
        let (ox, oy) = (ct.rect.x, ct.rect.y);
        let at = move |x: i32, y: i32| Point::new(ox + x, oy + y);
        assert_eq!(ct.hit(at(ct.rect.w - 29, 23), &entries), Some(CenterHit::ClearAll));
        assert_eq!(ct.hit(at(ct.rect.w - 71, 23), &entries), Some(CenterHit::Dnd));
        assert_eq!(ct.hit(at(60, C_HEAD + 20), &entries), Some(CenterHit::Entry(1)));
        assert_eq!(ct.hit(Point::new(10, 10), &entries), None);
        // Scroll clamps to the overflow; empty center has no clear/entry hits.
        ct.scroll = 10_000;
        ct.clamp_scroll(entries.len());
        assert_eq!(ct.scroll, 3 * C_ENTRY);
        ct.place(panel.rect, Size::new(1280, 800), Scale::ONE, 0);
        assert_eq!(ct.scroll, 0);
        let p = Point::new(ct.rect.x + ct.rect.w - 29, ct.rect.y + 23);
        assert_eq!(ct.hit(p, &[]), Some(CenterHit::Inside));
        // The moon chip still toggles with an empty history.
        let p = Point::new(ct.rect.x + ct.rect.w - 71, ct.rect.y + 23);
        assert_eq!(ct.hit(p, &[]), Some(CenterHit::Dnd));
        // Arrival time formatting.
        assert_eq!(entry(1, false).time_text(true).as_str(), "14:32");
        assert_eq!(entry(1, false).time_text(false).as_str(), "2:32 PM");
    }

    #[test]
    fn buf_truncates_on_char_boundary() {
        let mut b: Buf<4> = Buf::new();
        let _ = write!(b, "aéé");
        assert_eq!(b.as_str(), "aé");
    }

    #[test]
    fn search_is_case_insensitive() {
        assert!(contains_ci("Terminal", "term"));
        assert!(contains_ci("Éditeur", "édit"));
        assert!(!contains_ci("Files", "x"));
    }

    #[test]
    fn network_flyout_and_tooltip_states() {
        let panel = Panel::new(Size::new(1280, 800), Scale::ONE);
        let mut nf = NetworkFlyout::new();
        let mut st = NetworkStatus::default();
        nf.open = true;
        nf.sync_default_tab(&st);
        nf.place(panel.rect, Size::new(1280, 800), Scale::ONE, &st);
        let h_no_ip = nf.rect.h;
        assert_eq!(nf.rect.right(), panel.rect.right());
        assert!(nf.rect.bottom() < panel.rect.y);

        let wr = nf.tab_rect(NetworkTab::Wifi);
        let er = nf.tab_rect(NetworkTab::Ethernet);
        assert_eq!(
            nf.hit(Point::new(nf.rect.x + wr.x + 10, nf.rect.y + wr.y + 10)),
            Some(NetworkHit::Tab(NetworkTab::Wifi))
        );
        assert_eq!(
            nf.hit(Point::new(nf.rect.x + er.x + 10, nf.rect.y + er.y + 10)),
            Some(NetworkHit::Tab(NetworkTab::Ethernet))
        );
        let sr = nf.settings_rect();
        assert_eq!(
            nf.hit(Point::new(nf.rect.x + sr.x + 10, nf.rect.y + sr.y + 10)),
            Some(NetworkHit::Settings)
        );
        assert_eq!(
            nf.hit(Point::new(nf.rect.x + 20, nf.rect.y + 20)),
            Some(NetworkHit::Inside)
        );
        assert_eq!(nf.hit(Point::new(10, 10)), None);

        // Tooltip lines for Ethernet with IP, waiting IP, and disconnected.
        let (t, s) = network_tooltip_lines(&st);
        assert_eq!((t.as_str(), s.as_str()), ("Not connected", "No Internet access"));

        st.kind = NetworkKind::Ethernet;
        st.eth_present = true;
        st.eth_link_up = true;
        let (t, s) = network_tooltip_lines(&st);
        assert_eq!((t.as_str(), s.as_str()), ("Ethernet (eth0)", "Getting IP address\u{2026}"));

        st.has_ip = true;
        st.ipv4 = [10, 0, 2, 15];
        st.prefix = 24;
        st.has_gateway = true;
        st.gateway = [10, 0, 2, 2];
        st.dns[0] = [10, 0, 2, 3];
        st.dns_count = 1;
        nf.place(panel.rect, Size::new(1280, 800), Scale::ONE, &st);
        assert!(nf.rect.h > h_no_ip);
        let (t, s) = network_tooltip_lines(&st);
        assert_eq!(t.as_str(), "Ethernet (eth0)");
        assert!(s.contains("10.0.2.15"));
    }

    #[test]
    fn calendar_flyout_navigation_and_hits() {
        let panel = Panel::new(Size::new(1280, 800), Scale::ONE);
        let mut cf = CalendarFlyout::new();
        cf.open = true;
        cf.view_year = 2026;
        cf.view_month = 12;
        cf.place(panel.rect, Size::new(1280, 800), Scale::ONE);
        assert_eq!(cf.rect.right(), panel.rect.right());
        assert!(cf.rect.bottom() < panel.rect.y);

        cf.step_month(1);
        assert_eq!((cf.view_year, cf.view_month), (2027, 1));
        cf.step_month(-1);
        assert_eq!((cf.view_year, cf.view_month), (2026, 12));

        let pr = cf.prev_rect();
        let nr = cf.next_rect();
        let tr_ = cf.today_rect();
        let sr = cf.settings_rect();
        assert_eq!(cf.hit(Point::new(cf.rect.x + pr.x + 4, cf.rect.y + pr.y + 4)), Some(CalendarHit::PrevMonth));
        assert_eq!(cf.hit(Point::new(cf.rect.x + nr.x + 4, cf.rect.y + nr.y + 4)), Some(CalendarHit::NextMonth));
        assert_eq!(cf.hit(Point::new(cf.rect.x + tr_.x + 4, cf.rect.y + tr_.y + 4)), Some(CalendarHit::Today));
        assert_eq!(cf.hit(Point::new(cf.rect.x + sr.x + 4, cf.rect.y + sr.y + 4)), Some(CalendarHit::Settings));
        assert_eq!(cf.hit(Point::new(cf.rect.x + 12, cf.rect.y + 12)), Some(CalendarHit::Inside));
        assert_eq!(cf.hit(Point::new(10, 10)), None);
    }
}

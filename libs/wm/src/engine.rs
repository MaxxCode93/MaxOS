//! [`Engine`]: the compositor engine and its host API (see the crate docs for the contract).

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use maxos_gfx::{Canvas, GlyphCache, Point, Rect, Region, ShadowCache, Size, Surface};
use maxos_proto::{Event, Request};
use maxos_ui::{ColorIcons, Fonts, IconCache, Scale};

use crate::cursor::{CursorImage, CursorKind, CursorSet};
use crate::desktop::{DesktopConfirm, DesktopIcons, DesktopMenu};
use crate::keymap::{Keyboard, Layout};
use crate::lock::{ElevationModal, LockScreen};
use crate::look::{wallpaper_style, Look};
use crate::shell::{wrap_body, CalendarFlyout, Center, ClockFace, Launcher, Menu, NetworkFlyout, NetworkTab, NetworkTooltip, NotifEntry, Panel, Switcher, Toast, Toasts, HISTORY_MAX};
use crate::window::{Ctl, Window};
use crate::{AppEntry, ClientId, ClientMemory, Config, HostAction, Notification, Status, Urgency};

/// Pointer grab: who receives pointer events while buttons are held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Grab {
    None,
    /// A button went down in a window's content: it gets all motion until release.
    Client { win: u32 },
    /// Dragging a window by its title bar.
    Move { win: u32, off: Point, start: Point, moved: bool },
    /// Resizing from `edges`.
    Resize { win: u32, edges: u8, start: Point, frame: Rect },
    /// A title-bar button is held.
    Ctl { win: u32, ctl: Ctl },
    /// A shell item is held (activated on release over the same item).
    Shell(crate::input::ShellTarget),
    /// Dragging a desktop icon across the grid or onto a folder.
    DesktopIcon { idx: usize, start: Point, cur: Point, moved: bool },
    /// Dragging a rubber-band selection rectangle on the desktop background.
    DesktopMarquee { start: Point, cur: Point },
}

/// Per-client state.
pub(crate) struct Client {
    pub id: ClientId,
    pub greeted: bool,
    pub name: String,
    pub icon: maxos_ui::Icon,
    pub windows: u32,
    pub queued: u32,
    pub errors: u32,
    /// Settings subscription: 0 none, 1 `GetSettings` (gets `Settings` events), 2
    /// `GetFullSettings` (gets `FullSettings` events).
    pub settings_sub: u8,
    /// Has sent `Notify`: may receive `NotificationClosed` events.
    pub notified: bool,
}

/// Counters for tests and benchmarks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Frames rendered.
    pub frames: u64,
    /// Pixels composited (sum of damaged areas).
    pub pixels: u64,
    /// Client commits processed.
    pub commits: u64,
    /// Pixels copied from client buffers.
    pub copied: u64,
}

/// The compositor engine: scene, window management, input routing, client protocol, shell
/// and damage-tracked rendering. Pure: it never blocks, reads no clock and performs no I/O.
pub struct Engine {
    pub(crate) screen: Size,
    pub(crate) frame_interval: u64,
    pub(crate) reduce_motion: bool,
    pub(crate) sw_cursor: bool,
    pub(crate) show_clock: bool,
    pub(crate) tz_minutes: i32,
    pub(crate) clock_24h: bool,
    pub(crate) language: maxos_i18n::Lang,
    pub(crate) wallpaper_style: u8,
    pub(crate) accent: u8,
    pub(crate) desktop_icon_size: u8,
    pub(crate) panel_compact: bool,

    pub(crate) fonts: Fonts,
    pub(crate) look: Look,
    pub(crate) glyphs: GlyphCache,
    pub(crate) icons: IconCache,
    pub(crate) shadows: ShadowCache,
    pub(crate) wallpaper: Surface<'static>,
    /// Coverage of a bottom-left content corner (`corner_r²`).
    pub(crate) corner: Vec<u8>,
    pub(crate) corner_r: i32,
    pub(crate) cursors: CursorSet,
    /// Cursor size at 100 % ([`Config::cursor_size`]).
    pub(crate) cursor_base: i32,
    /// The mode the display booted in.
    pub(crate) boot_screen: Size,
    /// [`Config::fixed_resolution`].
    pub(crate) fixed_resolution: bool,

    /// Windows, bottom to top.
    pub(crate) wins: Vec<Window>,
    pub(crate) next_win: u32,
    pub(crate) next_seq: u32,
    pub(crate) focus: Option<u32>,
    /// Most recently focused first.
    pub(crate) mru: Vec<u32>,
    pub(crate) clients: Vec<Client>,
    pub(crate) next_client: u32,

    pub(crate) kbd: Keyboard,
    pub(crate) pointer: Point,
    pub(crate) buttons: u8,
    pub(crate) grab: Grab,
    pub(crate) pointer_win: Option<u32>,
    pub(crate) last_title_click: Option<(u64, Point, u32)>,
    pub(crate) cursor: Option<CursorKind>,
    pub(crate) cursor_changed: bool,
    pub(crate) snap: Option<(crate::window::Mode, Rect)>,
    pub(crate) consumed: [u64; 4],
    pub(crate) logo_alone: bool,

    pub(crate) apps: Vec<AppEntry>,
    pub(crate) status: Status,
    pub(crate) wall_offset: Option<i64>,
    pub(crate) clock_face: ClockFace,
    pub(crate) desktop: DesktopIcons,
    pub(crate) desktop_menu: DesktopMenu,
    pub(crate) desktop_confirm: DesktopConfirm,
    pub(crate) color_icons: ColorIcons,
    pub(crate) panel: Panel,
    pub(crate) launcher: Launcher,
    pub(crate) menu: Menu,
    pub(crate) switcher: Switcher,
    pub(crate) toasts: Toasts,
    /// Notification history, newest first (N3; memory only).
    pub(crate) history: Vec<NotifEntry>,
    pub(crate) center: Center,
    pub(crate) net_flyout: NetworkFlyout,
    pub(crate) net_tooltip: NetworkTooltip,
    pub(crate) cal: CalendarFlyout,
    pub(crate) cal_last_sec: u64,
    /// Do-not-disturb: normal toasts go straight to history, critical still show.
    pub(crate) dnd: bool,
    pub(crate) lock: LockScreen,
    pub(crate) elevation: ElevationModal,
    pub(crate) clipboard: String,
    pub(crate) desktop_cut: bool,

    pub(crate) now: u64,
    /// Panel visibility at the last frame (it hides under a top fullscreen window).
    pub(crate) panel_was_hidden: bool,
    pub(crate) damage: Region,
    pub(crate) last_frame: Option<u64>,
    pub(crate) events: VecDeque<(ClientId, Event)>,
    pub(crate) actions: VecDeque<HostAction>,
    pub(crate) stats: Stats,
}

/// Snapshot of a window for the host / tests ([`Engine::windows`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    /// Owning client.
    pub client: ClientId,
    /// The client's id for the window.
    pub id: u32,
    /// Title.
    pub title: String,
    /// Outer frame (decorations included), screen coordinates.
    pub frame: Rect,
    /// Content area, screen coordinates.
    pub content: Rect,
    /// Geometry mode.
    pub mode: crate::Mode,
    /// Minimized?
    pub minimized: bool,
    /// Has keyboard focus?
    pub focused: bool,
    /// Visible (mapped: the client committed at least once)?
    pub mapped: bool,
}

/// The screen size as a protocol resolution.
pub(crate) fn res_of(s: Size) -> maxos_proto::Resolution {
    maxos_proto::Resolution::new(s.w.clamp(0, u16::MAX as i32) as u16, s.h.clamp(0, u16::MAX as i32) as u16)
}

/// Glyph cache budget: 512 KiB at 100 %, growing with the glyph area (scale²).
fn glyph_budget(s: Scale) -> usize {
    let p = s.percent() as usize;
    512 * 1024 * p * p / 10_000
}

/// Cursor image size for a 100 % size `base` at scale `s` (at most 64: the hardware cursor).
fn cursor_px(base: i32, s: Scale) -> i32 {
    s.px(base).min(64)
}

fn corner_mask(r: i32) -> Vec<u8> {
    let mut v = Vec::with_capacity((r * r) as usize);
    let rf = r as f32;
    for y in 0..r {
        for x in 0..r {
            let dx = rf - (x as f32 + 0.5);
            let dy = y as f32 + 0.5;
            let d2 = dx * dx + dy * dy;
            // Signed distance to the circle edge, via a cheap sqrt (Newton from a guess).
            let mut s = if d2 > 0.0 { (d2 + rf * rf) / (2.0 * rf) } else { 0.0 };
            for _ in 0..3 {
                if s > 0.0 {
                    s = 0.5 * (s + d2 / s);
                }
            }
            let cov = (0.5 - (s - rf)).clamp(0.0, 1.0);
            v.push((cov * 255.0 + 0.5) as u8);
        }
    }
    v
}

impl Engine {
    /// Creates the engine for a screen of `cfg.screen` pixels. `fonts` are the desktop fonts
    /// (as for maxos-ui). Renders the wallpaper and rasterizes the cursors (a few ms).
    pub fn new(cfg: Config, fonts: Fonts) -> Engine {
        let screen = Size::new(cfg.screen.w.clamp(64, maxos_gfx::MAX_DIM), cfg.screen.h.clamp(64, maxos_gfx::MAX_DIM));
        let scale = Scale::new(maxos_proto::clamp_scale(res_of(screen), cfg.scale)).unwrap_or(Scale::ONE);
        let accent = cfg.accent.min(4);
        let wallpaper_id = cfg.wallpaper.min(3);
        let desktop_icon_size = cfg.desktop_icon_size.min(2);
        let panel_compact = cfg.panel_compact;
        let look = Look::new_with(fonts, cfg.dark, scale, accent);
        let corner_r = look.radius - look.line;
        let mut kbd = Keyboard::new(cfg.layout);
        kbd.repeat_delay = cfg.repeat_delay_ms;
        kbd.repeat_interval = cfg.repeat_interval_ms;
        let mut e = Engine {
            screen,
            frame_interval: cfg.frame_interval_ms.max(1) as u64,
            reduce_motion: cfg.reduce_motion,
            sw_cursor: cfg.software_cursor,
            show_clock: cfg.clock,
            tz_minutes: cfg.tz_minutes,
            clock_24h: cfg.clock_24h,
            language: {
                maxos_i18n::set(cfg.language);
                cfg.language
            },
            wallpaper_style: wallpaper_id,
            accent,
            desktop_icon_size,
            panel_compact,
            fonts,
            look,
            glyphs: GlyphCache::new(glyph_budget(scale)),
            icons: IconCache::new(),
            shadows: ShadowCache::new(6),
            wallpaper: wallpaper_style(screen, cfg.dark, wallpaper_id),
            corner: corner_mask(corner_r),
            corner_r,
            cursors: CursorSet::new(cursor_px(cfg.cursor_size, scale)),
            cursor_base: cfg.cursor_size,
            boot_screen: cfg.boot_screen.unwrap_or(screen),
            fixed_resolution: cfg.fixed_resolution,
            wins: Vec::new(),
            next_win: 1,
            next_seq: 0,
            focus: None,
            mru: Vec::new(),
            clients: Vec::new(),
            next_client: 1,
            kbd,
            pointer: Point::new(screen.w / 2, screen.h / 2),
            buttons: 0,
            grab: Grab::None,
            pointer_win: None,
            last_title_click: None,
            cursor: Some(CursorKind::Arrow),
            cursor_changed: true,
            snap: None,
            consumed: [0; 4],
            logo_alone: false,
            apps: cfg.apps,
            status: Status::default(),
            wall_offset: None,
            clock_face: ClockFace::Uptime(0),
            desktop: {
                let mut d = DesktopIcons::new();
                d.set_icon_size_mode(desktop_icon_size);
                d
            },
            desktop_menu: DesktopMenu::new(),
            desktop_confirm: DesktopConfirm::new(),
            color_icons: ColorIcons::default(),
            panel: {
                let mut p = Panel::new(screen, scale);
                p.place_mode(screen, scale, panel_compact);
                p
            },
            launcher: Launcher::new(),
            menu: Menu::new(),
            switcher: Switcher::new(),
            toasts: Toasts::new(),
            history: Vec::new(),
            center: Center::new(),
            net_flyout: NetworkFlyout::new(),
            net_tooltip: NetworkTooltip::new(),
            cal: CalendarFlyout::new(),
            cal_last_sec: 0,
            dnd: false,
            lock: LockScreen::new(),
            elevation: ElevationModal::new(),
            clipboard: String::new(),
            desktop_cut: false,
            now: 0,
            panel_was_hidden: false,
            damage: Region::new(),
            last_frame: None,
            events: VecDeque::new(),
            actions: VecDeque::new(),
            stats: Stats::default(),
        };
        e.launcher.place(e.panel.rect, scale);
        let apps = core::mem::take(&mut e.apps);
        e.launcher.filter(&apps);
        e.apps = apps;
        e.damage_all();
        e
    }

    // -----------------------------------------------------------------------------------------
    // Configuration

    /// Current compositor session state (`Login`, `Active`, or `Locked`).
    pub fn session_state(&self) -> crate::SessionState {
        self.lock.state
    }

    /// Transitions the compositor session state (`Login`, `Active`, or `Locked`).
    pub fn set_session_state(&mut self, state: crate::SessionState) {
        if self.lock.state != state {
            self.lock.state = state;
            self.lock.password.clear();
            self.lock.error.clear();
            self.lock.show_pw = false;
            self.lock.dirty = true;
            if state != crate::SessionState::Active {
                self.close_all_popups();
                self.elevation.close();
            }
            self.damage_all();
        }
    }

    /// Updates the list of user accounts shown on the login/lock screen and launcher footer.
    pub fn set_session_users(&mut self, users: Vec<crate::SessionUser>, active_user_id: u16) {
        self.lock.active_user_id = active_user_id;
        let sel = users.iter().position(|u| u.id == active_user_id).unwrap_or(0);
        self.lock.users = users;
        self.lock.selected = sel;
        self.lock.dirty = true;
        self.launcher.dirty = true;
        self.damage_all();
    }

    /// Marks a login or unlock attempt as successful and enters [`crate::SessionState::Active`].
    pub fn login_succeeded(&mut self, user_id: u16) {
        self.lock.active_user_id = user_id;
        if let Some(idx) = self.lock.users.iter().position(|u| u.id == user_id) {
            self.lock.selected = idx;
        }
        self.lock.state = crate::SessionState::Active;
        self.lock.password.clear();
        self.lock.error.clear();
        self.lock.show_pw = false;
        self.lock.dirty = true;
        self.launcher.dirty = true;
        self.damage_all();
    }

    /// Reports a failed login/unlock attempt on the login/lock card.
    pub fn login_failed(&mut self, msg: &str) {
        self.lock.error = String::from(msg);
        self.lock.password.clear();
        self.lock.dirty = true;
        self.damage_all();
    }

    /// Opens the Admin elevation modal (Propuesta D) over the active desktop.
    pub fn open_elevation(&mut self, req: crate::ElevationRequest) {
        self.close_all_popups();
        self.elevation.open(req, self.screen, self.look.s);
        self.damage_all();
    }

    /// Shows an error message inside the open Admin elevation modal.
    pub fn elevation_error(&mut self, msg: &str) {
        if self.elevation.open {
            self.elevation.error = String::from(msg);
            self.elevation.password.clear();
            self.elevation.dirty = true;
            self.damage.add(self.elevation.rect);
        }
    }

    /// Closes the Admin elevation modal.
    pub fn close_elevation(&mut self) {
        if self.elevation.open {
            let r = self.elevation.rect;
            self.elevation.close();
            self.damage.add(r);
        }
    }

    pub(crate) fn close_all_popups(&mut self) {
        self.close_launcher();
        self.close_menu();
        self.close_desktop_menu();
        self.close_desktop_confirm();
        self.close_center();
        self.close_net_flyout();
        self.close_cal();
        self.close_net_tooltip();
        self.close_switcher(false);
    }

    /// Screen size.
    pub fn screen_size(&self) -> Size {
        self.screen
    }

    /// The area windows maximize into (the screen minus the panel).
    pub fn work_area(&self) -> Rect {
        Rect::new(0, 0, self.screen.w, self.screen.h - self.look.panel_reserve_for(self.panel_compact))
    }

    /// Replaces the desktop background icons and damages their old/new rects.
    pub fn set_desktop_icons(&mut self, entries: Vec<crate::desktop::DesktopEntry>) {
        let dirty = self.desktop.set_items(entries, self.work_area(), self.look.s.percent() as i32);
        for r in dirty {
            self.damage.add(r);
        }
    }

    /// The UI scale.
    pub fn scale(&self) -> Scale {
        self.look.s
    }

    /// Changes the UI scale (lowered to the largest one allowed on this screen, see
    /// [`maxos_proto::scale_allowed`]): rebuilds the look, cursors and shell, keeps every
    /// normal window's logical size and relative position (re-fitting maximized, tiled and
    /// fullscreen ones), rescales size limits, configures every window and tells clients.
    pub fn set_scale(&mut self, scale: Scale) {
        let scale = Scale::new(maxos_proto::clamp_scale(res_of(self.screen), scale.percent())).unwrap_or(Scale::ONE);
        let old = self.look.s;
        if scale == old {
            return;
        }
        self.look = Look::new_with(self.fonts, self.look.dark, scale, self.accent);
        self.corner_r = self.look.radius - self.look.line;
        self.corner = corner_mask(self.corner_r);
        self.glyphs = GlyphCache::new(glyph_budget(scale));
        self.icons = IconCache::new();
        self.shadows = ShadowCache::new(6);
        self.cursors = CursorSet::new(cursor_px(self.cursor_base, scale));
        self.cursor_changed = true;
        self.panel.place_mode(self.screen, scale, self.panel_compact);
        self.launcher.place(self.panel.rect, scale);
        self.launcher.dirty = true;
        self.menu.open = false;
        self.menu.dirty = true;
        self.desktop_menu.open = false;
        self.desktop_menu.dirty = true;
        self.desktop_confirm.open = false;
        self.desktop_confirm.dirty = true;
        self.center.open = false;
        self.center.dirty = true;
        self.net_flyout.open = false;
        self.net_flyout.dirty = true;
        self.net_tooltip.open = false;
        self.net_tooltip.dirty = true;
        self.cal.open = false;
        self.cal.dirty = true;
        self.switcher.open = false;
        self.toasts.layout(self.panel.rect, scale);
        for t in &mut self.toasts.visible {
            t.dirty = true;
        }
        self.snap = None;
        let (o, n) = (old.percent() as i64, scale.percent() as i64);
        let k = |v: i32| ((v as i64 * n + o / 2) / o) as i32;
        for i in 0..self.wins.len() {
            let look = self.look;
            let w = &mut self.wins[i];
            w.reach = look.reach;
            w.title_dirty = true;
            w.snap_dirty = true;
            w.geo = None;
            w.min = Size::new(k(w.min.w), k(w.min.h));
            w.max = Size::new(if w.max.w > 0 { k(w.max.w) } else { 0 }, if w.max.h > 0 { k(w.max.h) } else { 0 });
            // The normal frame: same logical content size, same relative centre.
            let d = crate::window::decor_for(crate::Mode::Normal, &look);
            let rescale = |f: Rect, old_d: crate::window::Decor| -> Rect {
                let c = crate::window::content_of(f, old_d);
                let size = crate::window::frame_for(Size::new(k(c.w).max(1), k(c.h).max(1)), d);
                // The screen is unchanged: keeping the centre keeps the relative position.
                let (cx, cy) = (f.x + f.w / 2, f.y + f.h / 2);
                Rect::new(cx - size.w / 2, cy - size.h / 2, size.w, size.h)
            };
            let old_look_d = crate::window::Decor { title: old.px(crate::look::TITLE_H), border: old.line(), radius: old.px(crate::look::RADIUS) };
            w.restore = rescale(w.restore, old_look_d);
            if w.mode == crate::Mode::Normal {
                w.frame = rescale(w.frame, old_look_d);
            }
        }
        for i in 0..self.wins.len() {
            let (mode, id) = (self.wins[i].mode, self.wins[i].id);
            let f = if mode == crate::Mode::Normal { self.fit(self.wins[i].frame) } else { self.mode_frame(id, mode) };
            self.wins[i].frame = f;
            let r = self.fit(self.wins[i].restore);
            self.wins[i].restore = r;
            self.configure(i, true);
        }
        self.relayout_panel();
        self.desktop.relayout(self.work_area(), self.look.s.percent() as i32);
        self.damage_all();
        self.refresh_pointer();
        self.broadcast_settings();
    }

    /// A frame moved fully inside the work area when it fits (else constrained as by a drag),
    /// with its content shrunk to fit if needed.
    pub(crate) fn fit(&self, f: Rect) -> Rect {
        let work = self.work_area();
        let w = f.w.min(work.w).max(1);
        let h = f.h.min(work.h).max(1);
        let x = f.x.clamp(work.x, (work.right() - w).max(work.x));
        let y = f.y.clamp(work.y, (work.bottom() - h).max(work.y));
        Rect::new(x, y, w, h)
    }

    /// The host switched the display after [`HostAction::SetResolution`] (or tried to):
    /// `size` is the mode it is in now. A real change re-lays out the desktop
    /// ([`Engine::resize_screen`]), lowers the scale if it is no longer allowed and emits
    /// [`HostAction::SettingChanged`] for what changed; either way clients get the current
    /// settings (so a failed switch shows the old mode again).
    pub fn resolution_changed(&mut self, size: Size) {
        let before = (self.screen, self.look.s);
        self.resize_screen(size);
        if self.screen != before.0 {
            let r = res_of(self.screen);
            self.actions.push_back(HostAction::SettingChanged { setting: maxos_proto::Setting::Resolution { w: r.width, h: r.height } });
        }
        if self.look.s != before.1 {
            self.actions.push_back(HostAction::SettingChanged { setting: maxos_proto::Setting::Scale(self.look.s.percent()) });
        }
        self.broadcast_settings();
    }

    /// Changes the screen size (mode change): re-renders the wallpaper, re-fits maximized,
    /// tiled and fullscreen windows, keeps the others reachable, repaints everything.
    pub fn resize_screen(&mut self, size: Size) {
        let size = Size::new(size.w.clamp(64, maxos_gfx::MAX_DIM), size.h.clamp(64, maxos_gfx::MAX_DIM));
        if size == self.screen {
            return;
        }
        self.screen = size;
        self.wallpaper = wallpaper_style(size, self.look.dark, self.wallpaper_style);
        let s = Scale::new(maxos_proto::clamp_scale(res_of(size), self.look.s.percent())).unwrap_or(Scale::ONE);
        if s != self.look.s {
            // The new screen is too small for the scale: lower it first (it re-lays out).
            self.set_scale(s);
        }
        self.panel.place_mode(size, self.look.s, self.panel_compact);
        self.launcher.place(self.panel.rect, self.look.s);
        self.launcher.dirty = true;
        self.menu.open = false;
        self.desktop_menu.open = false;
        self.desktop_confirm.open = false;
        self.center.open = false;
        self.net_flyout.open = false;
        self.net_tooltip.open = false;
        self.cal.open = false;
        self.switcher.open = false;
        self.toasts.layout(self.panel.rect, self.look.s);
        for i in 0..self.wins.len() {
            let mode = self.wins[i].mode;
            let id = self.wins[i].id;
            if mode != crate::Mode::Normal {
                let f = self.mode_frame(id, mode);
                self.wins[i].frame = f;
                self.wins[i].geo = None;
                self.wins[i].title_dirty = true;
            } else {
                let f = self.constrain(self.wins[i].frame);
                self.wins[i].frame = f;
            }
            self.configure(i, false);
        }
        self.relayout_panel();
        self.pointer = Point::new(self.pointer.x.min(size.w - 1), self.pointer.y.min(size.h - 1));
        self.desktop.relayout(self.work_area(), self.look.s.percent() as i32);
        self.damage_all();
        self.broadcast_settings();
    }

    /// True if the dark theme is active.
    pub fn dark(&self) -> bool {
        self.look.dark
    }

    /// Switches between the light and dark theme (repaints everything and tells clients).
    pub fn set_dark(&mut self, dark: bool) {
        if dark == self.look.dark {
            return;
        }
        self.look = Look::new_with(self.fonts, dark, self.look.s, self.accent);
        self.wallpaper = wallpaper_style(self.screen, dark, self.wallpaper_style);
        for w in &mut self.wins {
            w.title_dirty = true;
            w.snap_dirty = true;
        }
        self.panel.dirty = true;
        self.launcher.dirty = true;
        self.menu.dirty = true;
        self.center.dirty = true;
        self.net_flyout.dirty = true;
        self.net_tooltip.dirty = true;
        self.cal.dirty = true;
        self.switcher.dirty = true;
        let ids: Vec<ClientId> = self.clients.iter().filter(|c| c.greeted).map(|c| c.id).collect();
        for c in ids {
            self.send(c, Event::ThemeChanged { dark });
        }
        self.damage_all();
        self.broadcast_settings();
    }

    /// The active keyboard layout.
    pub fn layout(&self) -> Layout {
        self.kbd.layout()
    }

    /// Changes the keyboard layout.
    pub fn set_layout(&mut self, l: Layout) {
        if l != self.kbd.layout() {
            self.kbd.set_layout(l);
            self.dirty_panel();
            self.menu.dirty = true;
            if self.menu.open {
                self.damage.add(self.menu.rect);
            }
            self.broadcast_settings();
        }
    }

    /// Turns animations off (`true`) or on.
    pub fn set_reduce_motion(&mut self, on: bool) {
        if on == self.reduce_motion {
            return;
        }
        self.reduce_motion = on;
        self.menu.dirty = true;
        if self.menu.open {
            self.damage.add(self.menu.rect);
        }
        self.broadcast_settings();
    }

    /// True if animations are off.
    pub fn reduce_motion(&self) -> bool {
        self.reduce_motion
    }

    /// The time zone (minutes east of UTC) the host's wall clock is shifted by.
    pub fn timezone(&self) -> i32 {
        self.tz_minutes
    }

    /// Changes the time zone (clamped to ±24 h). The wall clock given to
    /// [`Engine::set_wall_clock`] is assumed to be shifted by the old zone: it is re-shifted
    /// at once (the panel clock updates now), and the host must shift later wall clock
    /// samples by [`Engine::timezone`].
    pub fn set_timezone(&mut self, minutes: i32) {
        let m = minutes.clamp(-24 * 60, 24 * 60);
        if m == self.tz_minutes {
            return;
        }
        if let Some(off) = self.wall_offset.as_mut() {
            *off += (m - self.tz_minutes) as i64 * 60_000;
        }
        self.tz_minutes = m;
        self.update_clock(self.now);
        self.broadcast_settings();
    }

    /// True if the panel clock shows 24-hour time.
    pub fn clock_24h(&self) -> bool {
        self.clock_24h
    }

    /// Sets the desktop wallpaper preset (`0`: MaxOS, `1`: Waves, `2`: Aurora, `3`: Minimal).
    pub fn set_wallpaper(&mut self, style: u8) {
        let style = style.min(3);
        if self.wallpaper_style == style {
            return;
        }
        self.wallpaper_style = style;
        self.wallpaper = wallpaper_style(self.screen, self.look.dark, style);
        self.damage_all();
        self.broadcast_settings();
    }

    /// Sets the UI accent colour preset (`0`: Mint, `1`: Blue, `2`: Violet, `3`: Amber, `4`: Coral).
    pub fn set_accent(&mut self, accent: u8) {
        let accent = accent.min(4);
        if self.accent == accent {
            return;
        }
        self.accent = accent;
        self.look = Look::new_with(self.fonts, self.look.dark, self.look.s, accent);
        for w in &mut self.wins {
            w.title_dirty = true;
        }
        self.panel.dirty = true;
        self.menu.dirty = true;
        self.launcher.dirty = true;
        self.center.dirty = true;
        self.desktop_menu.dirty = true;
        self.desktop_confirm.dirty = true;
        for t in &mut self.toasts.visible {
            t.dirty = true;
        }
        self.damage_all();
        self.broadcast_settings();
    }

    /// Sets the desktop icon grid size (`0`: Small, `1`: Medium, `2`: Large).
    pub fn set_desktop_icon_size(&mut self, mode: u8) {
        let mode = mode.min(2);
        if self.desktop_icon_size == mode {
            return;
        }
        self.desktop_icon_size = mode;
        self.desktop.set_icon_size_mode(mode);
        self.damage_all();
        self.broadcast_settings();
    }

    /// Toggles compact taskbar mode (`true`: 40 px, `false`: 48 px).
    pub fn set_panel_compact(&mut self, compact: bool) {
        if self.panel_compact == compact {
            return;
        }
        self.panel_compact = compact;
        self.panel.place_mode(self.screen, self.look.s, compact);
        self.launcher.place(self.panel.rect, self.look.s);
        self.toasts.layout(self.panel.rect, self.look.s);
        for i in 0..self.wins.len() {
            let mode = self.wins[i].mode;
            let id = self.wins[i].id;
            if mode != crate::Mode::Normal {
                let f = self.mode_frame(id, mode);
                self.wins[i].frame = f;
                self.wins[i].geo = None;
                self.wins[i].title_dirty = true;
            } else {
                let f = self.constrain(self.wins[i].frame);
                self.wins[i].frame = f;
            }
            self.configure(i, false);
        }
        self.relayout_panel();
        self.desktop.relayout(self.work_area(), self.look.s.percent() as i32);
        self.damage_all();
        self.broadcast_settings();
    }

    /// 24-hour (`true`) or 12-hour panel clock.
    pub fn set_clock_24h(&mut self, on: bool) {
        if on == self.clock_24h {
            return;
        }
        self.clock_24h = on;
        self.update_clock(self.now);
        self.broadcast_settings();
    }

    /// The interface language.
    pub fn language(&self) -> maxos_i18n::Lang {
        self.language
    }

    /// Sets the interface language and tells the subscribed clients.
    pub fn set_language(&mut self, l: maxos_i18n::Lang) {
        if l == self.language {
            return;
        }
        self.language = l;
        maxos_i18n::set(l);
        self.panel.dirty = true;
        self.launcher.dirty = true;
        self.menu.dirty = true;
        self.desktop_menu.dirty = true;
        self.desktop_confirm.dirty = true;
        self.center.dirty = true;
        self.switcher.dirty = true;
        self.damage_all();
        self.broadcast_settings();
    }

    /// The current desktop settings.
    pub fn settings(&self) -> maxos_proto::Settings {
        maxos_proto::Settings {
            dark: self.look.dark,
            layout: String::from(self.kbd.layout().code()),
            tz_minutes: self.tz_minutes,
            reduce_motion: self.reduce_motion,
            clock_24h: self.clock_24h,
            scale: self.look.s.percent(),
            resolution: res_of(self.screen),
            boot_resolution: res_of(self.boot_screen),
            fixed_resolution: self.fixed_resolution,
            language: String::from(self.language.code()),
            wallpaper: self.wallpaper_style,
            accent: self.accent,
            desktop_icon_size: self.desktop_icon_size,
            panel_compact: self.panel_compact,
        }
    }

    /// Validates and applies a setting as a change made by the user (or a client): returns
    /// false (nothing changed) for an invalid value. A real change emits
    /// [`HostAction::SettingChanged`] for the host to persist.
    pub fn change_setting(&mut self, s: maxos_proto::Setting) -> bool {
        use maxos_proto::Setting;
        let changed = match &s {
            Setting::Dark(v) => {
                let c = *v != self.look.dark;
                self.set_dark(*v);
                c
            }
            Setting::Layout(name) => {
                let Some(l) = Layout::from_code(name) else { return false };
                let c = l != self.kbd.layout();
                self.set_layout(l);
                c
            }
            Setting::TzMinutes(m) => {
                if !(maxos_proto::TZ_MIN_MINUTES..=maxos_proto::TZ_MAX_MINUTES).contains(m) {
                    return false;
                }
                let c = *m != self.tz_minutes;
                self.set_timezone(*m);
                c
            }
            Setting::ReduceMotion(v) => {
                let c = *v != self.reduce_motion;
                self.set_reduce_motion(*v);
                c
            }
            Setting::Clock24h(v) => {
                let c = *v != self.clock_24h;
                self.set_clock_24h(*v);
                c
            }
            Setting::Language(name) => {
                let Some(l) = maxos_i18n::Lang::from_code(name) else { return false };
                let c = l != self.language;
                self.set_language(l);
                c
            }
            Setting::Scale(v) => {
                let Some(k) = Scale::new(*v).filter(|_| maxos_proto::scale_allowed(res_of(self.screen), *v)) else { return false };
                let c = k != self.look.s;
                self.set_scale(k);
                c
            }
            Setting::Resolution { w, h } => {
                let r = maxos_proto::Resolution::new(*w, *h);
                if !maxos_proto::resolution_allowed(r, res_of(self.screen), res_of(self.boot_screen)) {
                    return false;
                }
                if self.fixed_resolution && r != res_of(self.screen) {
                    return false;
                }
                if r != res_of(self.screen) {
                    // Applied by the host; persisted by `resolution_changed` once it worked.
                    self.actions.push_back(HostAction::SetResolution { width: *w as u32, height: *h as u32 });
                }
                return true;
            }
            Setting::Wallpaper(v) => {
                if *v > 3 {
                    return false;
                }
                let c = *v != self.wallpaper_style;
                self.set_wallpaper(*v);
                c
            }
            Setting::Accent(v) => {
                if *v > 4 {
                    return false;
                }
                let c = *v != self.accent;
                self.set_accent(*v);
                c
            }
            Setting::DesktopIconSize(v) => {
                if *v > 2 {
                    return false;
                }
                let c = *v != self.desktop_icon_size;
                self.set_desktop_icon_size(*v);
                c
            }
            Setting::PanelCompact(v) => {
                let c = *v != self.panel_compact;
                self.set_panel_compact(*v);
                c
            }
        };
        if changed {
            // Normalized (e.g. "AZERTY" → "fr") so the host persists the canonical value.
            let setting = match s {
                Setting::Layout(_) => Setting::Layout(String::from(self.kbd.layout().code())),
                Setting::Language(_) => Setting::Language(String::from(self.language.code())),
                other => other,
            };
            self.actions.push_back(HostAction::SettingChanged { setting });
        }
        true
    }

    /// Sends the current settings to every subscribed client.
    pub(crate) fn broadcast_settings(&mut self) {
        if !self.clients.iter().any(|c| c.settings_sub > 0) {
            return;
        }
        let settings = self.settings();
        let ids: Vec<ClientId> = self.clients.iter().filter(|c| c.settings_sub > 0).map(|c| c.id).collect();
        for c in ids {
            self.send_settings(c, settings.clone());
        }
    }

    /// Sends `settings` in the event the client subscribed with.
    pub(crate) fn send_settings(&mut self, client: ClientId, settings: maxos_proto::Settings) {
        let full = self.clients.iter().any(|c| c.id == client && c.settings_sub >= 2);
        let ev = if full {
            Event::FullSettings { settings }
        } else {
            // Exactly what a version-1 client decodes: the newer fields at their defaults.
            let d = maxos_proto::Settings::default();
            Event::Settings { settings: maxos_proto::Settings { scale: d.scale, resolution: d.resolution, boot_resolution: d.boot_resolution, ..settings } }
        };
        self.send(client, ev);
    }

    /// Replaces the launcher's app list.
    pub fn set_apps(&mut self, apps: Vec<AppEntry>) {
        self.apps = apps;
        self.launcher.filter(&self.apps);
        if self.launcher.open {
            self.damage.add(self.launcher.rect);
        }
    }

    /// Updates the panel's CPU / memory indicators (repaints only if a gauge visibly moves).
    pub fn set_status(&mut self, s: Status) {
        let old = self.status;
        self.status = s;
        let pct = |u: u64, t: u64| u.min(t).saturating_mul(100).checked_div(t).unwrap_or(0);
        if old.cpu != s.cpu || pct(old.mem_used, old.mem_total) != pct(s.mem_used, s.mem_total) {
            self.dirty_panel_item(crate::shell::PanelHit::Status);
        }
        if old.battery.is_some() != s.battery.is_some() {
            // The item appears/vanishes: panel geometry shifts, relayout tasks.
            self.panel.battery = s.battery.is_some();
            self.relayout_panel();
        } else if old.battery != s.battery {
            self.dirty_panel_item(crate::shell::PanelHit::Battery);
        }
        if old.network != s.network {
            self.dirty_panel_item(crate::shell::PanelHit::Network);
            if self.net_flyout.open {
                let old_nf = self.net_flyout.rect;
                self.net_flyout.place(self.panel.rect, self.screen, self.look.s, &self.status.network);
                self.net_flyout.dirty = true;
                self.damage.add(old_nf.outset(self.overlay_reach()));
                self.damage.add(self.net_flyout.rect.outset(self.overlay_reach()));
            }
            if self.net_tooltip.open {
                self.sync_net_tooltip();
            }
        }
    }

    /// Sets the wall clock: `unix_ms` is the Unix time (ms, already shifted to the local time
    /// zone) at monotonic time `now`. `None` (the default, e.g. no RTC yet) makes the clock
    /// show uptime.
    pub fn set_wall_clock(&mut self, now: u64, unix_ms: Option<i64>) {
        self.wall_offset = unix_ms.map(|u| u - now as i64);
        self.update_clock(now);
    }

    /// Shows a notification toast above the panel's right edge (max 3 visible, the rest
    /// queue; normal ones expire after their timeout, critical ones stay until closed).
    /// Returns the toast id. Internal API for system notices; apps go through
    /// `Request::Notify` (see `notify_client`).
    pub fn push_notification(&mut self, n: Notification) -> u64 {
        let lines = wrap_body(&self.look, &n.body);
        let critical = n.urgency == Urgency::Critical;
        if self.dnd && !critical {
            // Suppressed toast: history only, badge counts it.
            let id = self.alloc_notif_id();
            self.record_history(id, n.icon, &n.app, &n.title, lines, critical, None);
            return id;
        }
        let t = Toast {
            id: 0,
            icon: n.icon,
            app: n.app.clone(),
            title: n.title.clone(),
            lines: lines.clone(),
            critical,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
            dirty: true,
            hover: false,
            anim_in: None,
            closing: None,
            expires: None,
            timeout_ms: n.timeout_ms as u64,
            owner: None,
        };
        let now = self.now;
        let id = self.toasts.push(t, now);
        self.record_history(id, n.icon, &n.app, &n.title, lines, critical, None);
        self.layout_toasts();
        id
    }

    fn alloc_notif_id(&mut self) -> u64 {
        let id = self.toasts.next_id;
        self.toasts.next_id += 1;
        id
    }

    /// Records (or refreshes, for a repeated owner id) a history entry and
    /// updates the bell badge / open center.
    fn record_history(&mut self, id: u64, icon: maxos_ui::Icon, app: &str, title: &str, lines: Vec<String>, critical: bool, owner: Option<(ClientId, u32)>) {
        let wall_min = self.wall_offset.map(|off| (self.now as i64 + off).div_euclid(60_000));
        if let Some(e) = self.history.iter_mut().find(|e| e.id == id) {
            e.icon = icon;
            e.app = String::from(app);
            e.title = String::from(title);
            e.lines = lines;
            e.critical = critical;
            e.read = self.center.open;
            e.at_ms = self.now;
            e.wall_min = wall_min;
        } else {
            self.history.insert(
                0,
                NotifEntry {
                    id,
                    at_ms: self.now,
                    wall_min,
                    icon,
                    app: String::from(app),
                    title: String::from(title),
                    lines,
                    critical,
                    read: self.center.open,
                    owner,
                },
            );
            self.history.truncate(HISTORY_MAX);
        }
        self.dirty_panel_item(crate::shell::PanelHit::Bell);
        if self.center.open {
            let old = self.center.rect;
            self.center.place(self.panel.rect, self.screen, self.look.s, self.history.len());
            self.damage.add(old.outset(self.overlay_reach()));
            self.damage.add(self.center.rect.outset(self.overlay_reach()));
        }
    }

    /// Unread notifications (the bell badge).
    pub fn unread_notifications(&self) -> usize {
        self.history.iter().filter(|e| !e.read).count()
    }

    /// History size (tests/host).
    pub fn notification_history_len(&self) -> usize {
        self.history.len()
    }

    /// Do-not-disturb state.
    pub fn do_not_disturb(&self) -> bool {
        self.dnd
    }

    /// Sets do-not-disturb (the center's toggle does the same).
    pub fn set_do_not_disturb(&mut self, on: bool) {
        if on != self.dnd {
            self.toggle_dnd();
        }
    }

    /// Is the notification center open?
    pub fn center_open(&self) -> bool {
        self.center.open
    }

    pub(crate) fn open_center(&mut self) {
        self.close_menu();
        self.close_launcher();
        self.dismiss_all_toasts();
        self.center.open = true;
        self.center.hover = None;
        self.center.scroll = 0;
        // Opening the center marks everything read (badge clears at once).
        for e in &mut self.history {
            e.read = true;
        }
        self.center.place(self.panel.rect, self.screen, self.look.s, self.history.len());
        self.damage.add(self.center.rect.outset(self.overlay_reach()));
        self.dirty_panel();
        self.refresh_pointer();
    }

    /// Opening the center dismisses every toast at once (author's call): the
    /// user is looking at the center, so visible toasts — critical ones too —
    /// vanish immediately instead of lingering beside it, and the queue is
    /// dropped without ever showing. They stay in the history (already
    /// recorded on arrival). Owners get one `NotificationClosed` with
    /// `NOTIF_DISMISSED` each; a toast already in its exit animation was
    /// reported when it started closing, so it is not reported twice.
    fn dismiss_all_toasts(&mut self) {
        if self.toasts.visible.is_empty() && self.toasts.queue.is_empty() {
            return;
        }
        // Damage the stack's area before clearing so it repaints away.
        self.damage_toasts();
        let mut owners: Vec<(ClientId, u32)> = Vec::new();
        for t in self.toasts.visible.drain(..) {
            if t.closing.is_none()
                && let Some(owner) = t.owner
            {
                owners.push(owner);
            }
        }
        for t in self.toasts.queue.drain(..) {
            if let Some(owner) = t.owner {
                owners.push(owner);
            }
        }
        for (client, nid) in owners {
            if nid != 0 && self.clients.iter().any(|c| c.id == client && c.notified) {
                self.send(
                    client,
                    maxos_proto::Event::NotificationClosed { id: nid, reason: maxos_proto::NOTIF_DISMISSED },
                );
            }
        }
    }

    pub(crate) fn close_center(&mut self) {
        if self.center.open {
            self.center.open = false;
            self.damage.add(self.center.rect.outset(self.overlay_reach()));
            self.dirty_panel();
        }
    }

    pub(crate) fn toggle_net_flyout(&mut self) {
        if self.net_flyout.open {
            self.close_net_flyout();
            return;
        }
        self.close_launcher();
        self.close_menu();
        self.close_center();
        self.close_cal();
        self.close_desktop_menu();
        self.close_net_tooltip();
        self.net_flyout.open = true;
        self.net_flyout.hover = None;
        self.net_flyout.pressed = None;
        self.net_flyout.sync_default_tab(&self.status.network);
        self.net_flyout.dirty = true;
        self.net_flyout.place(self.panel.rect, self.screen, self.look.s, &self.status.network);
        self.damage.add(self.net_flyout.rect.outset(self.overlay_reach()));
        self.dirty_panel_item(crate::shell::PanelHit::Network);
    }

    pub(crate) fn switch_net_tab(&mut self, tab: NetworkTab) {
        if self.net_flyout.tab == tab {
            return;
        }
        let old = self.net_flyout.rect;
        self.net_flyout.tab = tab;
        self.net_flyout.dirty = true;
        self.net_flyout.place(self.panel.rect, self.screen, self.look.s, &self.status.network);
        self.damage.add(old.outset(self.overlay_reach()));
        self.damage.add(self.net_flyout.rect.outset(self.overlay_reach()));
    }

    pub(crate) fn close_net_flyout(&mut self) {
        if self.net_flyout.open {
            self.net_flyout.open = false;
            self.net_flyout.hover = None;
            self.net_flyout.pressed = None;
            self.damage.add(self.net_flyout.rect.outset(self.overlay_reach()));
            self.dirty_panel_item(crate::shell::PanelHit::Network);
        }
    }

    pub(crate) fn sync_net_tooltip(&mut self) {
        use crate::shell::{battery_tooltip_lines, network_tooltip_lines, status_tooltip_lines, PanelHit};
        let blocked = self.net_flyout.open
            || self.cal.open
            || self.center.open
            || self.menu.open
            || self.launcher_active()
            || self.panel_hidden();
        let target = if blocked {
            None
        } else {
            match self.panel.hover {
                Some(PanelHit::Launcher) => Some((
                    PanelHit::Launcher,
                    self.panel.launcher_btn(),
                    alloc::string::String::from(maxos_i18n::tr("Start")),
                    alloc::string::String::from(maxos_i18n::tr("Open app launcher")),
                )),
                Some(PanelHit::Task(id)) => self.panel.tasks.iter().find(|(i, _)| *i == id).and_then(|(_, r)| {
                    let w = self.wins.iter().find(|w| w.id == id)?;
                    let title = if w.title.trim().is_empty() {
                        alloc::string::String::from(maxos_i18n::tr("Window"))
                    } else {
                        w.title.clone()
                    };
                    let sub = if w.minimized {
                        maxos_i18n::tr("Click to restore")
                    } else if self.focus == Some(id) {
                        maxos_i18n::tr("Click to minimize")
                    } else {
                        maxos_i18n::tr("Click to focus")
                    };
                    Some((PanelHit::Task(id), *r, title, alloc::string::String::from(sub)))
                }),
                Some(PanelHit::Network) => {
                    let (l1, l2) = network_tooltip_lines(&self.status.network);
                    Some((PanelHit::Network, self.panel.network_rect(), l1, l2))
                }
                Some(PanelHit::Battery) => self.status.battery.and_then(|bat| {
                    let br = self.panel.battery_rect()?;
                    let (l1, l2) = battery_tooltip_lines(&bat);
                    Some((PanelHit::Battery, br, l1, l2))
                }),
                Some(PanelHit::Status) => {
                    let (l1, l2) = status_tooltip_lines(&self.status);
                    Some((PanelHit::Status, self.panel.status_rect(), l1, l2))
                }
                Some(PanelHit::Layout) => Some((
                    PanelHit::Layout,
                    self.panel.layout_rect(),
                    alloc::format!("{}: {}", maxos_i18n::tr("Keyboard"), self.layout().short_name()),
                    alloc::string::String::from(maxos_i18n::tr("Click to switch layout")),
                )),
                Some(PanelHit::Clock) => Some((
                    PanelHit::Clock,
                    self.panel.clock_rect(),
                    alloc::string::String::from(maxos_i18n::tr("Date & time")),
                    alloc::string::String::from(maxos_i18n::tr("Click to open calendar")),
                )),
                Some(PanelHit::Bell) => Some((
                    PanelHit::Bell,
                    self.panel.bell_rect(),
                    alloc::string::String::from(maxos_i18n::tr("Notifications")),
                    if self.dnd {
                        alloc::string::String::from(maxos_i18n::tr("Do not disturb"))
                    } else {
                        alloc::string::String::from(maxos_i18n::tr("Open notification center"))
                    },
                )),
                Some(PanelHit::Power) => Some((
                    PanelHit::Power,
                    self.panel.power_btn(),
                    alloc::string::String::from(maxos_i18n::tr("Power")),
                    alloc::string::String::from(maxos_i18n::tr("Sleep, restart or shut down")),
                )),
                _ => None,
            }
        };
        if let Some((hit, anchor_r, l1, l2)) = target {
            let was_open = self.net_tooltip.open;
            let hit_changed = self.net_tooltip.hit != hit;
            let old = self.net_tooltip.rect;
            self.net_tooltip.open = true;
            self.net_tooltip.hit = hit;
            self.net_tooltip.place_lines(
                self.panel.rect,
                anchor_r,
                self.screen,
                self.look.s,
                &l1,
                &l2,
                &self.look,
            );
            if !was_open || hit_changed || old != self.net_tooltip.rect || self.net_tooltip.dirty {
                if was_open && !old.is_empty() {
                    self.damage.add(old.outset(self.overlay_reach()));
                }
                self.net_tooltip.dirty = true;
                self.damage.add(self.net_tooltip.rect.outset(self.overlay_reach()));
            }
        } else {
            self.close_net_tooltip();
        }
    }

    /// Queues a protocol event for a specific client (used by host-handled requests).
    pub fn push_client_event(&mut self, client: ClientId, event: maxos_proto::Event) {
        self.events.push_back((client, event));
    }

    /// Returns true when the calendar flyout is open.
    pub fn cal_open(&self) -> bool {
        self.cal.open
    }

    pub(crate) fn local_secs(&self) -> Option<i64> {
        self.wall_offset.map(|off| (self.now as i64 + off).div_euclid(1000))
    }

    pub(crate) fn toggle_cal(&mut self) {
        if self.cal.open {
            self.close_cal();
            return;
        }
        self.close_launcher();
        self.close_menu();
        self.close_center();
        self.close_net_flyout();
        self.close_desktop_menu();
        self.close_net_tooltip();
        self.cal.open = true;
        self.cal.hover = None;
        self.cal.pressed = None;
        self.cal.jump_to_today(self.local_secs());
        self.cal.dirty = true;
        self.cal.place(self.panel.rect, self.screen, self.look.s);
        self.cal_last_sec = self.now / 1000;
        self.damage.add(self.cal.rect.outset(self.overlay_reach()));
        self.dirty_panel_item(crate::shell::PanelHit::Clock);
        if self.lock.state != crate::SessionState::Active {
            self.lock.dirty = true;
            self.damage_all();
        }
    }

    pub(crate) fn close_cal(&mut self) {
        if self.cal.open {
            self.cal.open = false;
            self.cal.hover = None;
            self.cal.pressed = None;
            self.damage.add(self.cal.rect.outset(self.overlay_reach()));
            self.dirty_panel_item(crate::shell::PanelHit::Clock);
        }
    }

    pub(crate) fn close_net_tooltip(&mut self) {
        if self.net_tooltip.open {
            self.net_tooltip.open = false;
            self.damage.add(self.net_tooltip.rect.outset(self.overlay_reach()));
        }
    }

    pub(crate) fn clear_history(&mut self) {
        self.history.clear();
        self.center.scroll = 0;
        let old = self.center.rect;
        self.center.place(self.panel.rect, self.screen, self.look.s, 0);
        self.damage.add(old.outset(self.overlay_reach()));
        self.damage.add(self.center.rect.outset(self.overlay_reach()));
        self.dirty_panel_item(crate::shell::PanelHit::Bell);
    }

    pub(crate) fn toggle_dnd(&mut self) {
        self.dnd = !self.dnd;
        self.center.dirty = true;
        if self.center.open {
            self.damage.add(self.center.rect.outset(self.overlay_reach()));
        }
        self.dirty_panel_item(crate::shell::PanelHit::Bell);
    }

    /// Center entry clicked: mark read, focus the owner's window if it is
    /// still alive, and close the center so the app is visible.
    pub(crate) fn activate_history(&mut self, id: u64) {
        let owner = self.history.iter_mut().find(|e| e.id == id).map(|e| {
            e.read = true;
            e.owner
        });
        self.close_center();
        if let Some(Some((client, _))) = owner
            && let Some(wid) = self
                .wins
                .iter()
                .rev()
                .find(|w| w.client == client && !w.dying && w.mapped)
                .map(|w| w.id)
        {
            self.activate(wid);
        }
    }

    /// Closes a toast by id (exit animation, then removal; a queued one just drops).
    /// Silent: no `NotificationClosed` event (host-initiated).
    pub fn close_notification(&mut self, id: u64) {
        self.close_toast(id, None);
    }

    /// Closes a toast, reporting `reason` to its owner when given (protocol toasts
    /// with a non-zero client id whose client opted in by sending `Notify`).
    pub(crate) fn close_toast(&mut self, id: u64, reason: Option<u8>) {
        let mut report = None;
        self.toasts.queue.retain(|t| {
            if t.id == id {
                report = t.owner;
                false
            } else {
                true
            }
        });
        let now = self.now;
        for t in &mut self.toasts.visible {
            if t.id == id && t.closing.is_none() {
                t.closing = Some(now);
                t.anim_in = None;
                report = t.owner;
            }
        }
        if let (Some(reason), Some((client, nid))) = (reason, report)
            && nid != 0
            && self.clients.iter().any(|c| c.id == client && c.notified)
        {
            self.send(client, maxos_proto::Event::NotificationClosed { id: nid, reason });
        }
        self.damage_toasts();
    }

    /// A client's `Notify`: icon/name come from its `Hello`. Repeating a non-zero
    /// `nid` updates that toast in place. At most 5 toasts (visible + queued) per
    /// client; extras are dropped silently.
    pub(crate) fn notify_client(&mut self, client: ClientId, nid: u32, n: Notification) {
        if let Some(c) = self.clients.iter_mut().find(|c| c.id == client) {
            c.notified = true;
        }
        let lines = wrap_body(&self.look, &n.body);
        // Update in place when the id repeats.
        if nid != 0 {
            let now = self.now;
            let mut updated = None;
            for t in self.toasts.visible.iter_mut().chain(self.toasts.queue.iter_mut()) {
                if t.owner == Some((client, nid)) {
                    let tid = t.id;
                    t.icon = n.icon;
                    t.app = n.app.clone();
                    t.title = n.title.clone();
                    t.lines = lines.clone();
                    t.critical = n.urgency == Urgency::Critical;
                    t.timeout_ms = n.timeout_ms as u64;
                    t.dirty = true;
                    if t.closing.take().is_some() {
                        t.anim_in = Some(now);
                    }
                    if t.rect.is_empty() {
                        t.expires = None; // queued: armed on promotion
                    } else if t.critical {
                        t.expires = None;
                    } else {
                        t.expires = Some(now + if t.timeout_ms == 0 { crate::shell::TOAST_MS } else { t.timeout_ms });
                    }
                    updated = Some((tid, t.critical));
                    break;
                }
            }
            if let Some((tid, critical)) = updated {
                self.record_history(tid, n.icon, &n.app, &n.title, lines, critical, Some((client, nid)));
                self.layout_toasts();
                return;
            }
            // No live toast (expired, or suppressed by do-not-disturb): refresh
            // the history entry in place instead of duplicating it.
            if let Some(eid) = self.history.iter().find(|e| e.owner == Some((client, nid))).map(|e| e.id) {
                let critical = n.urgency == Urgency::Critical;
                if self.dnd && !critical {
                    self.record_history(eid, n.icon, &n.app, &n.title, lines, critical, Some((client, nid)));
                    return;
                }
                // DND off / critical: fall through and show a fresh toast,
                // reusing the history entry id below via `reuse`.
                return self.notify_client_fresh(client, nid, n, lines, Some(eid));
            }
        }
        self.notify_client_fresh(client, nid, n, lines, None);
    }

    fn notify_client_fresh(&mut self, client: ClientId, nid: u32, n: Notification, lines: Vec<String>, reuse: Option<u64>) {
        let critical = n.urgency == Urgency::Critical;
        if self.dnd && !critical {
            let id = reuse.unwrap_or_else(|| self.alloc_notif_id());
            self.record_history(id, n.icon, &n.app, &n.title, lines, critical, Some((client, nid)));
            return;
        }
        let owned = self
            .toasts
            .visible
            .iter()
            .chain(self.toasts.queue.iter())
            .filter(|t| t.owner.is_some_and(|(c, _)| c == client))
            .count();
        if owned >= 5 {
            return;
        }
        let t = Toast {
            id: 0,
            icon: n.icon,
            app: n.app.clone(),
            title: n.title.clone(),
            lines: lines.clone(),
            critical,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
            dirty: true,
            hover: false,
            anim_in: None,
            closing: None,
            expires: None,
            timeout_ms: n.timeout_ms as u64,
            owner: Some((client, nid)),
        };
        let now = self.now;
        let id = self.toasts.push(t, now);
        // A reused history entry keeps its place; point it at the new toast id
        // by recording under the toast id and dropping the stale entry.
        if let Some(old) = reuse
            && old != id
        {
            self.history.retain(|e| e.id != old);
        }
        self.record_history(id, n.icon, &n.app, &n.title, lines, critical, Some((client, nid)));
        self.layout_toasts();
    }

    /// Withdraws a client's notification by its id (no event back: it asked).
    pub(crate) fn close_client_notification(&mut self, client: ClientId, nid: u32) {
        let id = self
            .toasts
            .visible
            .iter()
            .chain(self.toasts.queue.iter())
            .find(|t| t.owner == Some((client, nid)))
            .map(|t| t.id);
        if let Some(id) = id {
            self.close_toast(id, None);
        }
    }

    /// Toast body clicked: report activation and focus the owner's window.
    pub(crate) fn activate_toast(&mut self, id: u64) {
        let owner = self
            .toasts
            .visible
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.owner);
        self.close_toast(id, Some(maxos_proto::NOTIF_ACTIVATED));
        if let Some((client, _)) = owner
            && let Some(wid) = self
                .wins
                .iter()
                .rev()
                .find(|w| w.client == client && !w.dying && w.mapped)
                .map(|w| w.id)
        {
            self.activate(wid);
        }
    }

    /// Recomputes toast geometry and damages what moved.
    pub(crate) fn layout_toasts(&mut self) {
        let area = self.toasts.layout(self.panel.rect, self.look.s);
        if !area.is_empty() {
            self.damage.add(area.outset(self.overlay_reach()));
        }
        self.damage_toasts();
    }

    pub(crate) fn damage_toasts(&mut self) {
        let b = self.toasts.bounds();
        if !b.is_empty() {
            self.damage.add(b.outset(self.overlay_reach()));
        }
    }

    /// Number of visible + queued toasts (tests/host).
    pub fn notification_count(&self) -> usize {
        self.toasts.visible.len() + self.toasts.queue.len()
    }

    // -----------------------------------------------------------------------------------------
    // Time, frames

    /// When the engine next needs [`Engine::tick`] or a frame (absolute monotonic ms), or
    /// `None` when idle (nothing animates, no key repeats and the clock is off): the host may
    /// sleep until the next input or client message.
    pub fn next_deadline(&self) -> Option<u64> {
        let mut d: Option<u64> = None;
        let mut min = |t: u64| d = Some(d.map_or(t, |x: u64| x.min(t)));
        if self.wants_frame() {
            min(self.last_frame.map_or(self.now, |t| (t + self.frame_interval).max(self.now)));
        }
        if let Some(t) = self.kbd.next_repeat() {
            min(t);
        }
        if let Some(t) = self.toasts.next_expiry() {
            min(t);
        }
        if self.show_clock {
            let wall = self.now as i64 + self.wall_offset.unwrap_or(0);
            let next = 60_000 - wall.rem_euclid(60_000);
            min(self.now + next as u64);
        }
        d
    }

    /// Advances timers to `now` (key repeat, clock). Cheap; call it whenever a deadline passes
    /// (calling it more often is harmless).
    pub fn tick(&mut self, now: u64) {
        self.now = self.now.max(now);
        while let Some(ev) = self.kbd.repeat(self.now) {
            self.key_event(ev);
            if self.kbd.next_repeat().is_none_or(|t| t > self.now) {
                break;
            }
        }
        self.update_clock(self.now);
        if self.cal.open {
            let sec = self.now / 1000;
            if sec != self.cal_last_sec {
                self.cal_last_sec = sec;
                self.cal.dirty = true;
                self.damage.add(self.cal.rect.outset(self.overlay_reach()));
            }
        }
        // Expire toasts: start their exit animation (step_anims removes them) and
        // report NOTIF_EXPIRED to protocol owners.
        let now = self.now;
        let expired: Vec<u64> = self
            .toasts
            .visible
            .iter()
            .filter(|t| t.closing.is_none() && t.expires.is_some_and(|e| now >= e))
            .map(|t| t.id)
            .collect();
        for id in expired {
            self.close_toast(id, Some(maxos_proto::NOTIF_EXPIRED));
        }
    }

    fn update_clock(&mut self, now: u64) {
        let face = match self.wall_offset {
            Some(off) if !self.clock_24h => ClockFace::Wall12((now as i64 + off).div_euclid(60_000)),
            Some(off) => ClockFace::Wall((now as i64 + off).div_euclid(60_000)),
            None => ClockFace::Uptime((now / 60_000) as i64),
        };
        if face != self.clock_face {
            self.clock_face = face;
            if self.show_clock {
                self.dirty_panel_item(crate::shell::PanelHit::Clock);
            }
        }
    }

    pub(crate) fn anims_active(&self) -> bool {
        self.launcher.anim.is_some() || self.toasts.animating() || self.wins.iter().any(|w| w.anim.is_some() || w.geo.is_some())
    }

    /// True if a frame should be rendered (damage, animation or owed frame callbacks).
    pub fn wants_frame(&self) -> bool {
        !self.damage.is_empty() || self.anims_active() || self.wins.iter().any(|w| w.frame_cb)
    }

    /// True if a frame is wanted and the frame interval since the last one has passed.
    pub fn frame_due(&self, now: u64) -> bool {
        self.wants_frame() && self.last_frame.is_none_or(|t| now >= t + self.frame_interval)
    }

    /// Renders a frame into `target` (the framebuffer, `screen_size()` pixels): advances
    /// animations to `now`, composites only the damaged area and returns it (present exactly
    /// these rectangles). Sends [`Event::FrameDone`] to windows that committed since the last
    /// frame. Returns an empty region (touching no pixel) when nothing changed.
    pub fn render(&mut self, now: u64, target: &mut Canvas<'_>) -> Region {
        self.now = self.now.max(now);
        self.step_anims();
        let hidden = self.panel_hidden();
        if hidden != self.panel_was_hidden {
            self.panel_was_hidden = hidden;
            self.damage.add(self.panel.rect.outset(self.overlay_reach()));
            self.damage_toasts();
        }
        self.prepare();
        let mut damage = core::mem::take(&mut self.damage);
        damage.clip_to(&Rect::new(0, 0, self.screen.w, self.screen.h));
        self.compose(target, &damage);
        self.stats.frames += 1;
        self.stats.pixels += damage.area();
        let now = self.now;
        for i in 0..self.wins.len() {
            if self.wins[i].frame_cb {
                self.wins[i].frame_cb = false;
                let (c, id) = (self.wins[i].client, self.wins[i].cid);
                self.send(c, Event::FrameDone { window: id, time_ms: now });
            }
        }
        // Frames stay on the interval grid: one that is late by less than an interval counts
        // from when it was due, so host timer slack does not add up into a lower frame rate.
        let due = self.last_frame.map(|t| t + self.frame_interval);
        self.last_frame = Some(match due {
            Some(d) if now >= d && now < d + self.frame_interval => d,
            _ => now,
        });
        damage
    }

    /// Repaints the whole screen into `target` from the current state, re-rendering every
    /// cached element first, without any side effect on frame pacing or clients. Used to
    /// verify incremental rendering (the result must equal the incrementally maintained
    /// framebuffer) and for screenshots.
    pub fn render_full(&mut self, target: &mut Canvas<'_>) {
        for w in &mut self.wins {
            w.title_dirty = true;
            w.snap_dirty = true;
        }
        self.panel.dirty = true;
        self.launcher.dirty = true;
        self.menu.dirty = true;
        if self.switcher.open {
            self.switcher.dirty = true;
            self.switcher.thumbs_dirty = true;
        }
        self.prepare();
        let mut all = Region::new();
        all.add(Rect::new(0, 0, self.screen.w, self.screen.h));
        self.compose(target, &all);
    }

    /// Marks the whole screen for repainting (e.g. the framebuffer was lost).
    pub fn damage_all(&mut self) {
        self.damage.add(Rect::new(0, 0, self.screen.w, self.screen.h));
    }

    // -----------------------------------------------------------------------------------------
    // Outputs

    /// The next message for a client, if any. Drain until `None` after every batch of input
    /// and after `render`.
    pub fn next_event(&mut self) -> Option<(ClientId, Event)> {
        let (c, e) = self.events.pop_front()?;
        if let Some(cl) = self.clients.iter_mut().find(|x| x.id == c) {
            cl.queued = cl.queued.saturating_sub(1);
        }
        Some((c, e))
    }

    /// The next action for the host (launch an app, power off, release a buffer, ...).
    pub fn next_action(&mut self) -> Option<HostAction> {
        self.actions.pop_front()
    }

    /// The cursor image changed since the last call: `Some(Some(kind))` → show
    /// [`Engine::cursor_image`]`(kind)`, `Some(None)` → hide the cursor.
    pub fn take_cursor(&mut self) -> Option<Option<CursorKind>> {
        if !self.cursor_changed {
            return None;
        }
        self.cursor_changed = false;
        Some(self.cursor)
    }

    /// The current cursor image, if visible.
    pub fn cursor(&self) -> Option<CursorKind> {
        self.cursor
    }

    /// The rasterized image of a cursor kind.
    pub fn cursor_image(&self, kind: CursorKind) -> &CursorImage {
        self.cursors.get(kind)
    }

    /// The pointer position (screen pixels): move the hardware cursor so that its hotspot
    /// lands here.
    pub fn pointer(&self) -> Point {
        self.pointer
    }

    /// Counters (frames, composited pixels, commits, copied pixels).
    pub fn stats(&self) -> Stats {
        self.stats
    }

    // -----------------------------------------------------------------------------------------
    // Introspection

    /// Every window, bottom to top (closing windows excluded).
    pub fn windows(&self) -> Vec<WindowInfo> {
        self.wins
            .iter()
            .filter(|w| !w.dying)
            .map(|w| WindowInfo {
                client: w.client,
                id: w.cid,
                title: w.title.clone(),
                frame: w.frame,
                content: w.content_rect(&self.look),
                mode: w.mode,
                minimized: w.minimized,
                focused: self.focus == Some(w.id),
                mapped: w.mapped,
            })
            .collect()
    }

    /// The focused window as `(client, window id)`.
    pub fn focused(&self) -> Option<(ClientId, u32)> {
        let id = self.focus?;
        self.wins.iter().find(|w| w.id == id).map(|w| (w.client, w.cid))
    }

    /// Is the launcher open?
    pub fn launcher_open(&self) -> bool {
        self.launcher.open
    }

    /// Is the Alt-Tab switcher shown?
    pub fn switcher_open(&self) -> bool {
        self.switcher.open
    }

    /// Is the quick-settings / power menu open?
    pub fn menu_open(&self) -> bool {
        self.menu.open
    }

    /// Is the panel on screen (it hides under a fullscreen window)? The host only needs to
    /// sample [`Engine::set_status`] data while it is.
    pub fn panel_visible(&self) -> bool {
        !self.panel_hidden()
    }

    /// Screen rect of a window's taskbar button, if it has one.
    pub fn taskbar_button(&self, client: ClientId, id: u32) -> Option<Rect> {
        let i = self.idx_of(client, id)?;
        self.panel.task_rect(self.wins[i].id)
    }

    /// Number of connected clients.
    pub fn client_count(&self) -> usize {
        self.clients.len()
    }

    // -----------------------------------------------------------------------------------------
    // Clients (thin wrappers; logic in clients.rs)

    /// A client connected: returns its id. `None` if [`crate::MAX_CLIENTS`] are connected
    /// (refuse the connection).
    pub fn client_connected(&mut self) -> Option<ClientId> {
        if self.clients.len() >= crate::MAX_CLIENTS {
            return None;
        }
        let id = ClientId(self.next_client);
        self.next_client = self.next_client.wrapping_add(1).max(1);
        self.clients.push(Client { id, greeted: false, name: String::new(), icon: maxos_ui::Icon::Grid, windows: 0, queued: 0, errors: 0, settings_sub: 0, notified: false });
        Some(id)
    }

    /// Decodes and handles one message from a client. A message that does not decode is
    /// answered with [`maxos_proto::Event::Error`] and counted; too many errors queue
    /// [`HostAction::Disconnect`]. See [`Engine::client_request`] for buffers.
    pub fn client_message(&mut self, now: u64, client: ClientId, bytes: &[u8], handles: &[u32], mem: &dyn ClientMemory) {
        match Request::decode(bytes, handles) {
            Ok(req) => self.client_request(now, client, req, mem),
            Err(_) => {
                // The handles of a rejected message are not ours: give them back to the host.
                for &h in handles {
                    self.actions.push_back(HostAction::ReleaseBuffer { client, buffer: h });
                }
                self.protocol_error(client, maxos_proto::ErrorCode::Malformed, 0);
            }
        }
    }
}

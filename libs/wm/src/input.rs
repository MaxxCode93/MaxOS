//! Input routing: pointer hit testing, grabs (move, resize, client, shell), enter/leave,
//! cursor shapes, global shortcuts and keyboard delivery.

use alloc::string::String;
use maxos_gfx::{Point, Rect};
use maxos_proto::{Button, Edges, Event, Key, KeyState, Modifiers};

use crate::cursor::CursorKind;
use crate::desktop::{DesktopConfirmAction, DesktopDrag, DesktopItemKind, DesktopMenuAction};
use crate::engine::{Engine, Grab};
use crate::keymap::{KeyEvent, Layout};
use crate::lock::{ElevationHit, LockHit, SessionState};
use crate::look::dist2;
use crate::shell::{CalendarHit, CenterHit, LauncherHit, Menu, MenuItem, NetworkHit, PanelHit};
use crate::window::{Ctl, Mode, Zone};
use crate::HostAction;

/// A pressed shell item (activated on release over the same item).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShellTarget {
    Panel(PanelHit),
    Launcher(LauncherHit),
    Menu(usize),
    DesktopMenu(usize),
    DesktopConfirm(bool),
    Switcher(usize),
    /// A notification toast: (id, on its close X).
    Toast(u64, bool),
    Center(CenterHit),
    NetFlyout(NetworkHit),
    Calendar(CalendarHit),
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Switcher(Option<usize>),
    Menu(Option<usize>),
    DesktopMenu(Option<usize>),
    DesktopConfirm(Option<bool>),
    Center(CenterHit),
    NetFlyout(NetworkHit),
    Calendar(CalendarHit),
    Toast(u64, bool),
    Launcher(LauncherHit),
    Panel(PanelHit),
    Window(u32, Zone),
    Desktop,
}

/// Double-click on a title bar: two presses within this time and distance.
const DOUBLE_CLICK_MS: u64 = 400;
const DOUBLE_CLICK_DIST: i32 = 4;
/// Smallest content size an interactive resize can produce.
const MIN_CONTENT: (i32, i32) = (120, 48);
/// Characters accepted in the launcher search field.
const MAX_QUERY: usize = 48;

fn button_bit(b: Button) -> u8 {
    match b {
        Button::Left => 1,
        Button::Right => 2,
        Button::Middle => 4,
        Button::Back => 8,
        Button::Forward => 16,
    }
}

fn edge_cursor(e: u8) -> CursorKind {
    let (h, v) = (e & (Edges::LEFT | Edges::RIGHT), e & (Edges::TOP | Edges::BOTTOM));
    match (h, v) {
        (0, _) => CursorKind::ResizeNs,
        (_, 0) => CursorKind::ResizeEw,
        (Edges::LEFT, Edges::TOP) | (Edges::RIGHT, Edges::BOTTOM) => CursorKind::ResizeNwse,
        _ => CursorKind::ResizeNesw,
    }
}

fn is_modifier(k: Key) -> bool {
    matches!(k, Key::Shift | Key::Ctrl | Key::Alt | Key::AltGr | Key::Logo | Key::CapsLock)
}

impl Engine {
    pub(crate) fn hit(&self, p: Point) -> Hit {
        if self.switcher.open {
            return match self.switcher.hit(p) {
                Some(h) => Hit::Switcher(h),
                None => Hit::Switcher(None),
            };
        }
        if let Some(h) = self.menu.hit(p) {
            return Hit::Menu(h);
        }
        if let Some(h) = self.desktop_confirm.hit(p) {
            return Hit::DesktopConfirm(h);
        }
        if let Some(h) = self.desktop_menu.hit(p) {
            return Hit::DesktopMenu(h);
        }
        if let Some(h) = self.center.hit(p, &self.history) {
            return Hit::Center(h);
        }
        if let Some(h) = self.net_flyout.hit(p) {
            return Hit::NetFlyout(h);
        }
        if let Some(h) = self.cal.hit(p) {
            return Hit::Calendar(h);
        }
        // Toasts capture only their own rect; everything else falls through.
        if let Some((id, close)) = self.toasts.hit(p, self.look.s, self.panel_hidden()) {
            return Hit::Toast(id, close);
        }
        if self.launcher_active()
            && let Some(h) = self.launcher.hit(p) {
                return Hit::Launcher(h);
            }
        if !self.panel_hidden()
            && let Some(h) = self.panel.hit(p) {
                return Hit::Panel(h);
            }
        for w in self.wins.iter().rev() {
            if !w.interactive() {
                continue;
            }
            if let Some(z) = w.hit(p, &self.look) {
                return Hit::Window(w.id, z);
            }
        }
        Hit::Desktop
    }

    fn set_cursor(&mut self, k: Option<CursorKind>) {
        if self.cursor != k {
            if self.sw_cursor {
                self.damage.add(self.cursor_rect());
            }
            self.cursor = k;
            self.cursor_changed = true;
            if self.sw_cursor {
                self.damage.add(self.cursor_rect());
            }
        }
    }

    /// Screen rect of the software cursor.
    pub(crate) fn cursor_rect(&self) -> Rect {
        let Some(k) = self.cursor else { return Rect::EMPTY };
        let img = self.cursors.get(k);
        Rect::new(self.pointer.x - img.hotspot.x, self.pointer.y - img.hotspot.y, img.width, img.height)
    }

    pub(crate) fn pointer_leave(&mut self) {
        if let Some(id) = self.pointer_win.take()
            && let Some(i) = self.idx(id) {
                let (c, cid) = (self.wins[i].client, self.wins[i].cid);
                self.send(c, Event::PointerLeave { window: cid });
            }
    }

    /// Re-evaluates what is under the (unmoved) pointer after the scene changed.
    pub(crate) fn refresh_pointer(&mut self) {
        if self.grab == Grab::None {
            self.hover();
        }
    }

    /// Updates hover highlights, enter/leave/motion and the cursor for the pointer position.
    fn hover(&mut self) {
        let p = self.pointer;
        let hit = self.hit(p);
        let held = match self.grab {
            Grab::Shell(t) => Some(t),
            _ => None,
        };
        // Shell highlights.
        let ph = match hit {
            Hit::Panel(PanelHit::Bar) => None,
            Hit::Panel(h) if held.is_none_or(|t| t == ShellTarget::Panel(h)) => Some(h),
            _ => None,
        };
        if self.panel.hover != ph {
            for h in [self.panel.hover, ph].into_iter().flatten() {
                self.dirty_panel_item(h);
            }
            self.panel.hover = ph;
        }
        self.sync_net_tooltip();
        let lh = match hit {
            Hit::Launcher(h @ (LauncherHit::App(_) | LauncherHit::Profile | LauncherHit::Lock | LauncherHit::Logout | LauncherHit::Power)) => Some(h),
            _ => None,
        };
        if self.launcher.hover != lh {
            self.launcher.hover = lh;
            if let Some(LauncherHit::App(k)) = lh {
                self.launcher.sel = k;
            }
            self.dirty_launcher();
        }
        let mh = match hit {
            Hit::Menu(h) => h,
            _ => None,
        };
        if self.menu.hover != mh {
            self.menu.hover = mh;
            if mh.is_some() {
                self.menu.sel = None;
            }
            self.menu.dirty = true;
            self.damage.add(self.menu.rect);
        }
        let dch = match hit {
            Hit::DesktopConfirm(h) => h,
            _ => None,
        };
        if self.desktop_confirm.hover != dch {
            self.desktop_confirm.hover = dch;
            self.desktop_confirm.dirty = true;
            self.damage.add(self.desktop_confirm.rect);
        }
        let dmh = match hit {
            Hit::DesktopMenu(h) => h,
            _ => None,
        };
        if self.desktop_menu.hover != dmh {
            self.desktop_menu.hover = dmh;
            self.desktop_menu.dirty = true;
            self.damage.add(self.desktop_menu.rect);
        }
        let ch = match hit {
            Hit::Center(h) => Some(h),
            _ => None,
        };
        if self.center.hover != ch {
            self.center.hover = ch;
            self.center.dirty = true;
            self.damage.add(self.center.rect);
        }
        let nfh = match hit {
            Hit::NetFlyout(h) => Some(h),
            _ => None,
        };
        if self.net_flyout.hover != nfh {
            self.net_flyout.hover = nfh;
            self.net_flyout.dirty = true;
            self.damage.add(self.net_flyout.rect);
        }
        let cfh = match hit {
            Hit::Calendar(h) => Some(h),
            _ => None,
        };
        if self.cal.hover != cfh {
            self.cal.hover = cfh;
            self.cal.dirty = true;
            self.damage.add(self.cal.rect);
        }
        let th = match hit {
            Hit::Toast(id, _) => Some(id),
            _ => None,
        };
        let reach = self.overlay_reach();
        for t in &mut self.toasts.visible {
            let want = th == Some(t.id);
            if t.hover != want {
                t.hover = want;
                t.dirty = true;
                let r = t.rect;
                self.damage.add(r.outset(reach));
            }
        }
        let sh = match hit {
            Hit::Switcher(h) => h,
            _ => None,
        };
        if self.switcher.open && self.switcher.hover != sh {
            for k in [self.switcher.hover, sh].into_iter().flatten() {
                self.dirty_switcher_tile(k);
            }
            self.switcher.hover = sh;
        }
        // Title-bar button highlights.
        let ctl_hover = match (hit, self.grab) {
            (Hit::Window(id, Zone::Button(c)), Grab::None) => Some((id, c)),
            (Hit::Window(id, Zone::Button(c)), Grab::Ctl { win, ctl }) if win == id && ctl == c => Some((id, c)),
            _ => None,
        };
        for i in 0..self.wins.len() {
            let want = ctl_hover.filter(|(id, _)| *id == self.wins[i].id).map(|(_, c)| c);
            if self.wins[i].hover != want {
                self.wins[i].hover = want;
                self.wins[i].title_dirty = true;
                let f = self.wins[i].frame;
                self.damage.add(Rect::new(f.x, f.y, f.w, self.look.title_h));
            }
        }
        // Client enter / leave / motion.
        match hit {
            Hit::Window(id, Zone::Content(pt)) => {
                let i = self.idx(id).unwrap_or(0);
                let (c, cid) = (self.wins[i].client, self.wins[i].cid);
                if self.pointer_win != Some(id) {
                    self.pointer_leave();
                    self.pointer_win = Some(id);
                    self.send(c, Event::PointerEnter { window: cid, x: pt.x, y: pt.y });
                } else {
                    self.send(c, Event::PointerMotion { window: cid, x: pt.x, y: pt.y });
                }
                let shape = self.wins[i].cursor;
                self.set_cursor(CursorKind::from_shape(shape));
            }
            Hit::Window(_, Zone::Edge(e)) => {
                self.pointer_leave();
                self.set_cursor(Some(edge_cursor(e)));
            }
            _ => {
                self.pointer_leave();
                self.set_cursor(Some(CursorKind::Arrow));
            }
        }
    }

    pub(crate) fn dirty_launcher(&mut self) {
        self.launcher.dirty = true;
        if self.launcher.open {
            self.damage.add(self.launcher.rect);
        }
    }

    // ---- pointer --------------------------------------------------------------------------

    /// Absolute pointer motion to screen pixel `(x, y)` (clamped to the screen).
    pub fn pointer_motion(&mut self, now: u64, x: i32, y: i32) {
        self.now = self.now.max(now);
        let p = Point::new(x.clamp(0, self.screen.w - 1), y.clamp(0, self.screen.h - 1));
        if p == self.pointer {
            return;
        }
        if self.sw_cursor {
            self.damage.add(self.cursor_rect());
        }
        self.pointer = p;
        if self.sw_cursor {
            self.damage.add(self.cursor_rect());
        }
        if self.lock.state != SessionState::Active {
            let kbd_layout = self.kbd.layout();
            let hit = self.lock.hit(p, self.screen, &self.look, &mut self.glyphs, self.language, kbd_layout);
            if self.lock.hover != hit {
                self.lock.hover = hit;
                self.lock.dirty = true;
                self.damage_all();
            }
            return;
        }
        if self.elevation.open {
            let hit = self.elevation.hit(p, self.look.s);
            if self.elevation.hover != hit {
                self.elevation.hover = hit;
                self.elevation.dirty = true;
                self.damage.add(self.elevation.rect);
            }
            return;
        }
        match self.grab {
            Grab::Move { .. } => self.drag_move(),
            Grab::Resize { .. } => self.drag_resize(),
            Grab::DesktopIcon { .. } => self.drag_desktop_icon(),
            Grab::DesktopMarquee { start, .. } => {
                let p = self.pointer;
                for r in self.desktop.set_marquee(start, p) {
                    self.damage.add(r);
                }
                self.grab = Grab::DesktopMarquee { start, cur: p };
            }
            Grab::Client { win } => {
                if let Some(i) = self.idx(win) {
                    let o = self.content_origin(i);
                    let (c, cid) = (self.wins[i].client, self.wins[i].cid);
                    self.send(c, Event::PointerMotion { window: cid, x: p.x - o.x, y: p.y - o.y });
                }
            }
            _ => self.hover(),
        }
    }

    /// Relative pointer motion (mouse), in pixels.
    pub fn pointer_motion_relative(&mut self, now: u64, dx: i32, dy: i32) {
        let p = self.pointer;
        self.pointer_motion(now, p.x.saturating_add(dx), p.y.saturating_add(dy));
    }

    /// A button went down or up at the current pointer position.
    pub fn pointer_button(&mut self, now: u64, button: Button, pressed: bool) {
        self.now = self.now.max(now);
        let bit = button_bit(button);
        if self.lock.state != SessionState::Active {
            if pressed {
                if self.buttons & bit != 0 {
                    return;
                }
                self.buttons |= bit;
                if button == Button::Left {
                    self.lock_press();
                }
            } else {
                self.buttons &= !bit;
            }
            return;
        }
        if self.elevation.open {
            if pressed {
                if self.buttons & bit != 0 {
                    return;
                }
                self.buttons |= bit;
                if button == Button::Left {
                    self.elevation_press();
                }
            } else {
                self.buttons &= !bit;
            }
            return;
        }
        if pressed {
            if self.buttons & bit != 0 {
                return;
            }
            self.buttons |= bit;
            self.press(button);
        } else {
            if self.buttons & bit == 0 {
                return;
            }
            self.buttons &= !bit;
            self.release(button);
        }
    }

    /// Scrolling by `(dx, dy)` pixels (positive = towards the end of the content; a wheel
    /// notch is typically 48 px), delivered to the window under the pointer.
    pub fn pointer_scroll(&mut self, now: u64, dx: i32, dy: i32) {
        self.now = self.now.max(now);
        if self.lock.state != SessionState::Active || self.elevation.open {
            return;
        }
        if self.center.open && self.center.rect.contains(self.pointer) {
            let old = self.center.scroll;
            self.center.scroll += dy;
            self.center.clamp_scroll(self.history.len());
            if self.center.scroll != old {
                self.center.dirty = true;
                self.damage.add(self.center.rect);
            }
            return;
        }
        let target = match self.grab {
            Grab::Client { win } => Some(win),
            Grab::None => match self.hit(self.pointer) {
                Hit::Window(id, Zone::Content(_)) => Some(id),
                _ => None,
            },
            _ => None,
        };
        if let Some(i) = target.and_then(|t| self.idx(t)) {
            let o = self.content_origin(i);
            let (c, cid, p) = (self.wins[i].client, self.wins[i].cid, self.pointer);
            self.send(c, Event::Scroll { window: cid, x: p.x - o.x, y: p.y - o.y, dx, dy });
        }
    }

    fn press(&mut self, button: Button) {
        let p = self.pointer;
        let hit = self.hit(p);
        let left = button == Button::Left;
        if let Some(idx) = self.desktop.renaming {
            let in_box = self.desktop.rename_box_rect(idx).is_some_and(|r| r.contains(p));
            if in_box && left {
                self.desktop.rename_sel_all = false;
                self.desktop.rename_cursor = self.desktop.rename_buf.len();
                if let Some(r) = self.desktop.items.get(idx).map(|it| it.rect) {
                    self.damage.add(r);
                }
                return;
            }
            self.commit_desktop_rename();
        }
        if self.switcher.open {
            if let Hit::Switcher(Some(k)) = hit {
                self.switcher.sel = k;
                self.close_switcher(true);
            } else if !matches!(hit, Hit::Switcher(Some(_))) && !self.switcher.rect.contains(p) {
                self.close_switcher(false);
            }
            return;
        }
        if self.cal.open && !matches!(hit, Hit::Calendar(_)) {
            self.close_cal();
            if !matches!(hit, Hit::Launcher(_) | Hit::Toast(..)) {
                self.refresh_pointer();
                return;
            }
        }
        if self.net_flyout.open && !matches!(hit, Hit::NetFlyout(_)) {
            self.close_net_flyout();
            if !matches!(hit, Hit::Launcher(_) | Hit::Toast(..)) {
                self.refresh_pointer();
                return;
            }
        }
        if self.center.open && !matches!(hit, Hit::Center(_)) {
            self.close_center();
            // Clicking the bell toggles it shut; other clicks are consumed
            // like the menu's, except toasts/launcher which still work.
            if !matches!(hit, Hit::Launcher(_) | Hit::Toast(..)) {
                self.refresh_pointer();
                return;
            }
        }
        if self.menu.open && !matches!(hit, Hit::Menu(_)) {
            self.close_menu();
            if !matches!(hit, Hit::Launcher(_) | Hit::Toast(..) | Hit::Center(_)) {
                self.refresh_pointer();
                return;
            }
        }
        if self.desktop_confirm.open && !matches!(hit, Hit::DesktopConfirm(_)) {
            self.close_desktop_confirm();
            self.refresh_pointer();
            return;
        }
        if self.desktop_menu.open && !matches!(hit, Hit::DesktopMenu(_)) {
            self.close_desktop_menu();
            if !(button == Button::Right && matches!(hit, Hit::Desktop)) {
                self.refresh_pointer();
                return;
            }
        }
        if self.launcher_active() && !matches!(hit, Hit::Launcher(_) | Hit::Menu(_) | Hit::Toast(..) | Hit::Center(_)) {
            self.close_launcher();
            return;
        }
        match hit {
            Hit::Switcher(_) | Hit::Menu(None) | Hit::DesktopMenu(None) | Hit::DesktopConfirm(None) | Hit::Center(CenterHit::Inside) | Hit::Launcher(LauncherHit::Inside) => {}
            Hit::Desktop => {
                self.set_focus(None);
                if left {
                    let hit_idx = self.desktop.hit(p);
                    let mods = self.kbd.mods();
                    let ctrl = mods.has(Modifiers::CTRL);
                    let shift = mods.has(Modifiers::SHIFT);
                    let (dirty, cmd) = self.desktop.press_with_mods(self.now, p, ctrl, shift);
                    for r in dirty {
                        self.damage.add(r);
                    }
                    if let Some(command) = cmd {
                        self.actions.push_back(HostAction::Launch { command });
                    } else if let Some(idx) = hit_idx {
                        self.grab = Grab::DesktopIcon { idx, start: p, cur: p, moved: false };
                    } else if !ctrl && !shift {
                        self.grab = Grab::DesktopMarquee { start: p, cur: p };
                    }
                } else if button == Button::Right {
                    let target = self.desktop.hit(p);
                    for r in self.desktop.select(target) {
                        self.damage.add(r);
                    }
                    let info = target.and_then(|i| {
                        self.desktop.items.get(i).map(|it| (i, it.kind, it.badge))
                    });
                    let can_paste = self.clipboard.lines().any(|l| l.trim().starts_with('/'));
                    self.desktop_menu.open_at(p, info, can_paste, self.work_area(), self.look.s);
                    self.damage.add(self.desktop_menu.rect.outset(self.overlay_reach()));
                }
            }
            Hit::Menu(Some(i)) => self.grab = Grab::Shell(ShellTarget::Menu(i)),
            Hit::DesktopMenu(Some(i)) => {
                if left {
                    self.grab = Grab::Shell(ShellTarget::DesktopMenu(i));
                }
            }
            Hit::DesktopConfirm(Some(confirm)) => {
                if left {
                    self.grab = Grab::Shell(ShellTarget::DesktopConfirm(confirm));
                }
            }
            Hit::Center(h) => {
                if left {
                    self.grab = Grab::Shell(ShellTarget::Center(h));
                }
            }
            Hit::NetFlyout(h) => {
                if left {
                    self.net_flyout.pressed = Some(h);
                    self.net_flyout.dirty = true;
                    self.damage.add(self.net_flyout.rect);
                    self.grab = Grab::Shell(ShellTarget::NetFlyout(h));
                }
            }
            Hit::Calendar(h) => {
                if left {
                    self.cal.pressed = Some(h);
                    self.cal.dirty = true;
                    self.damage.add(self.cal.rect);
                    self.grab = Grab::Shell(ShellTarget::Calendar(h));
                }
            }
            Hit::Toast(id, close) => {
                if left {
                    self.grab = Grab::Shell(ShellTarget::Toast(id, close));
                }
            }
            Hit::Launcher(h) => {
                if left {
                    self.grab = Grab::Shell(ShellTarget::Launcher(h));
                } else if button == Button::Right
                    && let LauncherHit::App(k) = h
                    && let Some(&app) = self.launcher.matches.get(k)
                    && let Some(a) = self.apps.get(app)
                {
                    self.actions.push_back(HostAction::DesktopPinApp {
                        name: a.name.clone(),
                        command: a.command.clone(),
                        icon: alloc::string::String::from(a.icon.name()),
                    });
                    self.close_launcher();
                }
            }
            Hit::Panel(h) => {
                if left {
                    self.panel.pressed = Some(h);
                    self.dirty_panel_item(h);
                    self.grab = Grab::Shell(ShellTarget::Panel(h));
                }
            }
            Hit::Window(id, zone) => {
                self.activate(id);
                let Some(i) = self.idx(id) else { return };
                match zone {
                    Zone::Content(pt) => {
                        let (c, cid) = (self.wins[i].client, self.wins[i].cid);
                        if self.pointer_win != Some(id) {
                            self.pointer_leave();
                            self.pointer_win = Some(id);
                            self.send(c, Event::PointerEnter { window: cid, x: pt.x, y: pt.y });
                        }
                        let mods = self.kbd.mods();
                        self.send(c, Event::PointerButton { window: cid, x: pt.x, y: pt.y, button, pressed: true, mods });
                        self.grab = Grab::Client { win: id };
                    }
                    Zone::Title if left => {
                        let now = self.now;
                        let slop = self.look.px(DOUBLE_CLICK_DIST) as i64;
                        let double = self.last_title_click.is_some_and(|(t, q, w)| {
                            w == id && now.saturating_sub(t) <= DOUBLE_CLICK_MS && dist2(q, p) <= slop * slop
                        });
                        if double {
                            self.last_title_click = None;
                            if self.wins[i].resizable {
                                self.toggle_maximize(id);
                            }
                            return;
                        }
                        self.last_title_click = Some((now, p, id));
                        let f = self.wins[i].frame;
                        self.grab = Grab::Move { win: id, off: Point::new(p.x - f.x, p.y - f.y), start: p, moved: false };
                    }
                    Zone::Button(ctl) if left => {
                        self.wins[i].pressed = Some(ctl);
                        self.wins[i].title_dirty = true;
                        let f = self.wins[i].frame;
                        self.damage.add(Rect::new(f.x, f.y, f.w, self.look.title_h));
                        self.grab = Grab::Ctl { win: id, ctl };
                    }
                    Zone::Edge(edges) if left => {
                        let frame = self.wins[i].frame;
                        self.wins[i].resizing = true;
                        self.grab = Grab::Resize { win: id, edges, start: p, frame };
                        self.configure(i, false);
                    }
                    _ => {}
                }
            }
        }
    }

    fn release(&mut self, button: Button) {
        let p = self.pointer;
        match self.grab {
            Grab::Client { win } => {
                if let Some(i) = self.idx(win) {
                    let o = self.content_origin(i);
                    let (c, cid) = (self.wins[i].client, self.wins[i].cid);
                    let mods = self.kbd.mods();
                    self.send(c, Event::PointerButton { window: cid, x: p.x - o.x, y: p.y - o.y, button, pressed: false, mods });
                }
                if self.buttons == 0 {
                    self.grab = Grab::None;
                    self.hover();
                }
            }
            Grab::Move { win, .. } if button == Button::Left => {
                self.grab = Grab::None;
                if let Some((mode, _)) = self.snap {
                    self.snap_preview(None);
                    self.set_mode(win, mode);
                }
                self.hover();
            }
            Grab::Resize { win, .. } if button == Button::Left => {
                self.grab = Grab::None;
                if let Some(i) = self.idx(win) {
                    self.wins[i].resizing = false;
                    self.configure(i, true);
                }
                self.hover();
            }
            Grab::Ctl { win, ctl } if button == Button::Left => {
                self.grab = Grab::None;
                let still = self.hit(p) == Hit::Window(win, Zone::Button(ctl));
                if let Some(i) = self.idx(win) {
                    self.wins[i].pressed = None;
                    self.wins[i].title_dirty = true;
                    let f = self.wins[i].frame;
                    self.damage.add(Rect::new(f.x, f.y, f.w, self.look.title_h));
                }
                if still {
                    match ctl {
                        Ctl::Minimize => self.minimize(win),
                        Ctl::Maximize => self.toggle_maximize(win),
                        Ctl::Close => self.request_close(win),
                    }
                }
                self.hover();
            }
            Grab::Shell(t) => {
                self.grab = Grab::None;
                if let Some(h) = self.panel.pressed.take() {
                    self.dirty_panel_item(h);
                }
                if self.net_flyout.pressed.take().is_some() {
                    self.net_flyout.dirty = true;
                    self.damage.add(self.net_flyout.rect);
                }
                if self.cal.pressed.take().is_some() {
                    self.cal.dirty = true;
                    self.damage.add(self.cal.rect);
                }
                let now_t = match self.hit(p) {
                    Hit::Panel(h) => Some(ShellTarget::Panel(h)),
                    Hit::Launcher(h) => Some(ShellTarget::Launcher(h)),
                    Hit::Menu(Some(i)) => Some(ShellTarget::Menu(i)),
                    Hit::DesktopMenu(Some(i)) => Some(ShellTarget::DesktopMenu(i)),
                    Hit::DesktopConfirm(Some(confirm)) => Some(ShellTarget::DesktopConfirm(confirm)),
                    Hit::Switcher(Some(k)) => Some(ShellTarget::Switcher(k)),
                    Hit::Toast(id, close) => Some(ShellTarget::Toast(id, close)),
                    Hit::Center(h) => Some(ShellTarget::Center(h)),
                    Hit::NetFlyout(h) => Some(ShellTarget::NetFlyout(h)),
                    Hit::Calendar(h) => Some(ShellTarget::Calendar(h)),
                    _ => None,
                };
                if now_t == Some(t) {
                    self.shell_activate(t);
                }
                self.hover();
            }
            Grab::DesktopMarquee { .. } if button == Button::Left => {
                self.grab = Grab::None;
                for r in self.desktop.clear_marquee() {
                    self.damage.add(r);
                }
            }
            Grab::DesktopIcon { idx, cur, moved, .. } if button == Button::Left => {
                self.grab = Grab::None;
                if let Some(d) = self.desktop.drag.take() {
                    for r in self.desktop.drag_rects(d.idx, d.cursor) {
                        self.damage.add(r);
                    }
                    if let Some(f) = d.drop_folder.and_then(|k| self.desktop.items.get(k)) {
                        self.damage.add(f.rect);
                    }
                }
                if moved {
                    if let Some(target_idx) = self.desktop.drop_target(cur, idx)
                        && let Some(target) = self.desktop.items.get(target_idx)
                    {
                        let target_kind = target.kind;
                        let target_path = target.path.clone();
                        let srcs: alloc::vec::Vec<alloc::string::String> =
                            if self.desktop.is_selected(idx) && self.desktop.selected_set.len() > 1 {
                                self.desktop.selected_paths()
                            } else {
                                self.desktop
                                    .items
                                    .get(idx)
                                    .and_then(|it| it.path.clone())
                                    .into_iter()
                                    .collect()
                            };
                        if target_kind == DesktopItemKind::Trash {
                            for src in srcs {
                                self.actions.push_back(HostAction::DesktopDelete { path: src });
                            }
                        } else if let Some(dst_dir) = target_path {
                            for src in srcs {
                                if src != dst_dir {
                                    self.actions.push_back(HostAction::DesktopMoveToFolder {
                                        src,
                                        dst_dir: dst_dir.clone(),
                                    });
                                }
                            }
                        }
                    } else {
                        let (col, row) = self.desktop.cell_at(cur);
                        let dirty = self.desktop.move_selection_to_cell(idx, col, row);
                        if !dirty.is_empty() {
                            for r in dirty {
                                self.damage.add(r);
                            }
                            self.actions.push_back(HostAction::DesktopSaveLayout {
                                positions: self.desktop.positions(),
                            });
                        }
                    }
                } else {
                    let mods = self.kbd.mods();
                    if !mods.has(Modifiers::CTRL)
                        && !mods.has(Modifiers::SHIFT)
                        && self.desktop.selected_set.len() > 1
                        && self.desktop.is_selected(idx)
                    {
                        for r in self.desktop.select(Some(idx)) {
                            self.damage.add(r);
                        }
                    }
                }
                self.hover();
            }
            _ => {}
        }
    }

    fn drag_desktop_icon(&mut self) {
        let Grab::DesktopIcon { idx, start, cur, mut moved } = self.grab else { return };
        let p = self.pointer;
        let slop = self.look.px(DOUBLE_CLICK_DIST) as i64;
        if !moved && dist2(start, p) > slop * slop {
            moved = true;
        }
        if moved {
            for r in self.desktop.drag_rects(idx, cur) {
                self.damage.add(r);
            }
            if let Some(old_f) = self.desktop.drag.and_then(|d| d.drop_folder).and_then(|k| self.desktop.items.get(k)) {
                self.damage.add(old_f.rect);
            }
            let drop_folder = self.desktop.drop_target(p, idx);
            if let Some(new_f) = drop_folder.and_then(|k| self.desktop.items.get(k)) {
                self.damage.add(new_f.rect);
            }
            self.desktop.drag = Some(DesktopDrag { idx, cursor: p, drop_folder });
            for r in self.desktop.drag_rects(idx, p) {
                self.damage.add(r);
            }
        }
        self.grab = Grab::DesktopIcon { idx, start, cur: p, moved };
    }

    fn paste_desktop(&mut self) {
        let paths: alloc::vec::Vec<alloc::string::String> = self
            .clipboard
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with('/'))
            .map(alloc::string::String::from)
            .collect();
        if !paths.is_empty() {
            let cut = core::mem::take(&mut self.desktop_cut);
            if cut {
                self.clipboard.clear();
            }
            self.actions.push_back(HostAction::DesktopPaste { paths, cut });
        }
    }

    fn commit_desktop_rename(&mut self) {
        let (dirty, req) = self.desktop.commit_rename();
        if let Some(r) = dirty {
            self.damage.add(r);
        }
        if let Some((path, new_name)) = req {
            self.actions.push_back(HostAction::DesktopRename { path, new_name });
        }
    }

    fn drag_move(&mut self) {
        let Grab::Move { win, off, start, moved } = self.grab else { return };
        let p = self.pointer;
        let slop = self.look.px(4) as i64;
        if !moved && dist2(p, start) < slop * slop {
            return;
        }
        let Some(i) = self.idx(win) else {
            self.grab = Grab::None;
            return;
        };
        let mut off = off;
        let mode = self.wins[i].mode;
        if mode == Mode::Fullscreen {
            return;
        }
        if mode != Mode::Normal {
            // Dragging a maximized / tiled window restores it under the pointer.
            let old = self.wins[i].frame;
            let r = self.wins[i].restore;
            let rel = (p.x - old.x) as f32 / old.w.max(1) as f32;
            let x = p.x - (rel * r.w as f32) as i32;
            let y = p.y - off.y.min(self.look.title_h / 2);
            self.damage_win(i);
            let w = &mut self.wins[i];
            w.mode = Mode::Normal;
            w.geo = None;
            w.frame = Rect::new(x, y, r.w, r.h);
            w.title_dirty = true;
            w.snap_dirty = true;
            off = Point::new(p.x - x, p.y - y);
            self.damage_win(i);
            self.configure(i, true);
        }
        self.grab = Grab::Move { win, off, start, moved: true };
        let f = self.wins[i].frame;
        let nf = self.constrain(Rect::new(p.x - off.x, p.y - off.y, f.w, f.h));
        if nf != f {
            self.damage_win(i);
            self.wins[i].frame = nf;
            self.damage_win(i);
        }
        // Edge snapping preview.
        let work = self.work_area();
        let snap = if !self.wins[i].resizable {
            None
        } else if p.y <= work.y + 1 {
            Some(Mode::Maximized)
        } else if p.x <= 1 {
            Some(Mode::TiledLeft)
        } else if p.x >= self.screen.w - 2 {
            Some(Mode::TiledRight)
        } else {
            None
        };
        let g = self.look.px(8);
        let s = snap.map(|m| (m, self.mode_frame(win, m).inset(g, g)));
        self.snap_preview(s);
    }

    fn drag_resize(&mut self) {
        let Grab::Resize { win, edges, start, frame: f0 } = self.grab else { return };
        let Some(i) = self.idx(win) else {
            self.grab = Grab::None;
            return;
        };
        let p = self.pointer;
        let (dx, dy) = (p.x - start.x, p.y - start.y);
        let (mut l, mut t, mut r, mut b) = (f0.x, f0.y, f0.right(), f0.bottom());
        if edges & Edges::LEFT != 0 {
            l += dx;
        }
        if edges & Edges::RIGHT != 0 {
            r += dx;
        }
        if edges & Edges::TOP != 0 {
            t = (t + dy).max(self.work_area().y);
        }
        if edges & Edges::BOTTOM != 0 {
            b += dy;
        }
        let d = self.wins[i].decor(&self.look);
        let want = maxos_gfx::Size::new(r - l - 2 * d.border, b - t - d.title - d.border);
        let mut c = self.wins[i].clamp_content(want);
        c.w = c.w.clamp(self.look.px(MIN_CONTENT.0), crate::MAX_WINDOW_DIM);
        c.h = c.h.clamp(self.look.px(MIN_CONTENT.1), crate::MAX_WINDOW_DIM);
        let fs = crate::window::frame_for(c, d);
        if edges & Edges::LEFT != 0 {
            l = r - fs.w;
        } else {
            r = l + fs.w;
        }
        if edges & Edges::TOP != 0 {
            t = b - fs.h;
        } else {
            b = t + fs.h;
        }
        let nf = Rect::from_ltrb(l, t, r, b);
        if nf != self.wins[i].frame {
            self.damage_win(i);
            let w = &mut self.wins[i];
            if nf.w != w.frame.w {
                w.title_dirty = true;
            }
            w.frame = nf;
            self.damage_win(i);
            self.configure(i, false);
        }
    }

    fn shell_activate(&mut self, t: ShellTarget) {
        match t {
            ShellTarget::Panel(PanelHit::Launcher) => {
                if self.launcher_active() {
                    self.close_launcher();
                } else {
                    self.open_launcher();
                }
            }
            ShellTarget::Panel(PanelHit::Task(id)) => {
                let Some(i) = self.idx(id) else { return };
                let top = self.wins.iter().rev().find(|w| w.interactive()).map(|w| w.id);
                if self.focus == Some(id) && !self.wins[i].minimized && top == Some(id) {
                    self.minimize(id);
                } else {
                    self.activate(id);
                }
            }
            ShellTarget::Panel(PanelHit::Power) => {
                if self.menu.open {
                    self.close_menu();
                } else {
                    let r = self.panel.power_btn().translate(self.panel.rect.x, self.panel.rect.y);
                    self.open_menu(r);
                }
            }
            ShellTarget::Panel(PanelHit::Layout) => {
                let l = self.kbd.layout().next();
                self.change_setting(maxos_proto::Setting::Layout(l.code().into()));
            }
            ShellTarget::Panel(PanelHit::Network) => {
                self.toggle_net_flyout();
            }
            ShellTarget::Panel(PanelHit::Bell) => {
                if self.center.open {
                    self.close_center();
                } else {
                    self.open_center();
                }
            }
            ShellTarget::Panel(PanelHit::Clock) => {
                self.toggle_cal();
            }
            ShellTarget::Panel(PanelHit::Battery | PanelHit::Status | PanelHit::Bar) => {}
            ShellTarget::Launcher(LauncherHit::App(k)) => self.launch(k),
            ShellTarget::Launcher(LauncherHit::Profile) => {
                self.close_all_popups();
                self.actions.push_back(HostAction::Launch { command: String::from("/Apps/profile") });
            }
            ShellTarget::Launcher(LauncherHit::Lock) => self.lock_session(),
            ShellTarget::Launcher(LauncherHit::Logout) => {
                self.close_all_popups();
                self.actions.push_back(HostAction::Logout);
            }
            ShellTarget::Launcher(LauncherHit::Power) => {
                let l = self.launcher.rect;
                let px = |v: i32| self.look.px(v);
                let anchor = Rect::new(l.right() - px(60), l.bottom() - px(52), px(48), px(40));
                self.open_menu(anchor);
            }
            ShellTarget::Launcher(LauncherHit::Inside) => {}
            ShellTarget::Menu(i) => self.menu_activate(i),
            ShellTarget::DesktopMenu(i) => self.desktop_menu_activate(i),
            ShellTarget::DesktopConfirm(confirm) => self.desktop_confirm_activate(confirm),
            ShellTarget::Switcher(k) => {
                self.switcher.sel = k;
                self.close_switcher(true);
            }
            ShellTarget::Toast(id, true) => self.close_toast(id, Some(maxos_proto::NOTIF_DISMISSED)),
            ShellTarget::Toast(id, false) => self.activate_toast(id),
            ShellTarget::Center(CenterHit::Entry(id)) => self.activate_history(id),
            ShellTarget::Center(CenterHit::ClearAll) => self.clear_history(),
            ShellTarget::Center(CenterHit::Dnd) => self.toggle_dnd(),
            ShellTarget::Center(CenterHit::Inside) => {}
            ShellTarget::NetFlyout(NetworkHit::Tab(tab)) => {
                self.switch_net_tab(tab);
            }
            ShellTarget::NetFlyout(NetworkHit::WifiAp(idx)) => {
                let net = self.status.network;
                let n = (net.wifi_ap_count as usize).min(6);
                if idx < n {
                    let ap = net.wifi_aps[idx];
                    let ssid = ap.ssid_str();
                    if !ssid.is_empty() {
                        if ap.secured {
                            // Secured APs need a password: open Network settings.
                            self.close_net_flyout();
                            self.actions.push_back(HostAction::Launch {
                                command: alloc::string::String::from("/Apps/settings --page 2"),
                            });
                        } else {
                            self.actions.push_back(HostAction::WifiConnect {
                                ssid: alloc::string::String::from(ssid),
                            });
                        }
                    }
                }
            }
            ShellTarget::NetFlyout(NetworkHit::Settings) => {
                self.close_net_flyout();
                self.actions.push_back(HostAction::Launch {
                    command: alloc::string::String::from("/Apps/settings --page 2"),
                });
            }
            ShellTarget::NetFlyout(NetworkHit::Inside) => {}
            ShellTarget::Calendar(CalendarHit::PrevMonth) => {
                self.cal.step_month(-1);
                self.damage.add(self.cal.rect.outset(self.overlay_reach()));
            }
            ShellTarget::Calendar(CalendarHit::NextMonth) => {
                self.cal.step_month(1);
                self.damage.add(self.cal.rect.outset(self.overlay_reach()));
            }
            ShellTarget::Calendar(CalendarHit::Today) => {
                let ls = self.local_secs();
                self.cal.jump_to_today(ls);
                self.cal.dirty = true;
                self.damage.add(self.cal.rect.outset(self.overlay_reach()));
            }
            ShellTarget::Calendar(CalendarHit::Settings) => {
                self.close_cal();
                self.actions.push_back(HostAction::Launch {
                    command: alloc::string::String::from("/Apps/settings --page 5"),
                });
            }
            ShellTarget::Calendar(CalendarHit::Inside) => {}
        }
    }

    fn launch(&mut self, k: usize) {
        if let Some(&app) = self.launcher.matches.get(k)
            && let Some(a) = self.apps.get(app) {
                self.actions.push_back(HostAction::Launch { command: a.command.clone() });
            }
        self.close_launcher();
    }

    fn desktop_menu_activate(&mut self, i: usize) {
        let act = self.desktop_menu.action(i);
        self.close_desktop_menu();
        let Some(act) = act else { return };
        match act {
            DesktopMenuAction::Open(idx) => {
                if let Some(it) = self.desktop.items.get(idx) {
                    self.actions.push_back(HostAction::Launch { command: it.command.clone() });
                }
            }
            DesktopMenuAction::Rename(idx) => {
                if let Some(r) = self.desktop.start_rename(idx) {
                    self.damage.add(r);
                }
            }
            DesktopMenuAction::Delete(idx) => {
                if let Some(path) = self.desktop.items.get(idx).and_then(|it| it.path.clone()) {
                    self.actions.push_back(HostAction::DesktopDelete { path });
                }
            }
            DesktopMenuAction::EmptyTrash => {
                self.open_desktop_confirm(DesktopConfirmAction::EmptyTrash);
            }
            DesktopMenuAction::NewFolder => {
                self.actions.push_back(HostAction::DesktopNewFolder);
            }
            DesktopMenuAction::Paste => {
                self.paste_desktop();
            }
            DesktopMenuAction::SortByName => {
                for r in self.desktop.sort_by_name() {
                    self.damage.add(r);
                }
                self.actions.push_back(HostAction::DesktopSaveLayout {
                    positions: self.desktop.positions(),
                });
            }
            DesktopMenuAction::SortByKind => {
                for r in self.desktop.sort_by_kind() {
                    self.damage.add(r);
                }
                self.actions.push_back(HostAction::DesktopSaveLayout {
                    positions: self.desktop.positions(),
                });
            }
            DesktopMenuAction::AlignToGrid => {
                for r in self.desktop.align_to_grid() {
                    self.damage.add(r);
                }
                self.actions.push_back(HostAction::DesktopSaveLayout {
                    positions: self.desktop.positions(),
                });
            }
            DesktopMenuAction::Terminal => {
                self.actions.push_back(HostAction::Launch {
                    command: alloc::string::String::from(maxos_abi::paths::BIN_TERMINAL),
                });
            }
            DesktopMenuAction::Refresh => {
                self.actions.push_back(HostAction::DesktopRefresh);
            }
            DesktopMenuAction::Settings => {
                self.actions.push_back(HostAction::Launch {
                    command: alloc::string::String::from(maxos_abi::paths::BIN_SETTINGS),
                });
            }
        }
    }

    fn desktop_confirm_activate(&mut self, confirm: bool) {
        let act = self.desktop_confirm.action.clone();
        self.close_desktop_confirm();
        if !confirm {
            return;
        }
        match act {
            Some(DesktopConfirmAction::DeletePermanent { paths, .. }) => {
                for path in paths {
                    self.actions.push_back(HostAction::DesktopDeletePermanent { path });
                }
            }
            Some(DesktopConfirmAction::EmptyTrash) => {
                self.actions.push_back(HostAction::DesktopEmptyTrash);
            }
            None => {}
        }
    }

    fn menu_activate(&mut self, i: usize) {
        match Menu::item(i) {
            Some(MenuItem::Dark) => {
                let d = !self.look.dark;
                self.change_setting(maxos_proto::Setting::Dark(d));
            }
            Some(MenuItem::Layout) => {
                let l = self.kbd.layout().next();
                self.change_setting(maxos_proto::Setting::Layout(l.code().into()));
            }
            Some(MenuItem::Motion) => {
                let m = !self.reduce_motion;
                self.change_setting(maxos_proto::Setting::ReduceMotion(m));
            }
            Some(MenuItem::Settings) => {
                self.close_menu();
                // The launcher's app with the settings icon (none: the item does nothing).
                if let Some(a) = self.apps.iter().find(|a| a.icon == maxos_ui::Icon::Settings) {
                    self.actions.push_back(HostAction::Launch { command: a.command.clone() });
                }
            }
            Some(MenuItem::Restart) => {
                self.close_menu();
                self.actions.push_back(HostAction::Reboot);
            }
            Some(MenuItem::PowerOff) => {
                self.close_menu();
                self.actions.push_back(HostAction::PowerOff);
            }
            None => {}
        }
    }

    // ---- keyboard -------------------------------------------------------------------------

    /// An evdev key went down (`pressed`) or up. Auto-repeat is generated by the engine
    /// (host-side repeats of a held key are ignored).
    pub fn key(&mut self, now: u64, code: u16, pressed: bool) {
        self.now = self.now.max(now);
        if let Some(ev) = self.kbd.key(code, pressed, self.now) {
            self.key_event(ev);
        }
    }

    fn consume(&mut self, code: u16) {
        if code < 256 {
            self.consumed[code as usize / 64] |= 1 << (code % 64);
        }
    }

    fn take_consumed(&mut self, code: u16) -> bool {
        if code >= 256 {
            return false;
        }
        let bit = 1u64 << (code % 64);
        let was = self.consumed[code as usize / 64] & bit != 0;
        self.consumed[code as usize / 64] &= !bit;
        was
    }

    pub(crate) fn key_event(&mut self, ev: KeyEvent) {
        let pressed = ev.state != KeyState::Released;
        let modifier = is_modifier(ev.key);
        if self.lock.state != SessionState::Active {
            if pressed && !modifier {
                match ev.key {
                    Key::Enter => self.submit_login(),
                    Key::Backspace => {
                        self.lock.backspace();
                        self.damage_all();
                    }
                    Key::Tab if self.lock.state == SessionState::Login && self.lock.users.len() > 1 => {
                        let next = (self.lock.selected + 1) % self.lock.users.len();
                        self.lock.select_user_index(next);
                        self.damage_all();
                    }
                    _ => {
                        if let Some(ch) = ev.text {
                            self.lock.push_char(ch);
                            self.damage_all();
                        }
                    }
                }
            }
            return;
        }
        if self.elevation.open {
            if pressed && !modifier {
                match ev.key {
                    Key::Escape => self.submit_elevation(false),
                    Key::Enter => self.submit_elevation(true),
                    Key::Backspace => {
                        self.elevation.backspace();
                        self.damage.add(self.elevation.rect);
                    }
                    _ => {
                        if let Some(ch) = ev.text {
                            self.elevation.push_char(ch);
                            self.damage.add(self.elevation.rect);
                        }
                    }
                }
            }
            return;
        }
        // Logo tapped alone toggles the launcher.
        if ev.key == Key::Logo {
            if ev.state == KeyState::Pressed {
                self.logo_alone = true;
            } else if !pressed && self.logo_alone {
                self.logo_alone = false;
                if self.launcher_active() {
                    self.close_launcher();
                } else if !self.switcher.open {
                    self.open_launcher();
                }
            }
        } else if pressed && !modifier {
            self.logo_alone = false;
        }
        if !pressed && !modifier && self.take_consumed(ev.code) {
            return;
        }
        if self.switcher.open && !modifier {
            if pressed {
                let back = ev.mods.has(Modifiers::SHIFT);
                match ev.key {
                    Key::Tab => self.switcher_step(if back { -1 } else { 1 }),
                    Key::Right | Key::Down => self.switcher_step(1),
                    Key::Left | Key::Up => self.switcher_step(-1),
                    Key::Escape => self.close_switcher(false),
                    Key::Enter => self.close_switcher(true),
                    _ => {}
                }
                self.consume(ev.code);
            }
            return;
        }
        if self.switcher.open && ev.key == Key::Alt && !pressed {
            self.close_switcher(true);
        }
        if pressed && !modifier && self.shortcut(&ev) {
            if ev.state == KeyState::Pressed {
                self.consume(ev.code);
            }
            return;
        }
        if pressed && !modifier && self.launcher_active() {
            self.launcher_key(&ev);
            if ev.state == KeyState::Pressed {
                self.consume(ev.code);
            }
            return;
        }
        if pressed && !modifier && self.menu.open {
            match ev.key {
                Key::Up => self.menu.nav(-1),
                Key::Down | Key::Tab => self.menu.nav(1),
                Key::Enter => {
                    if let Some(i) = self.menu.sel {
                        self.menu_activate(i);
                    }
                }
                _ => self.close_menu(),
            }
            self.damage.add(self.menu.rect);
            if ev.state == KeyState::Pressed {
                self.consume(ev.code);
            }
            return;
        }
        if pressed && !modifier && self.desktop.renaming.is_some() {
            let mut changed = false;
            match ev.key {
                Key::Escape => {
                    if let Some(r) = self.desktop.cancel_rename() {
                        self.damage.add(r);
                    }
                }
                Key::Enter => {
                    self.commit_desktop_rename();
                }
                Key::Backspace => {
                    self.desktop.rename_backspace();
                    changed = true;
                }
                Key::Delete => {
                    self.desktop.rename_delete();
                    changed = true;
                }
                Key::Left => {
                    self.desktop.rename_move_left();
                    changed = true;
                }
                Key::Right => {
                    self.desktop.rename_move_right();
                    changed = true;
                }
                Key::Home => {
                    self.desktop.rename_home();
                    changed = true;
                }
                Key::End => {
                    self.desktop.rename_end();
                    changed = true;
                }
                Key::Char('a') if ev.mods.has(Modifiers::CTRL) => {
                    self.desktop.rename_select_all();
                    changed = true;
                }
                _ => {
                    if let Some(ch) = ev.text
                        && !ch.is_control()
                        && ch != '/'
                    {
                        self.desktop.rename_insert(ch);
                        changed = true;
                    }
                }
            }
            if changed
                && let Some(r) = self.desktop.renaming.and_then(|k| self.desktop.items.get(k)).map(|it| it.rect)
            {
                self.damage.add(r);
            }
            if ev.state == KeyState::Pressed {
                self.consume(ev.code);
            }
            return;
        }
        if self.desktop_confirm.open && pressed && !modifier {
            match ev.key {
                Key::Escape => self.close_desktop_confirm(),
                Key::Left | Key::Right | Key::Tab => {
                    self.desktop_confirm.focus_confirm = !self.desktop_confirm.focus_confirm;
                    self.desktop_confirm.dirty = true;
                    self.damage.add(self.desktop_confirm.rect);
                }
                Key::Enter => {
                    let confirm = self.desktop_confirm.focus_confirm;
                    self.desktop_confirm_activate(confirm);
                }
                _ => {}
            }
            if ev.state == KeyState::Pressed {
                self.consume(ev.code);
            }
            return;
        }
        if pressed
            && !modifier
            && self.focus.is_none()
            && !self.menu.open
            && !self.desktop_menu.open
            && !self.desktop_confirm.open
            && !self.launcher_active()
            && !self.center.open
            && !self.switcher.open
        {
            let ctrl = ev.mods.has(Modifiers::CTRL);
            let shift = ev.mods.has(Modifiers::SHIFT);
            let alt = ev.mods.has(Modifiers::ALT);
            let plain = !ctrl && !shift && !alt;
            let mut handled = true;
            match ev.key {
                Key::Left if plain => {
                    for r in self.desktop.nav(-1, 0) {
                        self.damage.add(r);
                    }
                }
                Key::Right if plain => {
                    for r in self.desktop.nav(1, 0) {
                        self.damage.add(r);
                    }
                }
                Key::Up if plain => {
                    for r in self.desktop.nav(0, -1) {
                        self.damage.add(r);
                    }
                }
                Key::Down if plain => {
                    for r in self.desktop.nav(0, 1) {
                        self.damage.add(r);
                    }
                }
                Key::Enter if plain => {
                    if let Some(cmd) = self.desktop.selected.and_then(|i| self.desktop.items.get(i)).map(|it| it.command.clone()) {
                        self.actions.push_back(HostAction::Launch { command: cmd });
                    }
                }
                Key::F(2) if plain => {
                    if let Some(idx) = self.desktop.selected
                        && let Some(r) = self.desktop.start_rename(idx)
                    {
                        self.damage.add(r);
                    }
                }
                Key::F(5) if plain => {
                    self.actions.push_back(HostAction::DesktopRefresh);
                }
                Key::Delete if !ctrl && !alt => {
                    let items = self.desktop.selected_items_with_paths();
                    if !items.is_empty() {
                        if shift {
                            let label = items[0].1.clone();
                            let paths: alloc::vec::Vec<alloc::string::String> =
                                items.into_iter().map(|(p, _)| p).collect();
                            self.open_desktop_confirm(DesktopConfirmAction::DeletePermanent { paths, label });
                        } else {
                            for (path, _) in items {
                                self.actions.push_back(HostAction::DesktopDelete { path });
                            }
                        }
                    }
                }
                Key::Char('a') if ctrl && !shift && !alt => {
                    for r in self.desktop.select_all() {
                        self.damage.add(r);
                    }
                }
                Key::Char('n') if ctrl && shift && !alt => {
                    self.actions.push_back(HostAction::DesktopNewFolder);
                }
                Key::Char('c') if ctrl && !shift && !alt => {
                    let paths = self.desktop.selected_paths();
                    if !paths.is_empty() {
                        self.clipboard = paths.join("\n");
                        self.desktop_cut = false;
                    }
                }
                Key::Char('x') if ctrl && !shift && !alt => {
                    let paths = self.desktop.selected_paths();
                    if !paths.is_empty() {
                        self.clipboard = paths.join("\n");
                        self.desktop_cut = true;
                    }
                }
                Key::Char('v') if ctrl && !shift && !alt => {
                    self.paste_desktop();
                }
                _ => handled = false,
            }
            if handled {
                if ev.state == KeyState::Pressed {
                    self.consume(ev.code);
                }
                return;
            }
        }
        let Some(i) = self.focus.and_then(|f| self.idx(f)) else { return };
        let (c, cid) = (self.wins[i].client, self.wins[i].cid);
        self.send(c, Event::Key { window: cid, key: ev.key, mods: ev.mods, state: ev.state, text: ev.text });
    }

    /// Global shortcuts (the shell gets first refusal). Returns true if consumed.
    fn shortcut(&mut self, ev: &KeyEvent) -> bool {
        let m = ev.mods;
        let (alt, logo, ctrl) = (m.has(Modifiers::ALT), m.has(Modifiers::LOGO), m.has(Modifiers::CTRL));
        let focused = self.focus;
        match ev.key {
            Key::Tab if alt && !ctrl => {
                if ev.state == KeyState::Pressed {
                    self.open_switcher();
                }
                true
            }
            Key::F(4) if alt => {
                if let Some(f) = focused
                    && ev.state == KeyState::Pressed {
                        self.request_close(f);
                    }
                true
            }
            Key::F(1) if alt => {
                if self.launcher_active() {
                    self.close_launcher();
                } else {
                    self.open_launcher();
                }
                true
            }
            Key::F(10) if alt => {
                if let Some(f) = focused {
                    self.toggle_maximize(f);
                }
                true
            }
            Key::F(11) if alt => {
                if let Some(i) = focused.and_then(|f| self.idx(f)) {
                    let id = self.wins[i].id;
                    let m = if self.wins[i].mode == Mode::Fullscreen { Mode::Normal } else { Mode::Fullscreen };
                    self.set_mode(id, m);
                }
                true
            }
            _ if logo && ev.code == 38 => {
                self.lock_session();
                true
            }
            Key::Up | Key::Down | Key::Left | Key::Right if logo => {
                let Some(i) = focused.and_then(|f| self.idx(f)) else { return true };
                let id = self.wins[i].id;
                let cur = self.wins[i].mode;
                match ev.key {
                    Key::Up => self.set_mode(id, Mode::Maximized),
                    Key::Down if cur == Mode::Normal => self.minimize(id),
                    Key::Down => self.set_mode(id, Mode::Normal),
                    Key::Left => self.set_mode(id, if cur == Mode::TiledLeft { Mode::Normal } else { Mode::TiledLeft }),
                    _ => self.set_mode(id, if cur == Mode::TiledRight { Mode::Normal } else { Mode::TiledRight }),
                }
                true
            }
            Key::Escape if self.launcher_active() || self.menu.open || self.desktop_menu.open || self.desktop_confirm.open || self.center.open || self.net_flyout.open || self.cal.open => {
                if self.cal.open {
                    self.close_cal();
                } else if self.net_flyout.open {
                    self.close_net_flyout();
                } else if self.center.open {
                    self.close_center();
                } else if self.menu.open {
                    self.close_menu();
                } else if self.desktop_confirm.open {
                    self.close_desktop_confirm();
                } else if self.desktop_menu.open {
                    self.close_desktop_menu();
                } else {
                    self.close_launcher();
                }
                true
            }
            _ => false,
        }
    }

    fn launcher_key(&mut self, ev: &KeyEvent) {
        match ev.key {
            Key::Escape => self.close_launcher(),
            Key::Enter => {
                let k = self.launcher.sel;
                if k < self.launcher.matches.len() {
                    self.launch(k);
                }
            }
            Key::Left => self.launcher.nav(-1, 0),
            Key::Right | Key::Tab => self.launcher.nav(1, 0),
            Key::Up => self.launcher.nav(0, -1),
            Key::Down => self.launcher.nav(0, 1),
            Key::Backspace => {
                if self.launcher.query.pop().is_some() {
                    self.launcher.sel = 0;
                    self.launcher.filter(&self.apps);
                }
            }
            _ => {
                if let Some(c) = ev.text.filter(|c| !c.is_control())
                    && self.launcher.query.chars().count() < MAX_QUERY {
                        self.launcher.query.push(c);
                        self.launcher.sel = 0;
                        self.launcher.filter(&self.apps);
                    }
            }
        }
        self.dirty_launcher();
    }
}

impl Engine {
    pub(crate) fn lock_session(&mut self) {
        self.close_all_popups();
        self.elevation.close();
        self.lock.state = SessionState::Locked;
        self.lock.password.clear();
        self.lock.error.clear();
        self.lock.show_pw = false;
        self.lock.dirty = true;
        self.damage_all();
        self.actions.push_back(HostAction::LockSession);
    }

    fn lock_press(&mut self) {
        let kbd_layout = self.kbd.layout();
        let hit = self.lock.hit(self.pointer, self.screen, &self.look, &mut self.glyphs, self.language, kbd_layout);
        match hit {
            Some(LockHit::TogglePw) => {
                self.lock.show_pw = !self.lock.show_pw;
                self.lock.dirty = true;
                self.damage_all();
            }
            Some(LockHit::Submit) => self.submit_login(),
            Some(LockHit::UserChip(i)) => {
                self.lock.select_user_index(i);
                self.damage_all();
            }
            Some(LockHit::LayoutBtn) => {
                let next = match self.kbd.layout() {
                    Layout::Latam => Layout::Us,
                    Layout::Us | Layout::Fr => Layout::Latam,
                };
                self.kbd.set_layout(next);
                self.lock.dirty = true;
                self.panel.dirty = true;
                self.damage_all();
                let code = match next {
                    Layout::Us => "us",
                    Layout::Latam => "latam",
                    Layout::Fr => "fr",
                };
                self.actions.push_back(HostAction::SettingChanged {
                    setting: maxos_proto::Setting::Layout(String::from(code)),
                });
            }
            Some(LockHit::RestartBtn) => self.actions.push_back(HostAction::Reboot),
            Some(LockHit::PowerOffBtn) => self.actions.push_back(HostAction::PowerOff),
            Some(LockHit::PasswordBox) | None => {}
        }
    }

    fn submit_login(&mut self) {
        let Some(u) = self.lock.selected_user().cloned() else {
            return;
        };
        let pw = self.lock.password.clone();
        self.actions.push_back(HostAction::LoginAttempt {
            user_id: u.id,
            password: pw,
        });
    }

    fn elevation_press(&mut self) {
        let hit = self.elevation.hit(self.pointer, self.look.s);
        match hit {
            Some(ElevationHit::TogglePw) => {
                self.elevation.show_pw = !self.elevation.show_pw;
                self.elevation.dirty = true;
                self.damage.add(self.elevation.rect);
            }
            Some(ElevationHit::Cancel) => self.submit_elevation(false),
            Some(ElevationHit::Authorize) => self.submit_elevation(true),
            Some(ElevationHit::PasswordBox) | None => {}
        }
    }

    fn submit_elevation(&mut self, approved: bool) {
        let Some(req) = self.elevation.req.as_ref() else {
            return;
        };
        let id = req.id;
        let pw = if approved {
            self.elevation.password.clone()
        } else {
            String::new()
        };
        if !approved {
            self.close_elevation();
        }
        self.actions.push_back(HostAction::ElevationResponse {
            id,
            approved,
            password: pw,
        });
    }
}

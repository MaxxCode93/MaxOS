//! Login screen, lock screen (`Win+L`) and Admin elevation modal (Propuesta A & Propuesta D).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use maxos_gfx::{draw_text, draw_text_elided, measure, Canvas, Color, GlyphCache, Path, Point, Rect, Size, Surface, TextStyle};
use maxos_i18n::{tr, Lang};
use maxos_ui::{Icon, IconCache, Scale};

use crate::keymap::Layout;
use crate::look::Look;
use crate::shell::{civil_from_days, month_full_name, weekday_full_name};

/// Compositor session state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionState {
    /// Initial login / user selection screen (no desktop windows visible).
    Login,
    /// Normal desktop session.
    #[default]
    Active,
    /// Screen locked (`Win+L` or menu); preserves running windows underneath.
    Locked,
}

/// Summary of a user account shown in the login/lock screen and launcher footer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionUser {
    /// Numeric user ID (`>= 1`).
    pub id: u16,
    /// Login username (lowercase).
    pub username: String,
    /// Human-readable display name.
    pub display_name: String,
    /// True for `Admin` role, false for `Standard`.
    pub is_admin: bool,
    /// True when the account has a password set.
    pub has_password: bool,
}

impl SessionUser {
    /// Two-character uppercase initials for the circular avatar.
    pub fn initials(&self) -> String {
        let src = if self.display_name.trim().is_empty() {
            self.username.as_str()
        } else {
            self.display_name.as_str()
        };
        let mut out = String::new();
        for ch in src.trim().chars().take(2) {
            for up in ch.to_uppercase() {
                out.push(up);
            }
        }
        if out.is_empty() {
            out.push_str("AD");
        }
        out
    }
}

/// Request from the host to open the Admin elevation modal (Propuesta D).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElevationRequest {
    /// Opaque request ID echoed back in [`crate::HostAction::ElevationResponse`].
    pub id: u64,
    /// Requesting application name (e.g. `"Ajustes"`).
    pub app_name: String,
    /// Capability identifier (e.g. `"CAP_NET_ADMIN"`).
    pub capability: String,
    /// Human-readable description of the privileged action.
    pub description: String,
}

/// Interactive hit targets on the login / lock screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LockHit {
    PasswordBox,
    TogglePw,
    Submit,
    UserChip(usize),
    LayoutBtn,
    RestartBtn,
    PowerOffBtn,
}

/// Interactive hit targets on the elevation modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ElevationHit {
    PasswordBox,
    TogglePw,
    Cancel,
    Authorize,
}

pub(crate) struct LockScreen {
    pub state: SessionState,
    pub users: Vec<SessionUser>,
    pub selected: usize,
    pub active_user_id: u16,
    pub password: String,
    pub show_pw: bool,
    pub error: String,
    pub hover: Option<LockHit>,
    pub dirty: bool,
    pub cache: Surface<'static>,
    pub last_clock_min: Option<i64>,
}

struct LockLayout {
    card: Rect,
    avatar: Rect,
    input_row: Rect,
    eye_btn: Rect,
    go_btn: Rect,
    chips: Vec<Rect>,
    layout_btn: Rect,
    caps_pill: Rect,
    restart_btn: Rect,
    power_btn: Rect,
}

impl LockScreen {
    pub fn new() -> Self {
        Self {
            state: SessionState::Active,
            users: Vec::new(),
            selected: 0,
            active_user_id: 1,
            password: String::new(),
            show_pw: false,
            error: String::new(),
            hover: None,
            dirty: true,
            cache: Surface::new(0, 0),
            last_clock_min: None,
        }
    }

    pub fn active_user(&self) -> Option<&SessionUser> {
        self.users
            .iter()
            .find(|u| u.id == self.active_user_id)
            .or_else(|| self.users.get(self.selected))
    }

    pub fn selected_user(&self) -> Option<&SessionUser> {
        if self.state == SessionState::Locked {
            self.active_user()
        } else {
            self.users.get(self.selected).or_else(|| self.users.first())
        }
    }

    pub fn select_user_index(&mut self, idx: usize) {
        if idx < self.users.len() && self.selected != idx {
            self.selected = idx;
            self.password.clear();
            self.error.clear();
            self.show_pw = false;
            self.dirty = true;
        }
    }

    pub fn push_char(&mut self, ch: char) {
        if self.password.len() < 128 && !ch.is_control() {
            self.password.push(ch);
            self.error.clear();
            self.dirty = true;
        }
    }

    pub fn backspace(&mut self) {
        if self.password.pop().is_some() {
            self.error.clear();
            self.dirty = true;
        }
    }

    fn layout(&self, screen: Size, look: &Look, _g: &mut GlyphCache, _lang: Lang, kbd: Layout) -> LockLayout {
        let px = |v: i32| look.px(v);
        let pxf = |v: f32| look.pxf(v);
        let card_w = px(340).min(screen.w - px(32));
        let has_err = !self.error.is_empty();
        let card_h = px(252) + if has_err { px(18) } else { 0 };
        let show_switcher = self.state == SessionState::Login && self.users.len() > 1;
        let clock_h = px(96);
        let gap = px(18);
        let sw_h = if show_switcher { px(34) } else { 0 };
        let total_h = clock_h + gap + card_h + if show_switcher { gap + sw_h } else { 0 };
        let top_y = ((screen.h - px(52) - total_h) / 2).max(px(20));

        let card_x = (screen.w - card_w) / 2;
        let card_y = top_y + clock_h + gap;
        let card = Rect::new(card_x, card_y, card_w, card_h);

        let av = px(64);
        let avatar = Rect::new(card_x + (card_w - av) / 2, card_y + px(22), av, av);

        let pad = px(22);
        let row_w = card_w - 2 * pad;
        let row_h = px(38);
        let row_y = card_y + px(154);
        let input_row = Rect::new(card_x + pad, row_y, row_w, row_h);

        let go_w = px(34);
        let go_h = row_h - px(10);
        let go_btn = Rect::new(input_row.right() - px(5) - go_w, row_y + px(5), go_w, go_h);
        let eye_w = px(28);
        let eye_btn = Rect::new(go_btn.x - px(4) - eye_w, row_y + px(5), eye_w, go_h);

        let mut chips = Vec::new();
        if show_switcher {
            let chip_ts = TextStyle::new(look.ui.fonts.ui, pxf(12.0), look.ui.colors.text);
            let mut widths = Vec::with_capacity(self.users.len());
            let mut sum_w = 0i32;
            let cg = px(8);
            for u in &self.users {
                let tw = measure(&chip_ts, &u.display_name) as i32;
                let w = px(6 + 20 + 7) + tw + px(12);
                widths.push(w);
                sum_w += w;
            }
            sum_w += cg * (self.users.len().saturating_sub(1) as i32);
            let mut cx = (screen.w - sum_w) / 2;
            let cy = card.bottom() + gap;
            for w in widths {
                chips.push(Rect::new(cx, cy, w, px(30)));
                cx += w + cg;
            }
        }

        let tray_y = screen.h - px(16 + 30);
        let tray_ts = TextStyle::new(look.ui.fonts.ui, pxf(12.0), look.ui.colors.text);
        let kbd_label = match kbd {
            Layout::Latam => "LATAM \u{00B7} ES",
            Layout::Us => "US \u{00B7} EN",
            Layout::Fr => "FR \u{00B7} AZERTY",
        };
        let layout_w = px(34) + measure(&tray_ts, kbd_label) as i32 + px(14);
        let layout_btn = Rect::new(px(20), tray_y, layout_w, px(30));

        let u = self.selected_user();
        let caps_txt = if u.is_some_and(|u| u.is_admin) {
            tr("Capabilities: Admin (full)")
        } else {
            tr("Capabilities: Standard (HOME only)")
        };
        let caps_w = px(30) + measure(&tray_ts, caps_txt) as i32 + px(14);
        let caps_pill = Rect::new(layout_btn.right() + px(8), tray_y, caps_w, px(30));

        let pwr_txt = tr("Shut down");
        let rst_txt = tr("Restart");
        let pwr_w = px(30) + measure(&tray_ts, pwr_txt) as i32 + px(14);
        let rst_w = px(30) + measure(&tray_ts, rst_txt) as i32 + px(14);
        let power_btn = Rect::new(screen.w - px(20) - pwr_w, tray_y, pwr_w, px(30));
        let restart_btn = Rect::new(power_btn.x - px(8) - rst_w, tray_y, rst_w, px(30));

        LockLayout {
            card,
            avatar,
            input_row,
            eye_btn,
            go_btn,
            chips,
            layout_btn,
            caps_pill,
            restart_btn,
            power_btn,
        }
    }

    pub fn hit(&self, p: Point, screen: Size, look: &Look, g: &mut GlyphCache, lang: Lang, kbd: Layout) -> Option<LockHit> {
        let lay = self.layout(screen, look, g, lang, kbd);
        if lay.go_btn.contains(p) {
            return Some(LockHit::Submit);
        }
        if lay.eye_btn.contains(p) {
            return Some(LockHit::TogglePw);
        }
        if lay.input_row.contains(p) {
            return Some(LockHit::PasswordBox);
        }
        for (i, r) in lay.chips.iter().enumerate() {
            if r.contains(p) {
                return Some(LockHit::UserChip(i));
            }
        }
        if lay.layout_btn.contains(p) {
            return Some(LockHit::LayoutBtn);
        }
        if lay.restart_btn.contains(p) {
            return Some(LockHit::RestartBtn);
        }
        if lay.power_btn.contains(p) {
            return Some(LockHit::PowerOffBtn);
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        screen: Size,
        look: &Look,
        g: &mut GlyphCache,
        icons: &mut IconCache,
        wall_secs: Option<i64>,
        tz_minutes: i32,
        clock_24h: bool,
        lang: Lang,
        kbd: Layout,
    ) {
        self.dirty = false;
        if self.cache.size() != screen {
            self.cache = Surface::new(screen.w, screen.h);
        }
        let lay = self.layout(screen, look, g, lang, kbd);
        let user = self.selected_user().cloned().unwrap_or(SessionUser {
            id: 1,
            username: String::from("admin"),
            display_name: String::from("Admin"),
            is_admin: true,
            has_password: false,
        });
        let users = self.users.clone();
        let selected = self.selected;
        let state = self.state;
        let password = self.password.clone();
        let show_pw = self.show_pw;
        let error = self.error.clone();
        let hover = self.hover;
        let last_min = wall_secs.map(|ws| (ws + (tz_minutes as i64) * 60).div_euclid(60));
        self.last_clock_min = last_min;
        let mut c = self.cache.canvas();
        let px = |v: i32| look.px(v);
        let pxf = |v: f32| look.pxf(v);
        let colors = look.ui.colors;

        // 1. Obsidian Aurora / Daylight Mist atmospheric backdrop.
        draw_aurora_backdrop(&mut c, screen, look);

        // 2. Centered MaxOS 'M' + turquoise node watermark (14% opacity).
        draw_m_watermark(&mut c, screen, look);

        // 3. Hero clock & date above the card.
        let mut time_buf = String::new();
        let mut date_buf = String::new();
        if let Some(ws) = wall_secs {
            let local = ws + (tz_minutes as i64) * 60;
            let days = local.div_euclid(86_400);
            let rem = local.rem_euclid(86_400);
            let h24 = (rem / 3600) as u32;
            let m = ((rem % 3600) / 60) as u32;
            if clock_24h {
                let _ = write!(time_buf, "{h24:02}:{m:02}");
            } else {
                let h12 = match h24 % 12 {
                    0 => 12,
                    v => v,
                };
                let ampm = if h24 < 12 { "AM" } else { "PM" };
                let _ = write!(time_buf, "{h12}:{m:02} {ampm}");
            }
            let (_y, mo, d) = civil_from_days(days);
            let sub = if state == SessionState::Locked {
                tr("Session locked")
            } else {
                tr("Sign in")
            };
            let _ = write!(
                date_buf,
                "{}, {} {} \u{00B7} {}",
                weekday_full_name(days),
                d,
                month_full_name(mo),
                sub
            );
        } else {
            time_buf.push_str("MaxOS");
            date_buf.push_str(if state == SessionState::Locked {
                tr("Session locked")
            } else {
                tr("Sign in")
            });
        }

        let clock_top = lay.card.y - px(18 + 88);
        let time_ts = TextStyle::new(look.ui.fonts.ui, pxf(52.0), colors.text);
        let tw = measure(&time_ts, &time_buf) as i32;
        let tlm = time_ts.line_metrics();
        draw_text(&mut c, g, &time_ts, Point::new((screen.w - tw) / 2, clock_top + tlm.ascent as i32), &time_buf);

        let date_ts = TextStyle::new(look.ui.fonts.ui, pxf(14.0), colors.text_dim);
        let dw = measure(&date_ts, &date_buf) as i32;
        let dlm = date_ts.line_metrics();
        draw_text(
            &mut c,
            g,
            &date_ts,
            Point::new((screen.w - dw) / 2, clock_top + px(62) + dlm.ascent as i32),
            &date_buf,
        );

        // 4. Translucent central card (radius 12 px) + soft shadow.
        let card_r = look.ui.radius_large;
        let sh_col = if look.dark { Color::rgba(0, 0, 0, 120) } else { Color::rgba(15, 23, 42, 42) };
        c.fill_rounded_rect(lay.card.translate(0, px(8)).outset(px(3)), card_r + pxf(3.0), sh_col.fade(90));
        let card_bg = if look.dark {
            Color::rgba(21, 28, 34, 224)
        } else {
            Color::rgba(255, 255, 255, 228)
        };
        c.fill_rounded_rect(lay.card, card_r, card_bg);
        c.stroke_rounded_rect(lay.card, card_r, look.line as f32, look.popup_border);


        // 5. Circular avatar with initials.
        draw_avatar(&mut c, g, look, lay.avatar, &user.initials(), user.is_admin, pxf(22.0));

        // 6. Display name & role badge.
        let name_ts = TextStyle::new(look.ui.fonts.ui, pxf(17.0), colors.text);
        let nw = measure(&name_ts, &user.display_name) as i32;
        let nlm = name_ts.line_metrics();
        draw_text(
            &mut c,
            g,
            &name_ts,
            Point::new(lay.card.x + (lay.card.w - nw) / 2, lay.avatar.bottom() + px(12) + nlm.ascent as i32),
            &user.display_name,
        );

        let role_txt = if user.is_admin { tr("Admin") } else { tr("Standard") };
        let badge_fg = if user.is_admin { colors.accent } else { colors.text_dim };
        let badge_bg = if user.is_admin {
            colors.accent.fade(if look.dark { 28 } else { 22 })
        } else {
            colors.control
        };
        let badge_ts = TextStyle::new(look.ui.fonts.ui, pxf(10.5), badge_fg);
        let bw = measure(&badge_ts, role_txt) as i32 + px(16);
        let bh = px(20);
        let badge_r = Rect::new(lay.card.x + (lay.card.w - bw) / 2, lay.avatar.bottom() + px(38), bw, bh);
        c.fill_rounded_rect(badge_r, bh as f32 * 0.5, badge_bg);
        c.stroke_rounded_rect(badge_r, bh as f32 * 0.5, look.line as f32, colors.border);
        let btw = measure(&badge_ts, role_txt) as i32;
        draw_text(
            &mut c,
            g,
            &badge_ts,
            Point::new(badge_r.x + (badge_r.w - btw) / 2, badge_r.y + baseline_in(&badge_ts, bh)),
            role_txt,
        );

        // 7. Password input row.
        draw_password_row(
            &mut c,
            g,
            icons,
            look,
            lay.input_row,
            lay.eye_btn,
            Some(lay.go_btn),
            &password,
            show_pw,
            if user.has_password { tr("Password\u{2026}") } else { tr("No password \u{2014} press Enter") },
            hover == Some(LockHit::TogglePw),
            hover == Some(LockHit::Submit),
        );

        // 8. Error message (if any).
        if !error.is_empty() {
            let err_ts = TextStyle::new(look.ui.fonts.ui, pxf(12.0), colors.danger);
            let elm = err_ts.line_metrics();
            let ew = measure(&err_ts, &error) as i32;
            let ex = lay.card.x + ((lay.card.w - ew) / 2).max(px(16));
            draw_text_elided(
                &mut c,
                g,
                &err_ts,
                Point::new(ex, lay.input_row.bottom() + px(8) + elm.ascent as i32),
                &error,
                (lay.card.w - px(32)) as f32,
            );
        }

        // 9. Horizontal user switcher chips (Login mode with >= 2 users).
        for (i, (u, r)) in users.iter().zip(lay.chips.iter()).enumerate() {
            let active = i == selected;
            let hov = hover == Some(LockHit::UserChip(i));
            let bg = if active {
                colors.accent.fade(if look.dark { 32 } else { 26 })
            } else if hov {
                colors.control_hover
            } else {
                colors.control
            };
            let brd = if active { colors.accent } else { colors.border };
            c.fill_rounded_rect(*r, r.h as f32 * 0.5, bg);
            c.stroke_rounded_rect(*r, r.h as f32 * 0.5, look.line as f32, brd);
            let av_r = Rect::new(r.x + px(5), r.y + (r.h - px(20)) / 2, px(20), px(20));
            draw_avatar(&mut c, g, look, av_r, &u.initials(), u.is_admin, pxf(9.5));
            let cts = TextStyle::new(look.ui.fonts.ui, pxf(12.0), if active { colors.text } else { colors.text_dim });
            draw_text(
                &mut c,
                g,
                &cts,
                Point::new(av_r.right() + px(7), r.y + baseline_in(&cts, r.h)),
                &u.display_name,
            );
        }

        // 10. Bottom tray pills.
        let kbd_label = match kbd {
            Layout::Latam => "LATAM \u{00B7} ES",
            Layout::Us => "US \u{00B7} EN",
            Layout::Fr => "FR \u{00B7} AZERTY",
        };
        draw_tray_pill(
            &mut c,
            g,
            icons,
            look,
            lay.layout_btn,
            Icon::More,
            kbd_label,
            hover == Some(LockHit::LayoutBtn),
        );
        let caps_txt = if user.is_admin {
            tr("Capabilities: Admin (full)")
        } else {
            tr("Capabilities: Standard (HOME only)")
        };
        draw_tray_pill(&mut c, g, icons, look, lay.caps_pill, Icon::Lock, caps_txt, false);
        draw_tray_pill(
            &mut c,
            g,
            icons,
            look,
            lay.restart_btn,
            Icon::Refresh,
            tr("Restart"),
            hover == Some(LockHit::RestartBtn),
        );
        draw_tray_pill(
            &mut c,
            g,
            icons,
            look,
            lay.power_btn,
            Icon::Power,
            tr("Shut down"),
            hover == Some(LockHit::PowerOffBtn),
        );
    }
}

pub(crate) struct ElevationModal {
    pub open: bool,
    pub req: Option<ElevationRequest>,
    pub password: String,
    pub show_pw: bool,
    pub error: String,
    pub hover: Option<ElevationHit>,
    pub dirty: bool,
    pub rect: Rect,
    pub cache: Surface<'static>,
}

impl ElevationModal {
    pub fn new() -> Self {
        Self {
            open: false,
            req: None,
            password: String::new(),
            show_pw: false,
            error: String::new(),
            hover: None,
            dirty: true,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
        }
    }

    pub fn open(&mut self, req: ElevationRequest, screen: Size, s: Scale) {
        self.open = true;
        self.req = Some(req);
        self.password.clear();
        self.show_pw = false;
        self.error.clear();
        self.hover = None;
        self.place(screen, s);
        self.dirty = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.req = None;
        self.password.clear();
        self.error.clear();
        self.hover = None;
        self.dirty = true;
    }

    pub fn place(&mut self, screen: Size, s: Scale) {
        let w = s.px(388).min(screen.w - s.px(32));
        let h = s.px(236);
        self.rect = Rect::new((screen.w - w) / 2, (screen.h - h) / 2, w, h);
    }

    fn layout(&self, s: Scale) -> (Rect, Rect, Rect, Rect) {
        let px = |v: i32| s.px(v);
        let pad = px(20);
        let w = self.rect.w;
        let h = self.rect.h;
        let input_row = Rect::new(pad, px(118), w - 2 * pad, px(38));
        let eye_btn = Rect::new(input_row.right() - px(34), input_row.y + px(5), px(28), px(28));
        let btn_h = px(32);
        let btn_y = h - pad - btn_h;
        let auth_w = px(108);
        let cancel_w = px(96);
        let auth_btn = Rect::new(w - pad - auth_w, btn_y, auth_w, btn_h);
        let cancel_btn = Rect::new(auth_btn.x - px(8) - cancel_w, btn_y, cancel_w, btn_h);
        (input_row, eye_btn, cancel_btn, auth_btn)
    }

    pub fn hit(&self, p: Point, s: Scale) -> Option<ElevationHit> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        let (input_row, eye_btn, cancel_btn, auth_btn) = self.layout(s);
        if auth_btn.contains(l) {
            Some(ElevationHit::Authorize)
        } else if cancel_btn.contains(l) {
            Some(ElevationHit::Cancel)
        } else if eye_btn.contains(l) {
            Some(ElevationHit::TogglePw)
        } else if input_row.contains(l) {
            Some(ElevationHit::PasswordBox)
        } else {
            None
        }
    }

    pub fn push_char(&mut self, ch: char) {
        if self.password.len() < 128 && !ch.is_control() {
            self.password.push(ch);
            self.error.clear();
            self.dirty = true;
        }
    }

    pub fn backspace(&mut self) {
        if self.password.pop().is_some() {
            self.error.clear();
            self.dirty = true;
        }
    }

    pub fn render(&mut self, look: &Look, g: &mut GlyphCache, icons: &mut IconCache) {
        self.dirty = false;
        let size = self.rect.size();
        if self.cache.size() != size {
            self.cache = Surface::new(size.w, size.h);
        }
        let Some(req) = self.req.as_ref() else {
            return;
        };
        let (input_row, eye_btn, cancel_btn, auth_btn) = self.layout(look.s);
        let px = |v: i32| look.px(v);
        let pxf = |v: f32| look.pxf(v);
        let colors = look.ui.colors;
        let mut c = self.cache.canvas();
        c.clear(Color::TRANSPARENT);

        let full = Rect::new(0, 0, size.w, size.h);
        c.fill_rounded_rect(full, look.ui.radius_large, colors.surface);
        c.stroke_rounded_rect(full, look.ui.radius_large, pxf(1.5), colors.accent);

        let pad = px(20);
        let badge = Rect::new(pad, pad, px(36), px(36));
        c.fill_circle(
            badge.x as f32 + badge.w as f32 * 0.5,
            badge.y as f32 + badge.h as f32 * 0.5,
            badge.w as f32 * 0.5,
            colors.accent,
        );
        icons.draw_centered(&mut c, Icon::Lock, badge, px(18), colors.on_accent);

        let title_ts = TextStyle::new(look.ui.fonts.ui, pxf(15.0), colors.text);
        let tlm = title_ts.line_metrics();
        draw_text_elided(
            &mut c,
            g,
            &title_ts,
            Point::new(badge.right() + px(10), pad + tlm.ascent as i32 + px(1)),
            tr("Administrator authorization"),
            (size.w - badge.right() - pad - px(10)) as f32,
        );

        let sub = format!("{}: {}", req.app_name, req.capability);
        let sub_ts = TextStyle::new(look.ui.fonts.ui, pxf(12.0), colors.text_dim);
        let slm = sub_ts.line_metrics();
        draw_text_elided(
            &mut c,
            g,
            &sub_ts,
            Point::new(badge.right() + px(10), pad + px(21) + slm.ascent as i32),
            &sub,
            (size.w - badge.right() - pad - px(10)) as f32,
        );

        let prompt_ts = TextStyle::new(look.ui.fonts.ui, pxf(12.5), colors.text_dim);
        let plm = prompt_ts.line_metrics();
        draw_text_elided(
            &mut c,
            g,
            &prompt_ts,
            Point::new(pad, px(76) + plm.ascent as i32),
            tr("Enter the Admin password to authorize this action:"),
            (size.w - 2 * pad) as f32,
        );

        draw_password_row(
            &mut c,
            g,
            icons,
            look,
            input_row,
            eye_btn,
            None,
            &self.password,
            self.show_pw,
            tr("Admin password\u{2026}"),
            self.hover == Some(ElevationHit::TogglePw),
            false,
        );

        if !self.error.is_empty() {
            let err_ts = TextStyle::new(look.ui.fonts.ui, pxf(12.0), colors.danger);
            let elm = err_ts.line_metrics();
            draw_text_elided(
                &mut c,
                g,
                &err_ts,
                Point::new(pad, input_row.bottom() + px(6) + elm.ascent as i32),
                &self.error,
                (size.w - 2 * pad) as f32,
            );
        }

        let cancel_bg = if self.hover == Some(ElevationHit::Cancel) {
            colors.control_hover
        } else {
            colors.control
        };
        c.fill_rounded_rect(cancel_btn, look.ui.radius, cancel_bg);
        c.stroke_rounded_rect(cancel_btn, look.ui.radius, look.line as f32, colors.border);
        let cts = TextStyle::new(look.ui.fonts.ui, pxf(13.0), colors.text);
        let cw = measure(&cts, tr("Cancel")) as i32;
        draw_text(
            &mut c,
            g,
            &cts,
            Point::new(cancel_btn.x + (cancel_btn.w - cw) / 2, cancel_btn.y + baseline_in(&cts, cancel_btn.h)),
            tr("Cancel"),
        );

        let auth_bg = if self.hover == Some(ElevationHit::Authorize) {
            colors.accent.fade(225)
        } else {
            colors.accent
        };
        c.fill_rounded_rect(auth_btn, look.ui.radius, auth_bg);
        let ats = TextStyle::new(look.ui.fonts.ui, pxf(13.0), colors.on_accent);
        let aw = measure(&ats, tr("Authorize")) as i32;
        draw_text(
            &mut c,
            g,
            &ats,
            Point::new(auth_btn.x + (auth_btn.w - aw) / 2, auth_btn.y + baseline_in(&ats, auth_btn.h)),
            tr("Authorize"),
        );
    }
}

fn baseline_in(ts: &TextStyle, h: i32) -> i32 {
    let lm = ts.line_metrics();
    ((h - (lm.ascent - lm.descent) as i32) / 2) + lm.ascent as i32
}

fn draw_aurora_backdrop(c: &mut Canvas<'_>, screen: Size, look: &Look) {
    let (top, mid, bot) = if look.dark {
        (Color::rgb(19, 34, 43), Color::rgb(11, 15, 20), Color::rgb(7, 10, 14))
    } else {
        (Color::rgb(244, 251, 251), Color::rgb(220, 236, 235), Color::rgb(197, 222, 220))
    };
    let h = screen.h.max(1);
    for y in 0..h {
        let t = (y as f32) / (h as f32);
        let col = if t < 0.55 {
            lerp_color(top, mid, t / 0.55)
        } else {
            lerp_color(mid, bot, (t - 0.55) / 0.45)
        };
        c.fill_rect(Rect::new(0, y, screen.w, 1), col);
    }
}

fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 { ((x as f32) + ((y as f32) - (x as f32)) * t + 0.5) as u8 };
    Color::rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn draw_m_watermark(c: &mut Canvas<'_>, screen: Size, look: &Look) {
    let cx = screen.w as f32 * 0.5;
    let cy = screen.h as f32 * 0.5;
    let s = look.pxf(1.55);
    let col = look.ui.colors.accent.fade(if look.dark { 36 } else { 32 });
    let mut p = Path::new();
    p.move_to(cx - 88.0 * s, cy + 56.0 * s);
    p.line_to(cx - 88.0 * s, cy - 56.0 * s);
    p.line_to(cx, cy + 12.0 * s);
    p.line_to(cx + 88.0 * s, cy - 56.0 * s);
    p.line_to(cx + 88.0 * s, cy + 56.0 * s);
    c.stroke_path(&p, 10.0 * s, col);
    c.fill_circle(cx, cy + 12.0 * s, 14.0 * s, col);
}

pub(crate) fn draw_avatar(
    c: &mut Canvas<'_>,
    g: &mut GlyphCache,
    look: &Look,
    r: Rect,
    initials: &str,
    is_admin: bool,
    font_pt: f32,
) {
    let bg = if is_admin {
        look.ui.colors.accent
    } else {
        Color::rgb(99, 102, 241)
    };
    let cx = r.x as f32 + r.w as f32 * 0.5;
    let cy = r.y as f32 + r.h as f32 * 0.5;
    let rad = r.w.min(r.h) as f32 * 0.5;
    c.fill_circle(cx, cy, rad, bg);
    let fg = if is_admin { look.ui.colors.on_accent } else { Color::WHITE };
    let ts = TextStyle::new(look.ui.fonts.ui, font_pt, fg);
    let tw = measure(&ts, initials) as i32;
    draw_text(
        c,
        g,
        &ts,
        Point::new(r.x + (r.w - tw) / 2, r.y + baseline_in(&ts, r.h)),
        initials,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_password_row(
    c: &mut Canvas<'_>,
    g: &mut GlyphCache,
    icons: &mut IconCache,
    look: &Look,
    row: Rect,
    eye_btn: Rect,
    go_btn: Option<Rect>,
    password: &str,
    show_pw: bool,
    placeholder: &str,
    eye_hover: bool,
    go_hover: bool,
) {
    let px = |v: i32| look.px(v);
    let pxf = |v: f32| look.pxf(v);
    let colors = look.ui.colors;
    c.fill_rounded_rect(row, look.ui.radius, colors.input);
    c.stroke_rounded_rect(row, look.ui.radius, pxf(1.5), colors.accent);

    let text_x = row.x + px(12);
    let text_max_w = (eye_btn.x - px(4) - text_x).max(px(40));
    if password.is_empty() {
        let ph_ts = TextStyle::new(look.ui.fonts.ui, pxf(12.5), colors.text_dim);
        draw_text_elided(
            c,
            g,
            &ph_ts,
            Point::new(text_x, row.y + baseline_in(&ph_ts, row.h)),
            placeholder,
            text_max_w as f32,
        );
        c.fill_rect(Rect::new(text_x, row.y + px(9), px(2), row.h - px(18)), colors.accent);
    } else {
        let shown = if show_pw {
            String::from(password)
        } else {
            "\u{2022}".repeat(password.chars().count())
        };
        let ts = TextStyle::new(look.ui.fonts.ui, pxf(14.0), colors.text);
            let tw = (measure(&ts, &shown) as i32).min(text_max_w - px(4));
        draw_text_elided(
            c,
            g,
            &ts,
            Point::new(text_x, row.y + baseline_in(&ts, row.h)),
            &shown,
            text_max_w as f32,
        );
        c.fill_rect(Rect::new(text_x + tw + px(2), row.y + px(9), px(2), row.h - px(18)), colors.accent);
    }

    if eye_hover {
        c.fill_rounded_rect(eye_btn, pxf(6.0), colors.control_hover);
    }
    icons.draw_centered(c, Icon::Eye, eye_btn, px(16), if show_pw { colors.accent } else { colors.text_dim });

    if let Some(go) = go_btn {
        let bg = if go_hover { colors.accent.fade(225) } else { colors.accent };
        c.fill_rounded_rect(go, pxf(6.0), bg);
        icons.draw_centered(c, Icon::ArrowRight, go, px(16), colors.on_accent);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tray_pill(
    c: &mut Canvas<'_>,
    g: &mut GlyphCache,
    icons: &mut IconCache,
    look: &Look,
    r: Rect,
    icon: Icon,
    label: &str,
    hover: bool,
) {
    let px = |v: i32| look.px(v);
    let pxf = |v: f32| look.pxf(v);
    let colors = look.ui.colors;
    let bg = if look.dark {
        Color::rgba(21, 28, 34, 215)
    } else {
        Color::rgba(255, 255, 255, 215)
    };
    c.fill_rounded_rect(r, look.ui.radius, bg);
    c.stroke_rounded_rect(r, look.ui.radius, look.line as f32, if hover { colors.accent } else { colors.border });
    let ir = Rect::new(r.x + px(8), r.y + (r.h - px(16)) / 2, px(16), px(16));
    icons.draw_centered(c, icon, ir, px(14), if hover { colors.accent } else { colors.text_dim });
    let ts = TextStyle::new(look.ui.fonts.ui, pxf(12.0), colors.text);
    draw_text(c, g, &ts, Point::new(ir.right() + px(6), r.y + baseline_in(&ts, r.h)), label);
}


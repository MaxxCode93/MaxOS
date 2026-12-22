//! profile: independent personal profile hub for the active MaxOS user.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use maxos_app::{Context, WindowOptions};
use maxos_gfx::{Color, GlyphCache, Path, Point, Rect, TextStyle, draw_text, measure};
use maxos_i18n::{tr, tr_fmt};
use maxos_rt::env;
use maxos_rt::process::Command;
use maxos_ui::*;

maxos_rt::entry!(main);

#[derive(Clone)]
enum Msg {
    OpenHome,
    OpenAppearance,
    SaveDisplayName,
    ApplyPassword,
    ClearPassword,
    Refresh,
    ProfileInfo {
        username: String,
        display_name: String,
        home: String,
        is_admin: bool,
        has_password: bool,
    },
    ProfileResult {
        ok: bool,
        code: u8,
    },
}

#[derive(Clone)]
struct ProfileState {
    username: String,
    display_name: String,
    home: String,
    is_admin: bool,
    has_password: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingOp {
    None,
    SaveName,
    SetPw,
    ClearPw,
}

struct Ids {
    hero: WidgetId,
    name_field: WidgetId,
    pw_status: WidgetId,
    pw_current: WidgetId,
    pw_field: WidgetId,
    pw_confirm: WidgetId,
    pw_clear_btn: WidgetId,
    ok_msg: WidgetId,
    err_msg: WidgetId,
}

struct ProfileApp {
    cx: Context<Msg>,
    ids: Ids,
    state: ProfileState,
    pending: PendingOp,
}

fn initials_of(u: &ProfileState) -> String {
    let src = if u.display_name.trim().is_empty() {
        u.username.as_str()
    } else {
        u.display_name.as_str()
    };
    let mut out = String::new();
    for ch in src.trim().chars().take(2) {
        for up in ch.to_uppercase() {
            out.push(up);
        }
    }
    if out.is_empty() {
        out.push_str("US");
    }
    out
}

fn draw_hero(c: &mut Canvas<'_>, size: Size, t: &Theme, g: &mut GlyphCache, user: &ProfileState) {
    let px = |v: i32| t.px(v);
    let pxf = |v: f32| t.pxf(v);
    let colors = t.colors;
    let w = size.w;
    let h = size.h;
    let r = t.radius_large;

    // Atmospheric card background
    let bg = if t.dark { Color::rgb(17, 25, 32) } else { Color::rgb(236, 246, 245) };
    let full = Rect::new(0, 0, w, h);
    c.fill_rounded_rect(full, r, bg);
    c.stroke_rounded_rect(full, r, t.line() as f32, colors.border_strong);

    // Subtle geometric M + turquoise node motif on the right
    let mx = (w - px(52)) as f32;
    let my = (h / 2) as f32;
    let ms = pxf(0.36);
    let mcol = colors.accent.fade(if t.dark { 42 } else { 36 });
    let mut mp = Path::new();
    mp.move_to(mx - 88.0 * ms, my + 56.0 * ms);
    mp.line_to(mx - 88.0 * ms, my - 56.0 * ms);
    mp.line_to(mx, my + 12.0 * ms);
    mp.line_to(mx + 88.0 * ms, my - 56.0 * ms);
    mp.line_to(mx + 88.0 * ms, my + 56.0 * ms);
    c.stroke_path(&mp, 8.0 * ms, mcol);
    c.fill_circle(mx, my + 12.0 * ms, 12.0 * ms, mcol);

    // Circular avatar with soft halo ring
    let av = px(64);
    let ax = px(18);
    let ay = (h - av) / 2;
    let cx = ax as f32 + av as f32 * 0.5;
    let cy = ay as f32 + av as f32 * 0.5;
    let rad = av as f32 * 0.5;
    let is_admin = user.is_admin;
    let av_bg = if is_admin { colors.accent } else { Color::rgb(99, 102, 241) };
    c.fill_circle(cx, cy, rad + pxf(4.0), av_bg.fade(42));
    c.fill_circle(cx, cy, rad, av_bg);

    let inits = initials_of(user);
    let fg = if is_admin { colors.on_accent } else { Color::WHITE };
    let its = TextStyle::new(t.fonts.ui, pxf(22.0), fg);
    let ilm = its.line_metrics();
    let iw = measure(&its, &inits) as i32;
    let ibase = ((av - (ilm.ascent - ilm.descent) as i32) / 2) + ilm.ascent as i32;
    draw_text(c, g, &its, Point::new(ax + (av - iw) / 2, ay + ibase), &inits);

    // Name, role pill & home path
    let tx = ax + av + px(16);
    let dname = if user.display_name.is_empty() {
        user.username.as_str()
    } else {
        user.display_name.as_str()
    };
    let uname = user.username.as_str();
    let home = user.home.as_str();

    let nts = TextStyle::new(t.fonts.ui, pxf(18.0), colors.text);
    let nlm = nts.line_metrics();
    draw_text(c, g, &nts, Point::new(tx, ay + px(4) + nlm.ascent as i32), dname);

    let role_txt = if is_admin { tr("Admin") } else { tr("Standard") };
    let nw = measure(&nts, dname) as i32;
    let rts = TextStyle::new(t.fonts.ui, pxf(10.5), if is_admin { colors.accent } else { colors.text_dim });
    let rw = measure(&rts, role_txt) as i32 + px(14);
    let rh = px(20);
    let rr = Rect::new(tx + nw + px(10), ay + px(6), rw, rh);
    if rr.right() < w - px(16) {
        let rbg = if is_admin { colors.accent.fade(28) } else { colors.control };
        c.fill_rounded_rect(rr, rh as f32 * 0.5, rbg);
        c.stroke_rounded_rect(rr, rh as f32 * 0.5, t.line() as f32, colors.border);
        let rlm = rts.line_metrics();
        let rtw = measure(&rts, role_txt) as i32;
        let rbase = ((rh - (rlm.ascent - rlm.descent) as i32) / 2) + rlm.ascent as i32;
        draw_text(c, g, &rts, Point::new(rr.x + (rr.w - rtw) / 2, rr.y + rbase), role_txt);
    }

    let sub = format!("@{uname} \u{00B7} {home}");
    let sts = TextStyle::new(t.fonts.ui, pxf(12.5), colors.text_dim);
    let slm = sts.line_metrics();
    draw_text(c, g, &sts, Point::new(tx, ay + px(34) + slm.ascent as i32), &sub);
}

impl ProfileApp {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>) -> Self {
        let mut ids = Ids {
            hero: WidgetId::default(),
            name_field: WidgetId::default(),
            pw_status: WidgetId::default(),
            pw_current: WidgetId::default(),
            pw_field: WidgetId::default(),
            pw_confirm: WidgetId::default(),
            pw_clear_btn: WidgetId::default(),
            ok_msg: WidgetId::default(),
            err_msg: WidgetId::default(),
        };

        cx.on_profile_info(|username, display_name, home, is_admin, has_password| Msg::ProfileInfo {
            username: String::from(username),
            display_name: String::from(display_name),
            home: String::from(home),
            is_admin,
            has_password,
        });
        cx.on_profile_result(|ok, code| Msg::ProfileResult { ok, code });
        cx.request_profile();

        ui.build(|b| {
            b.scroll().fill().children(|b| {
                b.column().padding(18).spacing(12).children(|b| {
                    b.canvas(Color::TRANSPARENT)
                        .height(98)
                        .fill()
                        .bind(&mut ids.hero);

                    // Quick shortcuts bar
                    b.row().spacing(8).children(|b| {
                        b.button(tr("Open Home Folder"))
                            .icon(Icon::Folder)
                            .on_click(Msg::OpenHome);
                        b.button(tr("Appearance"))
                            .icon(Icon::Sun)
                            .on_click(Msg::OpenAppearance);
                        b.spacer();
                        b.button(tr("Refresh"))
                            .icon(Icon::Refresh)
                            .on_click(Msg::Refresh);
                    });

                    // Display name card
                    b.card().spacing(8).children(|b| {
                        b.label(tr("Display name"));
                        b.label(tr("Shown on the login screen and Start menu."))
                            .small()
                            .dim();
                        b.row().spacing(8).children(|b| {
                            b.text_field("")
                                .placeholder(tr("Display name"))
                                .fill()
                                .bind(&mut ids.name_field);
                            b.button(tr("Save"))
                                .primary()
                                .on_click(Msg::SaveDisplayName);
                        });
                    });

                    // Password card
                    b.card().spacing(8).children(|b| {
                        b.row().spacing(8).align_items(Align::Center).children(|b| {
                            b.label(tr("Password")).fill();
                            b.label(tr("No password")).small().dim().bind(&mut ids.pw_status);
                        });
                        b.text_field("")
                            .placeholder(tr("Current password"))
                            .fill()
                            .visible(false)
                            .bind(&mut ids.pw_current);
                        b.row().spacing(8).children(|b| {
                            b.text_field("")
                                .placeholder(tr("New password"))
                                .fill()
                                .bind(&mut ids.pw_field);
                            b.text_field("")
                                .placeholder(tr("Confirm password"))
                                .fill()
                                .bind(&mut ids.pw_confirm);
                        });
                        b.row().spacing(8).children(|b| {
                            b.button(tr("Set password"))
                                .primary()
                                .on_click(Msg::ApplyPassword);
                            b.button(tr("Remove password"))
                                .on_click(Msg::ClearPassword)
                                .visible(false)
                                .bind(&mut ids.pw_clear_btn);
                        });
                    });

                    b.label("")
                        .small()
                        .tone(Tone::Accent)
                        .wrap()
                        .visible(false)
                        .bind(&mut ids.ok_msg);
                    b.label("")
                        .small()
                        .tone(Tone::Danger)
                        .wrap()
                        .visible(false)
                        .bind(&mut ids.err_msg);
                });
            });
        });

        let uname = env::user();
        let state = ProfileState {
            display_name: uname.clone(),
            username: uname,
            home: env::home(),
            is_admin: false,
            has_password: false,
        };
        let mut app = Self {
            cx: cx.clone(),
            ids,
            state,
            pending: PendingOp::None,
        };
        app.sync_ui(ui);
        app
    }

    fn sync_ui(&mut self, ui: &mut Ui<Msg>) {
        ui.set_text(self.ids.name_field, &self.state.display_name);
        if self.state.has_password {
            ui.set_text(self.ids.pw_status, tr("Password set"));
            ui.set_visible(self.ids.pw_current, true);
            ui.set_visible(self.ids.pw_clear_btn, true);
        } else {
            ui.set_text(self.ids.pw_status, tr("No password"));
            ui.set_visible(self.ids.pw_current, false);
            ui.set_visible(self.ids.pw_clear_btn, false);
        }
        let st = self.state.clone();
        ui.draw_canvas(self.ids.hero, |d| {
            let sz = d.size();
            draw_hero(&mut d.canvas, sz, d.theme, d.glyphs, &st);
        });
    }

    fn show_msg(&self, ui: &mut Ui<Msg>, text: &str, ok: bool) {
        ui.set_visible(self.ids.ok_msg, ok && !text.is_empty());
        ui.set_visible(self.ids.err_msg, !ok && !text.is_empty());
        ui.set_text(if ok { self.ids.ok_msg } else { self.ids.err_msg }, text);
    }
}

impl App for ProfileApp {
    type Msg = Msg;

    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        match msg {
            Msg::OpenHome => {
                let home = self.state.home.clone();
                let _ = Command::new("/Apps/files").arg(&home).spawn();
            }
            Msg::OpenAppearance => {
                let _ = Command::new("/Apps/settings").arg("--page").arg("0").spawn();
            }
            Msg::Refresh => {
                self.cx.request_profile();
                self.show_msg(ui, "", true);
            }
            Msg::SaveDisplayName => {
                let name = String::from(ui.text(self.ids.name_field).trim());
                self.pending = PendingOp::SaveName;
                self.cx.set_own_display_name(&name);
            }
            Msg::ApplyPassword => {
                let cur = if self.state.has_password {
                    String::from(ui.text(self.ids.pw_current))
                } else {
                    String::new()
                };
                let p1 = String::from(ui.text(self.ids.pw_field));
                let p2 = String::from(ui.text(self.ids.pw_confirm));
                if self.state.has_password && cur.is_empty() {
                    self.show_msg(ui, tr("Enter your current password."), false);
                    return;
                }
                if p1.is_empty() {
                    self.show_msg(ui, tr("Enter a non-empty password."), false);
                    return;
                }
                if p1 != p2 {
                    self.show_msg(ui, tr("Passwords do not match."), false);
                    return;
                }
                self.pending = PendingOp::SetPw;
                self.cx.change_own_password(&cur, &p1);
            }
            Msg::ClearPassword => {
                let cur = if self.state.has_password {
                    String::from(ui.text(self.ids.pw_current))
                } else {
                    String::new()
                };
                if self.state.has_password && cur.is_empty() {
                    self.show_msg(ui, tr("Enter your current password."), false);
                    return;
                }
                self.pending = PendingOp::ClearPw;
                self.cx.change_own_password(&cur, "");
            }
            Msg::ProfileInfo {
                username,
                display_name,
                home,
                is_admin,
                has_password,
            } => {
                self.state = ProfileState {
                    username,
                    display_name,
                    home,
                    is_admin,
                    has_password,
                };
                self.sync_ui(ui);
            }
            Msg::ProfileResult { ok, code } => {
                let op = self.pending;
                self.pending = PendingOp::None;
                if ok {
                    match op {
                        PendingOp::SaveName => self.show_msg(ui, tr("Display name saved."), true),
                        PendingOp::SetPw => {
                            ui.set_text(self.ids.pw_current, "");
                            ui.set_text(self.ids.pw_field, "");
                            ui.set_text(self.ids.pw_confirm, "");
                            self.show_msg(ui, tr("Password updated."), true);
                        }
                        PendingOp::ClearPw => {
                            ui.set_text(self.ids.pw_current, "");
                            ui.set_text(self.ids.pw_field, "");
                            ui.set_text(self.ids.pw_confirm, "");
                            self.show_msg(ui, tr("Password removed."), true);
                        }
                        PendingOp::None => {}
                    }
                } else {
                    let msg = match code {
                        1 => tr("Current password is incorrect."),
                        2 => tr("Invalid password."),
                        3 => tr("No entropy available for password salt."),
                        4 => tr("Invalid display name."),
                        _ => tr("Could not save users.conf."),
                    };
                    self.show_msg(ui, msg, false);
                }
            }
        }
    }
}

fn main() {
    let name = env::user();
    let title = tr_fmt("Profile \u{2014} {0}", &[&name]);
    let mut opts = WindowOptions::new(&title, 500, 520)
        .min_size(440, 440);
    opts.icon = Some(Icon::User);
    let _ = maxos_app::run(opts, |ui, cx: &Context<Msg>| ProfileApp::new(ui, cx));
}

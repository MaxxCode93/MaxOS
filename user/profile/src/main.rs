//! profile: independent personal profile hub for the active MaxOS user.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use maxos_app::users::{UserError, UserRecord, UserStore, load_or_init, save, set_password};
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
}

struct Ids {
    hero: WidgetId,
    name_field: WidgetId,
    save_btn: WidgetId,
    pw_status: WidgetId,
    pw_field: WidgetId,
    pw_confirm: WidgetId,
    pw_set_btn: WidgetId,
    pw_clear_btn: WidgetId,
    ok_msg: WidgetId,
    err_msg: WidgetId,
    ro_notice: WidgetId,
}

struct ProfileApp {
    ids: Ids,
    store: UserStore,
    username: String,
}

fn initials_of(u: &UserRecord) -> String {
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
        out.push_str("AD");
    }
    out
}

fn draw_hero(c: &mut Canvas<'_>, size: Size, t: &Theme, g: &mut GlyphCache, user: Option<&UserRecord>) {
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
    let is_admin = user.is_none_or(|u| u.is_admin());
    let av_bg = if is_admin { colors.accent } else { Color::rgb(99, 102, 241) };
    c.fill_circle(cx, cy, rad + pxf(4.0), av_bg.fade(42));
    c.fill_circle(cx, cy, rad, av_bg);

    let inits = user.map(initials_of).unwrap_or_else(|| String::from("AD"));
    let fg = if is_admin { colors.on_accent } else { Color::WHITE };
    let its = TextStyle::new(t.fonts.ui, pxf(22.0), fg);
    let ilm = its.line_metrics();
    let iw = measure(&its, &inits) as i32;
    let ibase = ((av - (ilm.ascent - ilm.descent) as i32) / 2) + ilm.ascent as i32;
    draw_text(c, g, &its, Point::new(ax + (av - iw) / 2, ay + ibase), &inits);

    // Name, role pill & home path
    let tx = ax + av + px(16);
    let dname = user.map(|u| u.display_name.as_str()).unwrap_or("Admin");
    let uname = user.map(|u| u.username.as_str()).unwrap_or("admin");
    let home = user.map(|u| u.home.as_str()).unwrap_or("/Data/Users/admin");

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
    fn new(ui: &mut Ui<Msg>) -> Self {
        let mut ids = Ids {
            hero: WidgetId::default(),
            name_field: WidgetId::default(),
            save_btn: WidgetId::default(),
            pw_status: WidgetId::default(),
            pw_field: WidgetId::default(),
            pw_confirm: WidgetId::default(),
            pw_set_btn: WidgetId::default(),
            pw_clear_btn: WidgetId::default(),
            ok_msg: WidgetId::default(),
            err_msg: WidgetId::default(),
            ro_notice: WidgetId::default(),
        };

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

                    // Read-only notice for Standard users
                    b.card()
                        .spacing(8)
                        .visible(false)
                        .bind(&mut ids.ro_notice)
                        .children(|b| {
                            b.row().spacing(10).align_items(Align::Center).children(|b| {
                                b.icon(Icon::Lock, 18).tone(Tone::Dim);
                                b.label(tr("Profile edits require Administrator permission."))
                                    .small()
                                    .dim()
                                    .wrap();
                            });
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
                                .on_click(Msg::SaveDisplayName)
                                .bind(&mut ids.save_btn);
                        });
                    });

                    // Password card
                    b.card().spacing(8).children(|b| {
                        b.row().spacing(8).align_items(Align::Center).children(|b| {
                            b.label(tr("Password")).fill();
                            b.label(tr("No password")).small().dim().bind(&mut ids.pw_status);
                        });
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
                                .on_click(Msg::ApplyPassword)
                                .bind(&mut ids.pw_set_btn);
                            b.button(tr("Remove password"))
                                .on_click(Msg::ClearPassword)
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

        let mut app = Self {
            ids,
            store: UserStore::default_admin(),
            username: env::user(),
        };
        app.refresh(ui);
        app
    }

    fn active_record(&self) -> Option<&UserRecord> {
        self.store
            .find(&self.username)
            .or_else(|| self.store.users.first())
    }

    fn refresh(&mut self, ui: &mut Ui<Msg>) {
        self.store = load_or_init();
        self.username = env::user();
        let active = self.active_record().cloned();
        let can_edit = active.as_ref().is_some_and(|u| u.is_admin());

        if let Some(u) = &active {
            ui.set_text(self.ids.name_field, &u.display_name);
            if u.has_password() {
                ui.set_text(self.ids.pw_status, tr("Password set"));
                ui.set_visible(self.ids.pw_clear_btn, can_edit);
            } else {
                ui.set_text(self.ids.pw_status, tr("No password"));
                ui.set_visible(self.ids.pw_clear_btn, false);
            }
        }
        ui.set_visible(self.ids.ro_notice, !can_edit);
        ui.set_enabled(self.ids.name_field, can_edit);
        ui.set_enabled(self.ids.save_btn, can_edit);
        ui.set_enabled(self.ids.pw_field, can_edit);
        ui.set_enabled(self.ids.pw_confirm, can_edit);
        ui.set_enabled(self.ids.pw_set_btn, can_edit);
        ui.set_enabled(self.ids.pw_clear_btn, can_edit);
        let u_hero = active.clone();
        ui.draw_canvas(self.ids.hero, |d| {
            let sz = d.size();
            draw_hero(&mut d.canvas, sz, d.theme, d.glyphs, u_hero.as_ref());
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
                let home = env::home();
                let _ = Command::new("/Apps/files").arg(&home).spawn();
            }
            Msg::OpenAppearance => {
                let _ = Command::new("/Apps/settings").arg("--page").arg("0").spawn();
            }
            Msg::Refresh => {
                self.refresh(ui);
                self.show_msg(ui, "", true);
            }
            Msg::SaveDisplayName => {
                let Some(id) = self.active_record().map(|u| u.id) else {
                    return;
                };
                let name = String::from(ui.text(self.ids.name_field).trim());
                match self.store.set_display_name(id, &name) {
                    Ok(()) => {
                        if save(&self.store).is_ok() {
                            self.refresh(ui);
                            self.show_msg(ui, tr("Display name saved."), true);
                        } else {
                            self.show_msg(ui, tr("Could not save users.conf."), false);
                        }
                    }
                    Err(_) => self.show_msg(ui, tr("Invalid display name."), false),
                }
            }
            Msg::ApplyPassword => {
                let Some(id) = self.active_record().map(|u| u.id) else {
                    return;
                };
                let p1 = String::from(ui.text(self.ids.pw_field));
                let p2 = String::from(ui.text(self.ids.pw_confirm));
                if p1.is_empty() {
                    self.show_msg(ui, tr("Enter a non-empty password."), false);
                    return;
                }
                if p1 != p2 {
                    self.show_msg(ui, tr("Passwords do not match."), false);
                    return;
                }
                match set_password(&mut self.store, id, &p1) {
                    Ok(()) => {
                        if save(&self.store).is_ok() {
                            ui.set_text(self.ids.pw_field, "");
                            ui.set_text(self.ids.pw_confirm, "");
                            self.refresh(ui);
                            self.show_msg(ui, tr("Password updated."), true);
                        } else {
                            self.show_msg(ui, tr("Could not save users.conf."), false);
                        }
                    }
                    Err(e) => {
                        let msg = match e {
                            UserError::InvalidPassword => tr("Invalid password."),
                            UserError::NoEntropy => tr("No entropy available for password salt."),
                            _ => tr("Could not save users.conf."),
                        };
                        self.show_msg(ui, msg, false);
                    }
                }
            }
            Msg::ClearPassword => {
                let Some(id) = self.active_record().map(|u| u.id) else {
                    return;
                };
                if self.store.clear_password(id).is_ok() && save(&self.store).is_ok() {
                    ui.set_text(self.ids.pw_field, "");
                    ui.set_text(self.ids.pw_confirm, "");
                    self.refresh(ui);
                    self.show_msg(ui, tr("Password removed."), true);
                } else {
                    self.show_msg(ui, tr("Could not save users.conf."), false);
                }
            }
        }
    }
}

fn main() {
    let name = env::user();
    let title = tr_fmt("Profile \u{2014} {0}", &[&name]);
    let mut opts = WindowOptions::new(&title, 500, 490)
        .min_size(440, 420);
    opts.icon = Some(Icon::User);
    let _ = maxos_app::run(opts, |ui, _cx: &Context<Msg>| ProfileApp::new(ui));
}

//! The Accounts page: active user profile, password management, auto-login, and (for Admin)
//! creating, removing and changing roles of MaxOS user accounts.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use maxos_app::dialogs::{Dialogs, MessageBox};
use maxos_app::users::{
    self, Role, UserError, UserRecord, UserStore, add_user, load_or_init, save, set_password,
};
use maxos_i18n::{tr, tr_fmt};
use maxos_rt::env;
use maxos_ui::*;

use crate::Msg;
use crate::pages::page;

#[derive(Clone)]
pub enum AccMsg {
    SaveDisplayName,
    ToggleAutologin(bool),
    ApplyPassword,
    ClearPassword,
    ToggleRole(u16),
    AskRemove(u16),
    RemoveAnswer(Option<usize>),
    NewRole(usize),
    CreateUser,
}

fn msg(m: AccMsg) -> Msg {
    Msg::Accounts(m)
}

#[derive(Default)]
pub struct AccIds {
    profile_title: WidgetId,
    profile_sub: WidgetId,
    profile_role: WidgetId,
    name_field: WidgetId,
    autologin_sw: WidgetId,
    autologin_note: WidgetId,
    pw_status: WidgetId,
    pw_field: WidgetId,
    pw_confirm: WidgetId,
    pw_clear_btn: WidgetId,
    profile_ok: WidgetId,
    profile_err: WidgetId,
    admin_card: WidgetId,
    std_notice: WidgetId,
    accounts_box: WidgetId,
    new_user_field: WidgetId,
    new_name_field: WidgetId,
    new_pw_field: WidgetId,
    admin_ok: WidgetId,
    admin_err: WidgetId,
}

pub struct AccountsPage {
    pub ids: AccIds,
    store: UserStore,
    active_username: String,
    new_role: Role,
    pending_remove: Option<u16>,
}

pub fn build(b: &mut Builder<'_, Msg>, ids: &mut AccIds) -> WidgetId {
    page(
        b,
        tr("Accounts"),
        tr("Manage your profile, password and MaxOS user accounts."),
        |b| {
            // Card 1: Active user profile & password
            b.card().spacing(12).children(|b| {
                b.row().spacing(12).align_items(Align::Center).children(|b| {
                    b.icon(Icon::User, 26).tone(Tone::Accent);
                    b.column().spacing(2).fill().children(|b| {
                        b.row().spacing(8).align_items(Align::Center).children(|b| {
                            b.heading("Admin").bind(&mut ids.profile_title);
                            b.label("Admin")
                                .small()
                                .tone(Tone::Accent)
                                .bind(&mut ids.profile_role);
                        });
                        b.label("@admin")
                            .small()
                            .dim()
                            .bind(&mut ids.profile_sub);
                    });
                });

                b.separator();

                // Display name
                b.row().spacing(8).align_items(Align::Center).children(|b| {
                    b.column().spacing(2).fill().children(|b| {
                        b.label(tr("Display name"));
                        b.label(tr("Shown on the login screen and Start menu."))
                            .small()
                            .dim();
                    });
                    b.text_field("")
                        .placeholder(tr("Display name"))
                        .width(180)
                        .bind(&mut ids.name_field);
                    b.button(tr("Save"))
                        .on_click(msg(AccMsg::SaveDisplayName));
                });

                b.separator();

                // Auto-login
                b.row().spacing(8).align_items(Align::Center).children(|b| {
                    b.column().spacing(2).fill().children(|b| {
                        b.label(tr("Auto-login at boot"));
                        b.label(tr("Only available with a single passwordless account."))
                            .small()
                            .dim()
                            .bind(&mut ids.autologin_note);
                    });
                    b.switch(false)
                        .on_toggle(|v| msg(AccMsg::ToggleAutologin(v)))
                        .bind(&mut ids.autologin_sw);
                });

                b.separator();

                // Password
                b.column().spacing(8).children(|b| {
                    b.row().spacing(8).align_items(Align::Center).children(|b| {
                        b.label(tr("Password")).fill();
                        b.label(tr("No password"))
                            .small()
                            .dim()
                            .bind(&mut ids.pw_status);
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
                            .on_click(msg(AccMsg::ApplyPassword));
                        b.button(tr("Remove password"))
                            .on_click(msg(AccMsg::ClearPassword))
                            .bind(&mut ids.pw_clear_btn);
                    });
                });

                b.label("").small().tone(Tone::Accent).wrap().visible(false).bind(&mut ids.profile_ok);
                b.label("").small().tone(Tone::Danger).wrap().visible(false).bind(&mut ids.profile_err);
            });

            // Notice for Standard users
            b.card()
                .spacing(8)
                .visible(false)
                .bind(&mut ids.std_notice)
                .children(|b| {
                    b.row().spacing(10).align_items(Align::Center).children(|b| {
                        b.icon(Icon::Lock, 18).tone(Tone::Dim);
                        b.label(tr("Only administrators can create, modify or remove other accounts."))
                            .small()
                            .dim()
                            .wrap();
                    });
                });

            // Card 2: Admin account management
            b.card()
                .spacing(12)
                .visible(false)
                .bind(&mut ids.admin_card)
                .children(|b| {
                    b.heading(tr("Manage accounts"));
                    ids.accounts_box = b.column().spacing(8).children(|_| {});

                    b.separator();

                    b.label(tr("Create new account"));
                    b.row().spacing(8).children(|b| {
                        b.text_field("")
                            .placeholder(tr("Username (a-z, 0-9)"))
                            .fill()
                            .bind(&mut ids.new_user_field);
                        b.text_field("")
                            .placeholder(tr("Display name"))
                            .fill()
                            .bind(&mut ids.new_name_field);
                    });
                    let role_items = [tr("Standard"), tr("Admin")];
                    b.row().spacing(8).align_items(Align::Center).children(|b| {
                        b.text_field("")
                            .placeholder(tr("Password (optional)"))
                            .fill()
                            .bind(&mut ids.new_pw_field);
                        b.dropdown(&role_items, 0)
                            .width(120)
                            .on_select(|i| msg(AccMsg::NewRole(i)));
                        b.button(tr("Create account"))
                            .primary()
                            .on_click(msg(AccMsg::CreateUser));
                    });

                    b.label("").small().tone(Tone::Accent).wrap().visible(false).bind(&mut ids.admin_ok);
                    b.label("").small().tone(Tone::Danger).wrap().visible(false).bind(&mut ids.admin_err);
                });
        },
    )
}

impl AccountsPage {
    pub fn new(ids: AccIds) -> Self {
        Self {
            ids,
            store: UserStore::default_admin(),
            active_username: env::user(),
            new_role: Role::Standard,
            pending_remove: None,
        }
    }

    pub fn refresh(&mut self, ui: &mut Ui<Msg>) {
        self.store = load_or_init();
        self.active_username = env::user();
        let active = self.active_record().cloned();
        let is_admin = active.as_ref().is_some_and(|u| u.is_admin());

        if let Some(u) = &active {
            ui.set_text(self.ids.profile_title, &u.display_name);
            let role_txt = if u.is_admin() { tr("Admin") } else { tr("Standard") };
            ui.set_text(self.ids.profile_role, role_txt);
            let sub = format!("@{} \u{00B7} {}", u.username, u.home);
            ui.set_text(self.ids.profile_sub, &sub);
            ui.set_text(self.ids.name_field, &u.display_name);

            let can_auto = self.store.users.len() == 1 && !u.has_password();
            ui.set_enabled(self.ids.autologin_sw, can_auto);
            ui.set_checked(self.ids.autologin_sw, u.autologin && can_auto);
            ui.set_visible(self.ids.autologin_note, !can_auto);

            if u.has_password() {
                ui.set_text(self.ids.pw_status, tr("Password set"));
                ui.set_visible(self.ids.pw_clear_btn, true);
            } else {
                ui.set_text(self.ids.pw_status, tr("No password"));
                ui.set_visible(self.ids.pw_clear_btn, false);
            }
        }

        ui.set_visible(self.ids.admin_card, is_admin);
        ui.set_visible(self.ids.std_notice, !is_admin);

        if is_admin {
            self.rebuild_list(ui);
        }
    }

    fn active_record(&self) -> Option<&UserRecord> {
        self.store
            .find(&self.active_username)
            .or_else(|| self.store.users.first())
    }

    fn rebuild_list(&self, ui: &mut Ui<Msg>) {
        let box_id = self.ids.accounts_box;
        let users_list: Vec<UserRecord> = self.store.users.clone();
        let active_id = self.active_record().map(|u| u.id).unwrap_or(0);
        let admin_count = self.store.admin_count();

        ui.rebuild(box_id, |b| {
            for (i, u) in users_list.iter().enumerate() {
                if i > 0 {
                    b.separator();
                }
                let is_self = u.id == active_id;
                let last_admin = u.is_admin() && admin_count <= 1;
                let role_txt = if u.is_admin() { tr("Admin") } else { tr("Standard") };
                let pw_txt = if u.has_password() {
                    tr("Password set")
                } else {
                    tr("No password")
                };
                let sub = format!("@{} \u{00B7} {} \u{00B7} {}", u.username, role_txt, pw_txt);

                b.row().spacing(8).align_items(Align::Center).children(|b| {
                    b.icon(Icon::User, 18)
                        .tone(if u.is_admin() { Tone::Accent } else { Tone::Dim });
                    b.column().spacing(1).fill().children(|b| {
                        let title = if is_self {
                            tr_fmt("{0} (you)", &[&u.display_name])
                        } else {
                            u.display_name.clone()
                        };
                        b.label(&title);
                        b.label(&sub).small().dim();
                    });
                    if !is_self {
                        let toggle_lbl = if u.is_admin() {
                            tr("Make Standard")
                        } else {
                            tr("Make Admin")
                        };
                        b.button(toggle_lbl)
                            .enabled(!last_admin)
                            .on_click(msg(AccMsg::ToggleRole(u.id)));
                        b.button(tr("Delete"))
                            .enabled(!last_admin)
                            .on_click(msg(AccMsg::AskRemove(u.id)));
                    }
                });
            }
        });
    }

    fn show_profile_msg(&self, ui: &mut Ui<Msg>, text: &str, ok: bool) {
        ui.set_visible(self.ids.profile_ok, ok && !text.is_empty());
        ui.set_visible(self.ids.profile_err, !ok && !text.is_empty());
        ui.set_text(if ok { self.ids.profile_ok } else { self.ids.profile_err }, text);
    }

    fn show_admin_msg(&self, ui: &mut Ui<Msg>, text: &str, ok: bool) {
        ui.set_visible(self.ids.admin_ok, ok && !text.is_empty());
        ui.set_visible(self.ids.admin_err, !ok && !text.is_empty());
        ui.set_text(if ok { self.ids.admin_ok } else { self.ids.admin_err }, text);
    }

    pub fn update(&mut self, ui: &mut Ui<Msg>, dialogs: &mut Dialogs<Msg>, m: AccMsg) {
        match m {
            AccMsg::SaveDisplayName => {
                let Some(id) = self.active_record().map(|u| u.id) else {
                    return;
                };
                let name = String::from(ui.text(self.ids.name_field).trim());
                match self.store.set_display_name(id, &name) {
                    Ok(()) => {
                        if save(&self.store).is_ok() {
                            self.refresh(ui);
                            self.show_profile_msg(ui, tr("Display name saved."), true);
                        } else {
                            self.show_profile_msg(ui, tr("Could not save users.conf."), false);
                        }
                    }
                    Err(_) => self.show_profile_msg(ui, tr("Invalid display name."), false),
                }
            }
            AccMsg::ToggleAutologin(on) => {
                let Some(id) = self.active_record().map(|u| u.id) else {
                    return;
                };
                let single = self.store.users.len() == 1;
                if let Some(u) = self.store.find_by_id_mut(id) {
                    u.autologin = on && single && !u.has_password();
                }
                if save(&self.store).is_ok() {
                    self.refresh(ui);
                } else {
                    self.show_profile_msg(ui, tr("Could not save users.conf."), false);
                }
            }
            AccMsg::ApplyPassword => {
                let Some(id) = self.active_record().map(|u| u.id) else {
                    return;
                };
                let p1 = String::from(ui.text(self.ids.pw_field));
                let p2 = String::from(ui.text(self.ids.pw_confirm));
                if p1.is_empty() {
                    self.show_profile_msg(ui, tr("Enter a non-empty password."), false);
                    return;
                }
                if p1 != p2 {
                    self.show_profile_msg(ui, tr("Passwords do not match."), false);
                    return;
                }
                match set_password(&mut self.store, id, &p1) {
                    Ok(()) => {
                        if save(&self.store).is_ok() {
                            ui.set_text(self.ids.pw_field, "");
                            ui.set_text(self.ids.pw_confirm, "");
                            self.refresh(ui);
                            self.show_profile_msg(ui, tr("Password updated."), true);
                        } else {
                            self.show_profile_msg(ui, tr("Could not save users.conf."), false);
                        }
                    }
                    Err(e) => self.show_profile_msg(ui, err_text(e), false),
                }
            }
            AccMsg::ClearPassword => {
                let Some(id) = self.active_record().map(|u| u.id) else {
                    return;
                };
                if self.store.clear_password(id).is_ok() && save(&self.store).is_ok() {
                    ui.set_text(self.ids.pw_field, "");
                    ui.set_text(self.ids.pw_confirm, "");
                    self.refresh(ui);
                    self.show_profile_msg(ui, tr("Password removed."), true);
                } else {
                    self.show_profile_msg(ui, tr("Could not save users.conf."), false);
                }
            }
            AccMsg::ToggleRole(uid) => {
                let Some(cur) = self.store.find_by_id(uid).map(|u| u.role) else {
                    return;
                };
                let next = match cur {
                    Role::Admin => Role::Standard,
                    Role::Standard => Role::Admin,
                };
                match self.store.set_role(uid, next) {
                    Ok(()) => {
                        if save(&self.store).is_ok() {
                            self.refresh(ui);
                            self.show_admin_msg(ui, tr("Role updated."), true);
                        } else {
                            self.show_admin_msg(ui, tr("Could not save users.conf."), false);
                        }
                    }
                    Err(e) => self.show_admin_msg(ui, err_text(e), false),
                }
            }
            AccMsg::AskRemove(uid) => {
                let Some(u) = self.store.find_by_id(uid) else {
                    return;
                };
                self.pending_remove = Some(uid);
                let body = tr_fmt("{0} will no longer be able to log in.", &[&u.display_name]);
                dialogs.message(
                    ui,
                    MessageBox::new(tr("Delete account?"), &body)
                        .icon(Icon::Warning)
                        .destructive(tr("Delete"))
                        .cancel(tr("Cancel")),
                    |ans| msg(AccMsg::RemoveAnswer(ans)),
                );
            }
            AccMsg::RemoveAnswer(ans) => {
                let Some(uid) = self.pending_remove.take() else {
                    return;
                };
                if ans != Some(0) {
                    return;
                }
                let active_id = self.active_record().map(|u| u.id).unwrap_or(0);
                match users::UserStore::remove_user(&mut self.store, uid, active_id) {
                    Ok(()) => {
                        if save(&self.store).is_ok() {
                            self.refresh(ui);
                            self.show_admin_msg(ui, tr("Account deleted."), true);
                        } else {
                            self.show_admin_msg(ui, tr("Could not save users.conf."), false);
                        }
                    }
                    Err(e) => self.show_admin_msg(ui, err_text(e), false),
                }
            }
            AccMsg::NewRole(idx) => {
                self.new_role = if idx == 1 { Role::Admin } else { Role::Standard };
            }
            AccMsg::CreateUser => {
                let uname = String::from(ui.text(self.ids.new_user_field).trim());
                let dname = String::from(ui.text(self.ids.new_name_field).trim());
                let pw = String::from(ui.text(self.ids.new_pw_field));
                let pw_opt = if pw.is_empty() { None } else { Some(pw.as_str()) };
                match add_user(&mut self.store, &uname, &dname, self.new_role, pw_opt) {
                    Ok(_) => {
                        if save(&self.store).is_ok() {
                            ui.set_text(self.ids.new_user_field, "");
                            ui.set_text(self.ids.new_name_field, "");
                            ui.set_text(self.ids.new_pw_field, "");
                            self.refresh(ui);
                            self.show_admin_msg(ui, tr("Account created."), true);
                        } else {
                            self.show_admin_msg(ui, tr("Could not save users.conf."), false);
                        }
                    }
                    Err(e) => self.show_admin_msg(ui, err_text(e), false),
                }
            }
        }
    }
}

fn err_text(e: UserError) -> &'static str {
    match e {
        UserError::InvalidUsername => tr("Invalid username (use lowercase a-z, 0-9, _ or -)."),
        UserError::InvalidDisplayName => tr("Invalid display name."),
        UserError::InvalidPassword => tr("Invalid password."),
        UserError::DuplicateUsername => tr("That username already exists."),
        UserError::NotFound => tr("User not found."),
        UserError::CannotRemoveActive => tr("You cannot delete the active account."),
        UserError::LastAdmin => tr("At least one Admin account is required."),
        UserError::NoEntropy => tr("No entropy available for password salt."),
        UserError::Io => tr("Could not save users.conf."),
    }
}

//! The Accounts administration page (Admin-only): system auto-login policy, user list,
//! role changes, account creation and deletion.
//! Personal profile settings for the active user live in the independent `/Apps/profile` app.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use maxos_app::dialogs::{Dialogs, MessageBox};
use maxos_app::users::{
    self, Role, UserError, UserRecord, UserStore, add_user, load_or_init, save,
};
use maxos_i18n::{tr, tr_fmt};
use maxos_rt::env;
use maxos_ui::*;

use crate::Msg;
use crate::pages::page;

#[derive(Clone)]
pub enum AccMsg {
    ToggleAutologin(bool),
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
    autologin_sw: WidgetId,
    autologin_note: WidgetId,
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
        tr("System account administration, roles and boot policy."),
        |b| {
            // Card 1: Boot policy
            b.card().spacing(8).children(|b| {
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
            });

            // Card 2: Admin account management
            b.card().spacing(12).children(|b| {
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

                b.label("")
                    .small()
                    .tone(Tone::Accent)
                    .wrap()
                    .visible(false)
                    .bind(&mut ids.admin_ok);
                b.label("")
                    .small()
                    .tone(Tone::Danger)
                    .wrap()
                    .visible(false)
                    .bind(&mut ids.admin_err);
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
        if let Some(u) = self.active_record().cloned() {
            let can_auto = self.store.users.len() == 1 && !u.has_password();
            ui.set_enabled(self.ids.autologin_sw, can_auto);
            ui.set_checked(self.ids.autologin_sw, u.autologin && can_auto);
            ui.set_visible(self.ids.autologin_note, !can_auto);
        }
        self.rebuild_list(ui);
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

    fn show_admin_msg(&self, ui: &mut Ui<Msg>, text: &str, ok: bool) {
        ui.set_visible(self.ids.admin_ok, ok && !text.is_empty());
        ui.set_visible(self.ids.admin_err, !ok && !text.is_empty());
        ui.set_text(if ok { self.ids.admin_ok } else { self.ids.admin_err }, text);
    }

    pub fn update(&mut self, ui: &mut Ui<Msg>, dialogs: &mut Dialogs<Msg>, m: AccMsg) {
        match m {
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
                    self.show_admin_msg(ui, tr("Could not save users.conf."), false);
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

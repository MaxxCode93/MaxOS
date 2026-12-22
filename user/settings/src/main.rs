//! settings: the MaxOS Settings app — appearance, display, network, keyboard, date & time,
//! storage, about.
//!
//! Every control talks to the compositor through `maxos_app`'s settings API: a change is a
//! `SetSetting` request, applied to the whole desktop at once and saved by the compositor in
//! `/data/etc/desktop.conf`; the app's controls only ever show what the compositor reports
//! back (`watch_settings`), so they stay right when the shell's quick menu changes something.
//! There is no Apply button. The live clock ticks once a second, aligned to the second, and
//! only while the Date & time page is shown and the window is not minimized.
//!
//! The Network page (`network`) is the exception to "no Apply button": it talks to the kernel,
//! not the compositor, and a half-typed address must not be applied (see its module docs).
//! The Remote Login page (`remote`) manages the SSH server through init (see its module docs).

#![no_std]
#![no_main]

extern crate alloc;

mod accounts;
mod clock;
mod datepick;
mod network;
mod pages;
mod preview;
mod remote;

use alloc::format;
use alloc::string::String;
use maxos_i18n::{tr, tr_fmt};

use maxos_app::dialogs::{DialogMsg, Dialogs};
use maxos_app::{Context, Resolution, Setting, Settings, WindowOptions};
use maxos_rt::fs;
use maxos_rt::process::Command;
use maxos_ui::*;

use pages::Ids;

maxos_rt::entry!(main);

/// Sidebar sections, in order.
pub const SECTIONS: [(&str, Icon); 9] = [
    ("Appearance", Icon::Sun),
    ("Display", Icon::Grid),
    ("Network", Icon::Network),
    ("Remote Login", Icon::Terminal),
    ("Keyboard", Icon::Edit),
    ("Date & time", Icon::Clock),
    ("Storage", Icon::Folder),
    ("Accounts", Icon::User),
    ("About", Icon::Info),
];
const NETWORK: usize = 2;
const REMOTE: usize = 3;
const DATE_TIME: usize = 5;
const STORAGE: usize = 6;
const ACCOUNTS: usize = 7;

/// Returns whether the currently logged-in user has Admin role.
pub fn is_admin_session() -> bool {
    let store = maxos_app::users::load_or_init();
    let uname = maxos_rt::env::user();
    store
        .find(&uname)
        .or_else(|| store.users.first())
        .is_some_and(|u| u.is_admin())
}

/// Sidebar section indices visible to the current user (`Accounts` is Admin-only).
pub fn visible_sections() -> alloc::vec::Vec<usize> {
    let admin = is_admin_session();
    (0..SECTIONS.len())
        .filter(|&i| i != ACCOUNTS || admin)
        .collect()
}

/// The translated name of sidebar section `i` (`SECTIONS` is a constant, so it cannot call `tr`).
pub fn section_title(i: usize) -> &'static str {
    match i {
        0 => tr("Appearance"),
        1 => tr("Display"),
        2 => tr("Network"),
        3 => tr("Remote Login"),
        4 => tr("Keyboard"),
        5 => tr("Date & time"),
        6 => tr("Storage"),
        7 => tr("Accounts"),
        _ => tr("About"),
    }
}

#[derive(Clone)]
pub enum Msg {
    Section(usize),
    Settings(Settings),
    Visible(bool),
    Tick(u32),
    Tile(bool, CanvasEvent),
    Wallpaper(usize),
    Accent(usize),
    DesktopIconSize(usize),
    PanelCompact(bool),
    Motion(bool),
    Layout(usize),
    Language(usize),
    Typed,
    Zone(usize),
    Offset(f32),
    Clock24(bool),
    FillDateTime,
    DtToggleAmPm,
    DtClock(CanvasEvent),
    DtCal(CanvasEvent),
    DtStep { field: u8, delta: i32 },
    ApplyDateTime,
    Refresh,
    OpenAbout,
    AboutLogo(CanvasEvent),
    Resolution(usize),
    Scale(usize),
    Net(network::NetMsg),
    Remote(remote::RemoteMsg),
    Accounts(accounts::AccMsg),
    Dialog(DialogMsg),
}

impl From<DialogMsg> for Msg {
    fn from(m: DialogMsg) -> Msg {
        Msg::Dialog(m)
    }
}

struct SettingsApp {
    cx: Context<Msg>,
    ids: Ids,
    section: usize,
    settings: Settings,
    known: bool,
    light: Palette,
    dark: Palette,
    hover: [bool; 2],
    focus: [bool; 2],
    tick_gen: u32,
    ticking: bool,
    /// The resolution choices shown in the dropdown.
    modes: alloc::vec::Vec<Resolution>,
    /// A resolution was asked for and the compositor has not answered yet.
    pending_res: Option<Resolution>,
    net: network::NetPage,
    remote: remote::RemotePage,
    accounts: accounts::AccountsPage,
    dialogs: Dialogs<Msg>,
    dt_edit: (u32, u32, u32, u32, u32, u32),
    /// The picker was changed by hand: it stops following the live clock until Apply/Current.
    dt_dirty: bool,
    /// Month shown by the calendar (year, month).
    cal_view: (u32, u32),
    cal_hover: Option<datepick::CalHit>,
    cal_focus: bool,
    /// Today's local date, for the calendar.
    today: Option<(u32, u32, u32)>,
    /// Canvas sizes in pixels, for hit testing.
    cal_size: Size,
    clock_size: Size,
    /// The clock hand being dragged.
    drag: Option<datepick::Hand>,
}

impl SettingsApp {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>) -> SettingsApp {
        let fonts = maxos_app::fonts().ok();
        let (light, dark) = match fonts {
            Some(f) => (Theme::light(f).colors, Theme::dark(f).colors),
            None => (ui.theme().colors, ui.theme().colors),
        };
        let settings = Settings {
            dark: cx.dark(),
            ..Settings::default()
        };
        let mut ids = pages::build(ui, &settings);
        let net = network::NetPage::new(core::mem::take(&mut ids.net), cx);
        let remote = remote::RemotePage::new(core::mem::take(&mut ids.remote), cx);
        let accounts = accounts::AccountsPage::new(core::mem::take(&mut ids.accounts));
        cx.watch_settings(|s| Msg::Settings(s.clone()));
        cx.on_visibility(Msg::Visible);
        let mut a = SettingsApp {
            cx: cx.clone(),
            ids,
            section: 0,
            settings,
            known: false,
            light,
            dark,
            hover: [false; 2],
            focus: [false; 2],
            tick_gen: 0,
            ticking: false,
            modes: alloc::vec::Vec::new(),
            pending_res: None,
            net,
            remote,
            accounts,
            dialogs: Dialogs::new(),
            dt_edit: (2026, 1, 1, 12, 0, 0),
            dt_dirty: false,
            cal_view: (2026, 1),
            cal_hover: None,
            cal_focus: false,
            today: None,
            cal_size: Size::new(0, 0),
            clock_size: Size::new(0, 0),
            drag: None,
        };
        a.net.init(ui);
        a.remote.init(ui);
        // `settings --page N` opens a section directly (tests, shortcuts).
        let mut args = maxos_rt::process::args().skip(1);
        while let Some(a0) = args.next() {
            if a0 == "--page"
                && let Some(n) = args.next().and_then(|v| v.parse::<usize>().ok())
            {
                a.section = n.min(SECTIONS.len() - 1);
            }
        }
        ui.set_selected(a.ids.sidebar, Some(a.section));
        a.show_section(ui);
        a
    }

    fn show_section(&mut self, ui: &mut Ui<Msg>) {
        for (i, p) in self.ids.pages.iter().enumerate() {
            ui.set_visible(*p, i == self.section);
        }
        if self.section == STORAGE {
            self.refresh_storage(ui);
        }
        if self.section == REMOTE {
            self.remote.refresh(ui);
        self.accounts.refresh(ui);
        }
        if self.section == ACCOUNTS {
            self.accounts.refresh(ui);
        }
        self.update_ticking(ui);
    }

    /// The clock (and the network counters) tick only while they can be seen.
    fn update_ticking(&mut self, ui: &mut Ui<Msg>) {
        self.net
            .set_shown(ui, self.section == NETWORK && self.cx.visible());
        let want = self.section == DATE_TIME && self.cx.visible();
        if want && !self.ticking {
            self.ticking = true;
            self.tick_gen = self.tick_gen.wrapping_add(1);
            self.fill_date_time(ui);
            self.tick(ui);
        } else if !want && self.ticking {
            // A pending tick of the old generation is ignored when it fires.
            self.ticking = false;
            self.tick_gen = self.tick_gen.wrapping_add(1);
        }
    }

    /// Updates the clock texts and schedules the next tick just after the next second.
    fn tick(&mut self, ui: &mut Ui<Msg>) {
        let Ok(ns) = maxos_rt::time::wall_clock_ns() else {
            ui.set_text(self.ids.time, tr("No clock"));
            ui.set_text(self.ids.date, tr("This machine has no real-time clock"));
            self.ticking = false;
            return;
        };
        let t = clock::local(ns, self.settings.tz_minutes);
        ui.set_text(
            self.ids.time,
            &clock::time_text(&t, self.settings.clock_24h),
        );
        ui.set_text(self.ids.date, &clock::date_text(&t));
        let today = Some((t.year, t.month, t.day));
        if !self.dt_dirty {
            if self.dt_edit.0 != t.year || self.dt_edit.1 != t.month {
                self.cal_view = (t.year, t.month);
            }
            self.dt_edit = (t.year, t.month, t.day, t.hour, t.minute, t.second);
            self.sync_dt_ui(ui);
            self.redraw_clock(ui);
        } else if self.drag.is_none() {
            self.dt_edit.5 = t.second;
            self.sync_dt_ui(ui);
            self.redraw_clock(ui);
        }
        if today != self.today {
            self.today = today;
            self.redraw_cal(ui);
        }
        let into = ns / 1_000_000 % 1000;
        ui.after(1000 - into + 2, Msg::Tick(self.tick_gen));
    }

    fn redraw_tiles(&mut self, ui: &mut Ui<Msg>) {
        let host = ui.theme().colors;
        for (k, dark) in [(0, false), (1, true)] {
            let look = if dark { self.dark } else { self.light };
            let st = preview::TileState {
                selected: self.settings.dark == dark,
                hover: self.hover[k],
                focused: self.focus[k],
            };
            ui.draw_canvas(self.ids.tiles[k], |d| {
                let k = d.theme.scale;
                preview::draw(&mut d.canvas, dark, &look, &host, st, k)
            });
        }
    }

    /// Shows what the compositor reports (never sends anything).
    fn apply(&mut self, ui: &mut Ui<Msg>, s: Settings) {
        let first = !self.known;
        self.known = true;
        let old = core::mem::replace(&mut self.settings, s);
        // Another language: every text is rebuilt now (open windows follow at once).
        let rebuilt = !first && old.language != self.settings.language;
        if rebuilt {
            if let Some(l) = maxos_i18n::Lang::from_code(&self.settings.language) {
                maxos_i18n::set(l);
            }
            self.rebuild_language(ui);
        }
        let s = &self.settings;
        if first || rebuilt || old.dark != s.dark {
            ui.set_text(self.ids.theme_caption, theme_caption(s.dark));
        }
        ui.set_selected(self.ids.wallpaper, Some((s.wallpaper as usize).min(3)));
        ui.set_selected(self.ids.accent, Some((s.accent as usize).min(4)));
        ui.set_selected(self.ids.desktop_icon_size, Some((s.desktop_icon_size as usize).min(2)));
        ui.set_checked(self.ids.panel_compact, s.panel_compact);
        ui.set_checked(self.ids.motion, s.reduce_motion);
        self.update_save_warning(ui);
        ui.set_selected(self.ids.layout, Some(match s.layout.as_str() { "fr" => 1, "latam" => 2, _ => 0 }));
        ui.set_text(self.ids.layout_hint, layout_hint(&s.layout));
        let li = maxos_i18n::Lang::ALL.iter().position(|l| l.code() == s.language.as_str()).unwrap_or(0);
        ui.set_selected(self.ids.language, Some(li));
        ui.set_selected(self.ids.zone, Some(clock::zone_index(s.tz_minutes)));
        ui.set_value(self.ids.offset, s.tz_minutes as f32);
        ui.set_text(self.ids.offset_value, &clock::offset_text(s.tz_minutes));
        ui.set_text(self.ids.zone_caption, &clock::zone_caption(s.tz_minutes));
        ui.set_checked(self.ids.clock24, s.clock_24h);
        self.apply_display(ui);
        let s = &self.settings;
        let (tz, h24) = (s.tz_minutes, s.clock_24h);
        self.dialogs.set_clock(tz, h24);
        self.redraw_tiles(ui);
        self.net.draw_glyph(ui);
        if self.ticking {
            // New zone or format: show it now, keep the tick schedule.
            if let Ok(ns) = maxos_rt::time::wall_clock_ns() {
                let t = clock::local(ns, tz);
                ui.set_text(self.ids.time, &clock::time_text(&t, h24));
                ui.set_text(self.ids.date, &clock::date_text(&t));
            }
        }
    }

    /// Rebuilds the whole window after a language change. `NetPage` and `RemotePage` are
    /// kept (they hold start-up handles that can be taken only once and their watches):
    /// they only get the new widget ids and repaint, without connecting again.
    fn rebuild_language(&mut self, ui: &mut Ui<Msg>) {
        let root = ui.root();
        ui.rebuild(root, |_| {});
        let mut ids = pages::build(ui, &self.settings);
        self.net.ids = core::mem::take(&mut ids.net);
        self.remote.ids = core::mem::take(&mut ids.remote);
        self.accounts.ids = core::mem::take(&mut ids.accounts);
        self.ids = ids;
        // The dropdown and tiles are new widgets: refill them from the settings.
        self.modes.clear();
        self.hover = [false; 2];
        self.focus = [false; 2];
        self.net.init(ui);
        self.remote.refresh(ui);
        let row = visible_sections().iter().position(|&s| s == self.section).unwrap_or(0);
        ui.set_selected(self.ids.sidebar, Some(row));
        self.show_section(ui);
    }

    fn set(&mut self, s: Setting) {
        self.cx.set_setting(s);
    }

    fn update_save_warning(&self, ui: &mut Ui<Msg>) {
        let root = fs::statfs("/").ok().map(|s| s.fs_id);
        let can_save = fs::statfs(maxos_rt::abi::paths::DATA_DIR)
            .ok()
            .filter(|s| Some(s.fs_id) != root)
            .is_some_and(|st| !st.read_only() && !st.has_errors());
        ui.set_visible(self.ids.save_warning, !can_save);
    }

    /// The Display page from the reported settings: resolution choices, the scales allowed
    /// on this screen, the logical size, and the outcome of a requested mode switch.
    fn apply_display(&mut self, ui: &mut Ui<Msg>) {
        let s = &self.settings;
        let res = s.resolution;
        let modes = s.resolution_choices();
        if modes != self.modes {
            let names: alloc::vec::Vec<String> =
                modes.iter().map(|m| pages::res_text(*m)).collect();
            let refs: alloc::vec::Vec<&str> = names.iter().map(String::as_str).collect();
            ui.set_items(self.ids.resolution, &refs);
            self.modes = modes;
        }
        if let Some(k) = self.modes.iter().position(|m| *m == res) {
            ui.set_selected(self.ids.resolution, Some(k));
        }
        // Scales that would leave less than the minimum logical screen are disabled.
        let allowed = pages::SCALES.map(|p| maxos_proto::scale_allowed(res, p));
        ui.set_items_enabled(self.ids.scale, &allowed);
        if let Some(k) = pages::SCALES.iter().position(|&p| p == s.scale) {
            ui.set_selected(self.ids.scale, Some(k));
        }
        let (lw, lh) = (
            res.width as u32 * 100 / s.scale.max(1) as u32,
            res.height as u32 * 100 / s.scale.max(1) as u32,
        );
        ui.set_text(
            self.ids.looks_like,
            &tr_fmt("Looks like {0} \u{d7} {1}", &[num(lw).as_str(), num(lh).as_str()]),
        );
        let blocked = pages::SCALES
            .iter()
            .zip(allowed)
            .filter(|(_, ok)| !ok)
            .map(|(p, _)| *p)
            .min();
        match blocked {
            Some(p) => {
                let need_w = maxos_proto::MIN_LOGICAL_W * p as u32 / 100;
                let need_h = maxos_proto::MIN_LOGICAL_H * p as u32 / 100;
                ui.set_text(
                    self.ids.scale_note,
                    &tr_fmt("{0} % and above need a screen of at least {1} \u{d7} {2}, so that it stays at least {3} \u{d7} {4} at that size.", &[
                            num(p).as_str(),
                            num(need_w).as_str(),
                            num(need_h).as_str(),
                            num(maxos_proto::MIN_LOGICAL_W).as_str(),
                            num(maxos_proto::MIN_LOGICAL_H).as_str(),
                        ]),
                );
                ui.set_visible(self.ids.scale_note, true);
            }
            None => ui.set_visible(self.ids.scale_note, false),
        }
        if let Some(want) = self.pending_res.take() {
            let failed = want != res;
            if failed {
                ui.set_text(
                    self.ids.display_error,
                    &tr_fmt("Could not switch to {0}: the display stays at {1}.", &[
                            pages::res_text(want).as_str(),
                            pages::res_text(res).as_str(),
                        ]),
                );
                maxos_rt::println!(
                    "settings: resolution {}x{} refused",
                    want.width,
                    want.height
                );
            }
            ui.set_visible(self.ids.display_error, failed);
        }
        if s.fixed_resolution {
            // The dropdown offers only the current mode: say why.
            ui.set_text(
                self.ids.display_error,
                tr("This display's resolution is set by the firmware and cannot be changed here."),
            );
            ui.set_visible(self.ids.display_error, true);
            static NOTED: core::sync::atomic::AtomicBool =
                core::sync::atomic::AtomicBool::new(false);
            if !NOTED.swap(true, core::sync::atomic::Ordering::Relaxed) {
                maxos_rt::println!("settings: resolution fixed at {}x{}", res.width, res.height);
            }
        }
    }

    fn tile_event(&mut self, ui: &mut Ui<Msg>, dark: bool, ev: CanvasEvent) {
        let k = dark as usize;
        match ev {
            CanvasEvent::Resized(_) => self.redraw_tiles(ui),
            CanvasEvent::PointerMove { .. } if !self.hover[k] => {
                self.hover[k] = true;
                self.redraw_tiles(ui);
            }
            CanvasEvent::PointerLeave => {
                self.hover[k] = false;
                self.redraw_tiles(ui);
            }
            CanvasEvent::PointerUp { .. } => self.set(Setting::Dark(dark)),
            CanvasEvent::Focus(on) => {
                self.focus[k] = on;
                self.redraw_tiles(ui);
            }
            CanvasEvent::KeyDown { key, .. } => match key {
                Key::Enter | Key::Char(' ') => self.set(Setting::Dark(dark)),
                Key::Left | Key::Right => {
                    let other = self.ids.tiles[1 - k];
                    ui.focus(other);
                    self.set(Setting::Dark(!dark));
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Every disk the kernel found (B3/V2); hidden partitions are only counted.
    fn refresh_volumes(&self, ui: &mut Ui<Msg>) {
        let list = fs::volumes().unwrap_or_default();
        ui.set_visible(self.ids.volumes, !list.is_empty());
        ui.rebuild(self.ids.volumes, |b| {
            b.heading(tr("Disks"));
            let mut hidden = 0;
            for v in &list {
                if v.hidden() {
                    hidden += 1;
                    continue;
                }
                // Partition label, else the disk model, else the device name.
                let name = match (v.label_text(), v.model_text()) {
                    ("", "") => String::from(v.dev_name()),
                    ("", model) => format!("{} ({})", model, v.dev_name()),
                    (label, _) => String::from(label),
                };
                let mut detail = format!(
                    "{} \u{b7} {} \u{b7} {}",
                    v.fs_name(),
                    v.bus_name(),
                    size_text(v.size_bytes)
                );
                if v.free_bytes != u64::MAX {
                    detail.push_str(" \u{b7} ");
                    detail.push_str(&tr_fmt("{0} free", &[size_text(v.free_bytes).as_str()]));
                }
                // `state`: 1 not mounted, 2 unsupported, 3 unformatted.
                let state = match v.state {
                    1 => tr("Not mounted"),
                    2 => tr("Unsupported format"),
                    3 => tr("No format"),
                    _ => "",
                };
                if !state.is_empty() {
                    detail.push_str(" \u{b7} ");
                    detail.push_str(state);
                }
                // `policy`: 0 read/write, 1 read-only, 2 protected.
                let policy = match v.policy {
                    0 => tr("Writable"),
                    1 => tr("Read-only"),
                    _ => tr("Protected"),
                };
                b.separator();
                b.column().spacing(2).children(|b| {
                    b.row().children(|b| {
                        b.label(name.as_str()).fill();
                        b.label(policy).dim();
                    });
                    b.caption(detail.as_str());
                });
            }
            if hidden > 0 {
                b.caption(tr_fmt("Hidden partitions: {0}", &[num(hidden).as_str()]).as_str());
            }
        });
    }

    fn refresh_storage(&mut self, ui: &mut Ui<Msg>) {
        self.refresh_volumes(ui);
        let ids = &self.ids;
        // `/data` must be its own filesystem: the system image has no such directory, but
        // compare the ids anyway so a stray directory never reads as a disk.
        let root = fs::statfs("/").ok().map(|s| s.fs_id);
        let data = fs::statfs(maxos_rt::abi::paths::DATA_DIR).ok().filter(|s| Some(s.fs_id) != root);
        ui.set_visible(ids.disk_box, data.is_some());
        ui.set_visible(ids.nodisk_box, data.is_none());
        ui.set_visible(ids.save_warning, data.as_ref().is_none_or(|st| st.read_only() || st.has_errors()));
        let Some(st) = data else { return };
        let (total, avail) = (st.total_bytes(), st.avail_bytes());
        let used = total.saturating_sub(st.free_bytes());
        let frac = if total == 0 {
            0.0
        } else {
            used as f32 / total as f32
        };
        ui.set_value(ids.usage, frac);
        ui.set_text(
            ids.usage_text,
            &tr_fmt("{0} used of {1}", &[size_text(used).as_str(), size_text(total).as_str()]),
        );
        ui.set_text(ids.free_text, &tr_fmt("{0} available", &[size_text(avail).as_str()]));
        let ro = st.read_only() || st.has_errors();
        ui.set_visible(ids.ro_box, ro);
        ui.set_text(
            ids.disk_state,
            if st.has_errors() {
                tr("Read-only after an error")
            } else if ro {
                tr("Read-only")
            } else {
                tr("Writable")
            },
        );
        let user_conf = maxos_rt::env::personalization_conf();
        let saved = fs::exists(&user_conf);
        ui.set_text(
            ids.prefs_text,
            if saved && ro {
                tr("Your personal settings were last saved in your profile folder.")
            } else if saved {
                tr("Your personal settings are saved in your profile folder.")
            } else {
                tr("Your personal settings will be saved in your profile folder.")
            },
        );
    }
}

/// A number as text, for the `{N}` holes of `tr_fmt`.
fn num(n: impl core::fmt::Display) -> String {
    format!("{}", n)
}

fn theme_caption(dark: bool) -> &'static str {
    if dark {
        tr("Dark: deep lagoon colours, easy on the eyes at night.")
    } else {
        tr("Light: bright and airy, best in a lit room.")
    }
}

fn layout_hint(layout: &str) -> &'static str {
    if layout == "fr" {
        tr("AZERTY: the top row reads A Z E R T Y; AltGr types the third symbol of a key (\u{20ac}, @, #...).")
    } else if layout == "latam" {
        tr("Latin American: includes \u{f1}; AltGr+Q types @; for accents press \u{b4}, then the vowel.")
    } else {
        tr("QWERTY: the US layout. Right Alt behaves like Alt.")
    }
}

/// "12.4 MiB", "980 KiB", "1.5 GiB".
fn size_text(bytes: u64) -> String {
    const K: u64 = 1024;
    if bytes >= K * K * K {
        format!(
            "{}.{} GiB",
            bytes / (K * K * K),
            bytes * 10 / (K * K * K) % 10
        )
    } else if bytes >= K * K {
        format!("{}.{} MiB", bytes / (K * K), bytes * 10 / (K * K) % 10)
    } else {
        format!("{} KiB", bytes.div_ceil(K))
    }
}

impl App for SettingsApp {
    type Msg = Msg;
    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        match msg {
            Msg::Section(row) => {
                if let Some(&i) = visible_sections().get(row)
                    && i != self.section
                {
                    self.section = i;
                    self.show_section(ui);
                }
            }
            Msg::Settings(s) => self.apply(ui, s),
            Msg::Visible(_) => self.update_ticking(ui),
            Msg::Tick(g) => {
                if g == self.tick_gen && self.ticking {
                    self.tick(ui);
                }
            }
            Msg::Tile(dark, ev) => self.tile_event(ui, dark, ev),
            Msg::Wallpaper(i) => {
                self.set(Setting::Wallpaper((i as u8).min(3)));
                self.update_save_warning(ui);
            }
            Msg::Accent(i) => {
                self.set(Setting::Accent((i as u8).min(4)));
                self.update_save_warning(ui);
            }
            Msg::DesktopIconSize(i) => {
                self.set(Setting::DesktopIconSize((i as u8).min(2)));
                self.update_save_warning(ui);
            }
            Msg::PanelCompact(on) => {
                self.set(Setting::PanelCompact(on));
                self.update_save_warning(ui);
            }
            Msg::Motion(on) => self.set(Setting::ReduceMotion(on)),
            Msg::Layout(i) => self.set(Setting::Layout(String::from(match i {
                1 => "fr",
                2 => "latam",
                _ => "us",
            }))),
            Msg::Language(i) => {
                if let Some(l) = maxos_i18n::Lang::ALL.get(i) {
                    self.set(Setting::Language(String::from(l.code())));
                }
            }
            // Logged so automated checks can see which layout produced the text.
            Msg::Typed => {
                maxos_rt::println!("settings: test field {:?}", ui.text(self.ids.test_field))
            }
            Msg::Zone(i) => {
                if let Some((m, _)) = clock::ZONES.get(i) {
                    self.set(Setting::TzMinutes(*m));
                } else {
                    // "Custom offset": the slider below sets it.
                    ui.focus(self.ids.offset);
                }
            }
            Msg::Offset(v) => {
                let m = (v as i32).clamp(clock::MIN_OFFSET, clock::MAX_OFFSET);
                if m != self.settings.tz_minutes {
                    self.set(Setting::TzMinutes(m));
                }
            }
            Msg::Clock24(on) => {
                self.set(Setting::Clock24h(on));
                self.settings.clock_24h = on;
                self.sync_dt_ui(ui);
                self.redraw_clock(ui);
            }
            Msg::FillDateTime => self.fill_date_time(ui),
            Msg::DtToggleAmPm => {
                self.dt_edit.3 = (self.dt_edit.3 + 12) % 24;
                self.dt_dirty = true;
                self.sync_dt_ui(ui);
                self.redraw_clock(ui);
            }
            Msg::DtClock(ev) => self.clock_event(ui, ev),
            Msg::DtCal(ev) => self.cal_event(ui, ev),
            Msg::DtStep { field, delta } => {
                match field {
                    0 => {
                        let y = (self.dt_edit.0 as i32 + delta).clamp(1970, 2099) as u32;
                        self.dt_edit.0 = y;
                        let max_d = datepick::days_in_month(y, self.dt_edit.1);
                        self.dt_edit.2 = self.dt_edit.2.clamp(1, max_d);
                    }
                    1 => {
                        let max_d = datepick::days_in_month(self.dt_edit.0, self.dt_edit.1) as i32;
                        let d = ((self.dt_edit.2 as i32 - 1 + delta).rem_euclid(max_d) + 1) as u32;
                        self.dt_edit.2 = d;
                    }
                    2 => self.dt_edit.3 = (self.dt_edit.3 as i32 + delta).rem_euclid(24) as u32,
                    3 => self.dt_edit.4 = (self.dt_edit.4 as i32 + delta).rem_euclid(60) as u32,
                    4 => self.dt_edit.5 = (self.dt_edit.5 as i32 + delta).rem_euclid(60) as u32,
                    _ => {}
                }
                self.dt_dirty = true;
                self.cal_view = (self.dt_edit.0, self.dt_edit.1);
                self.sync_dt_ui(ui);
                self.redraw_clock(ui);
                self.redraw_cal(ui);
            }
            Msg::ApplyDateTime => self.apply_date_time(ui),
            Msg::Refresh => self.refresh_storage(ui),
            Msg::Resolution(i) => {
                if let Some(&m) = self.modes.get(i)
                    && m != self.settings.resolution
                {
                    self.pending_res = Some(m);
                    maxos_rt::println!("settings: resolution {}x{} requested", m.width, m.height);
                    self.set(Setting::Resolution {
                        w: m.width,
                        h: m.height,
                    });
                }
            }
            Msg::Scale(i) => {
                if let Some(&p) = pages::SCALES.get(i)
                    && p != self.settings.scale
                {
                    maxos_rt::println!("settings: scale {} requested", p);
                    self.set(Setting::Scale(p));
                }
            }
            Msg::Net(m) => {
                let changed = matches!(m, network::NetMsg::Changed);
                self.net.update(ui, m);
                if changed {
                    self.remote.net_changed(ui);
                }
            }
            Msg::Remote(m) => self.remote.update(ui, &mut self.dialogs, m),
            Msg::Accounts(m) => self.accounts.update(ui, &mut self.dialogs, m),
            Msg::Dialog(m) => self.dialogs.update(ui, m),
            Msg::OpenAbout => match Command::new(maxos_rt::abi::paths::BIN_ABOUT).spawn() {
                Ok(_) => {}
                Err(e) => maxos_rt::println!("settings: cannot start /bin/about: {:?}", e),
            },
            Msg::AboutLogo(CanvasEvent::Resized(_)) => pages::draw_about_logo(ui, self.ids.about_logo),
            Msg::AboutLogo(_) => {}
        }
    }
}

impl SettingsApp {
    fn sync_dt_ui(&self, ui: &mut Ui<Msg>) {
        let (y, m, d, h, min, s) = self.dt_edit;
        let h24 = self.settings.clock_24h;
        ui.set_visible(self.ids.dt_ampm_btn, !h24);
        if h24 {
            ui.set_text(self.ids.dt_hour_lbl, &alloc::format!("{:02}", h));
            ui.set_text(
                self.ids.dt_preview,
                &alloc::format!("{:04}-{:02}-{:02} \u{b7} {:02}:{:02}:{:02}", y, m, d, h, min, s),
            );
        } else {
            let h12 = (h + 11) % 12 + 1;
            let ap = if h < 12 { "AM" } else { "PM" };
            ui.set_text(self.ids.dt_hour_lbl, &alloc::format!("{:02}", h12));
            ui.set_text(self.ids.dt_ampm_btn, ap);
            ui.set_text(
                self.ids.dt_preview,
                &alloc::format!("{:04}-{:02}-{:02} \u{b7} {}:{:02}:{:02} {}", y, m, d, h12, min, s, ap),
            );
        }
        ui.set_text(self.ids.dt_min_lbl, &alloc::format!("{:02}", min));
        ui.set_text(self.ids.dt_sec_lbl, &alloc::format!("{:02}", s));
    }

    fn fill_date_time(&mut self, ui: &mut Ui<Msg>) {
        let Ok(ns) = maxos_rt::time::wall_clock_ns() else { return };
        let t = clock::local(ns, self.settings.tz_minutes);
        self.dt_edit = (t.year, t.month, t.day, t.hour, t.minute, t.second);
        self.dt_dirty = false;
        self.drag = None;
        self.cal_view = (t.year, t.month);
        self.today = Some((t.year, t.month, t.day));
        self.sync_dt_ui(ui);
        self.redraw_clock(ui);
        self.redraw_cal(ui);
        ui.set_text(self.ids.dt_status, "");
    }

    fn apply_date_time(&mut self, ui: &mut Ui<Msg>) {
        let (year, month, day, hour, minute, second) = self.dt_edit;
        let local_dt = maxos_rt::time::DateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
            nanosecond: 0,
            weekday: 0,
        };
        let Some(local_ns) = local_dt.to_unix_ns() else {
            ui.set_text(self.ids.dt_status, tr("Date or time is out of range."));
            return;
        };
        let tz_ns = self.settings.tz_minutes as i64 * 60_000_000_000;
        let utc_ns = local_ns as i128 - tz_ns as i128;
        if utc_ns < 0 || utc_ns > i64::MAX as i128 {
            ui.set_text(self.ids.dt_status, tr("Date or time is out of range."));
            return;
        }
        match maxos_rt::time::set_wall_clock_ns(utc_ns as u64) {
            Ok(()) => {
                ui.set_text(self.ids.dt_status, tr("Date and time updated."));
                self.dt_dirty = false;
                self.tick_gen = self.tick_gen.wrapping_add(1);
                self.tick(ui);
                self.redraw_clock(ui);
                self.redraw_cal(ui);
            }
            Err(_) => {
                ui.set_text(self.ids.dt_status, tr("Could not update the system clock."));
            }
        }
    }

    fn redraw_clock(&mut self, ui: &mut Ui<Msg>) {
        let (_, _, _, h, m, s) = self.dt_edit;
        let edited = self.dt_dirty;
        let h24 = self.settings.clock_24h;
        ui.draw_canvas(self.ids.dt_clock, |d| {
            datepick::draw_clock(d, h, m, s, edited, h24);
        });
    }

    fn redraw_cal(&mut self, ui: &mut Ui<Msg>) {
        let view = datepick::CalView {
            year: self.cal_view.0,
            month: self.cal_view.1,
            selected: (self.dt_edit.0, self.dt_edit.1, self.dt_edit.2),
            today: self.today,
            hover: self.cal_hover,
            focused: self.cal_focus,
        };
        ui.draw_canvas(self.ids.dt_cal, |d| {
            datepick::draw_calendar(d, &view);
        });
    }

    fn apply_clock_pos(&mut self, ui: &mut Ui<Msg>, hand: datepick::Hand, pos: Point) {
        let Some(tick) = datepick::clock_position(self.clock_size.w, self.clock_size.h, pos) else {
            return;
        };
        match hand {
            datepick::Hand::Hour => {
                let h12 = (tick / 5) % 12;
                let pm = self.dt_edit.3 >= 12;
                self.dt_edit.3 = h12 + if pm { 12 } else { 0 };
            }
            datepick::Hand::Minute => {
                self.dt_edit.4 = tick % 60;
            }
        }
        self.dt_dirty = true;
        self.sync_dt_ui(ui);
        self.redraw_clock(ui);
    }

    fn clock_event(&mut self, ui: &mut Ui<Msg>, ev: CanvasEvent) {
        match ev {
            CanvasEvent::Resized(sz) => {
                self.clock_size = sz;
                self.redraw_clock(ui);
            }
            CanvasEvent::PointerDown {
                pos,
                button: MouseButton::Left,
                ..
            } => {
                if !self.settings.clock_24h
                    && datepick::clock_ampm_rect(
                        self.clock_size.w,
                        self.clock_size.h,
                        ui.theme().scale,
                    )
                    .contains(pos)
                {
                    self.dt_edit.3 = (self.dt_edit.3 + 12) % 24;
                    self.dt_dirty = true;
                    self.sync_dt_ui(ui);
                    self.redraw_clock(ui);
                    return;
                }
                self.drag = datepick::clock_grab(self.clock_size.w, self.clock_size.h, pos);
                if let Some(hand) = self.drag {
                    self.apply_clock_pos(ui, hand, pos);
                }
            }
            CanvasEvent::PointerMove {
                pos,
                dragging: true,
            } => {
                if let Some(hand) = self.drag {
                    self.apply_clock_pos(ui, hand, pos);
                }
            }
            CanvasEvent::PointerUp {
                button: MouseButton::Left,
                ..
            } => {
                self.drag = None;
            }
            _ => {}
        }
    }

    fn cal_event(&mut self, ui: &mut Ui<Msg>, ev: CanvasEvent) {
        match ev {
            CanvasEvent::Resized(sz) => {
                self.cal_size = sz;
                self.redraw_cal(ui);
            }
            CanvasEvent::Focus(f) => {
                self.cal_focus = f;
                self.redraw_cal(ui);
            }
            CanvasEvent::PointerLeave => {
                if self.cal_hover.take().is_some() {
                    self.redraw_cal(ui);
                }
            }
            CanvasEvent::PointerMove { pos, .. } => {
                let hit = datepick::cal_hit(
                    self.cal_size.w,
                    self.cal_size.h,
                    ui.theme().scale,
                    self.cal_view.0,
                    self.cal_view.1,
                    pos,
                );
                if hit != self.cal_hover {
                    self.cal_hover = hit;
                    self.redraw_cal(ui);
                }
            }
            CanvasEvent::PointerDown {
                pos,
                button: MouseButton::Left,
                ..
            } => {
                let Some(hit) = datepick::cal_hit(
                    self.cal_size.w,
                    self.cal_size.h,
                    ui.theme().scale,
                    self.cal_view.0,
                    self.cal_view.1,
                    pos,
                ) else {
                    return;
                };
                match hit {
                    datepick::CalHit::Prev => {
                        self.cal_view = datepick::add_months(self.cal_view.0, self.cal_view.1, -1);
                        self.redraw_cal(ui);
                    }
                    datepick::CalHit::Next => {
                        self.cal_view = datepick::add_months(self.cal_view.0, self.cal_view.1, 1);
                        self.redraw_cal(ui);
                    }
                    datepick::CalHit::Today => {
                        if let Some((y, m, d)) = self.today {
                            self.cal_view = (y, m);
                            self.dt_edit.0 = y;
                            self.dt_edit.1 = m;
                            self.dt_edit.2 = d;
                            self.dt_dirty = true;
                            self.sync_dt_ui(ui);
                            self.redraw_cal(ui);
                            self.redraw_clock(ui);
                        }
                    }
                    datepick::CalHit::Day(y, m, d) => {
                        self.cal_view = (y, m);
                        self.dt_edit.0 = y;
                        self.dt_edit.1 = m;
                        self.dt_edit.2 = d;
                        self.dt_dirty = true;
                        self.sync_dt_ui(ui);
                        self.redraw_cal(ui);
                        self.redraw_clock(ui);
                    }
                }
            }
            _ => {}
        }
    }
}

fn main() -> i32 {
    maxos_app::run(
        WindowOptions::new("Settings", 800, 560)
            .min_size(720, 500)
            .app("Settings", Icon::Settings),
        SettingsApp::new,
    )
}

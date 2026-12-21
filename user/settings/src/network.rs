//! The Network page: what the interface is doing (status card) and how it gets its address
//! (configuration card).
//!
//! * **Live, without polling**: a `maxos_rt::net::Watch` is watched by the event loop; the
//!   kernel signals it when the link or the configuration changes (DHCP finished, cable,
//!   someone ran `ifconfig`), and the page re-reads the state then. Only the byte counters
//!   tick, once a second, while the page is shown and the window is not minimized.
//! * **Changing it** needs the resource handle the launcher gives Settings (`apps.conf` flags
//!   it `network`: `NET_ADMIN`, nothing more); without it the controls are disabled and say
//!   why. Apply configures the interface, then saves `/Data/Config/net.conf`, which init applies
//!   at the next start (the kernel command line, `ip=` or `net=off`, still wins).
//! * Field checks are `maxos_rt::net::conf`'s, the same the boot uses, so the page cannot save a
//!   file the next boot would reject.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use maxos_app::{Context, SourceId};
use maxos_i18n::{tr, tr_fmt};
use maxos_rt::net::{self, Interface, Ipv4Addr, conf};
use maxos_rt::{Error, Handle, println};
use maxos_ui::*;

use crate::Msg;
use crate::pages::page;

#[derive(Clone)]
pub enum NetMsg {
    /// The net watch fired.
    Changed,
    /// The counters' refresh while the page is shown.
    Tick,
    Mode(usize),
    Edited,
    Apply,
    Glyph(CanvasEvent),
    WifiRefresh,
    WifiConnect(usize),
    WifiSubmitPassword,
    WifiCancelPassword,
}

const WIFI_ROWS: usize = maxos_rt::abi::wifi::MAX_APS;

const FIELDS: usize = 4;
const ADDR: usize = 0;
const PREFIX: usize = 1;
const GATEWAY: usize = 2;
const DNS: usize = 3;

/// Widgets the page changes.
#[derive(Default)]
pub struct NetIds {
    glyph: WidgetId,
    title: WidgetId,
    caption: WidgetId,
    method: WidgetId,
    details: WidgetId,
    values: [WidgetId; 4],
    traffic: WidgetId,
    config: WidgetId,
    mode: WidgetId,
    auto_hint: WidgetId,
    manual: WidgetId,
    fields: [WidgetId; FIELDS],
    errors: [WidgetId; FIELDS],
    netmask: WidgetId,
    result: WidgetId,
    result_error: WidgetId,
    apply: WidgetId,
    note: WidgetId,
    wifi_sub: WidgetId,
    wifi_state: WidgetId,
    wifi_list: WidgetId,
    wifi_rows: [WidgetId; WIFI_ROWS],
    wifi_ssids: [WidgetId; WIFI_ROWS],
    wifi_sigs: [WidgetId; WIFI_ROWS],
    wifi_locks: [WidgetId; WIFI_ROWS],
    wifi_secs: [WidgetId; WIFI_ROWS],
    wifi_btns: [WidgetId; WIFI_ROWS],
    wifi_pw_box: WidgetId,
    wifi_pw_label: WidgetId,
    wifi_pw_field: WidgetId,
    wifi_msg: WidgetId,
}

/// Number of rows of the details block (see `detail_values`).
const DETAIL_ROWS: usize = 4;

/// The name of detail row `k` (a function: `tr` cannot run in a `const`).
fn detail_row(k: usize) -> &'static str {
    match k {
        0 => tr("IP address"),
        1 => tr("Gateway"),
        2 => tr("DNS servers"),
        _ => tr("MAC address"),
    }
}

/// A form row: title, field, a note beside it; the field's error message below.
fn field_row(
    b: &mut Builder<'_, Msg>,
    title: &str,
    placeholder: &str,
    width: i32,
    field: &mut WidgetId,
    error: &mut WidgetId,
    side: Option<&mut WidgetId>,
) {
    b.column().spacing(4).children(|b| {
        b.row()
            .spacing(16)
            .min_height(36)
            .align_items(Align::Center)
            .children(|b| {
                b.label(title).width(120);
                b.text_field("")
                    .placeholder(placeholder)
                    .width(width)
                    .on_change(Msg::Net(NetMsg::Edited))
                    .on_submit(Msg::Net(NetMsg::Apply))
                    .bind(field);
                match side {
                    Some(id) => {
                        b.label("").dim().small().fill().bind(id);
                    }
                    None => {
                        b.spacer();
                    }
                }
            });
        // Under the field (title width + spacing).
        b.row().insets(Insets::new(136, 0, 0, 0)).children(|b| {
            b.label("")
                .tone(Tone::Danger)
                .small()
                .wrap()
                .fill()
                .visible(false)
                .bind(error);
        });
    });
}

pub fn build(b: &mut Builder<'_, Msg>, ids: &mut NetIds) -> WidgetId {
    page(
        b,
        tr("Network"),
        tr("The wired network connection (IPv4). Changes apply when you press Apply."),
        |b| {
            b.card().spacing(12).children(|b| {
                b.row()
                    .spacing(14)
                    .align_items(Align::Center)
                    .children(|b| {
                        // A canvas rather than an icon widget: its colour follows the state.
                        b.canvas(Color::TRANSPARENT)
                            .width(32)
                            .height(32)
                            .on_event(|e| Msg::Net(NetMsg::Glyph(e)))
                            .bind(&mut ids.glyph);
                        b.column().spacing(2).fill().children(|b| {
                            b.heading(tr("Network")).bind(&mut ids.title);
                            b.caption("").wrap().bind(&mut ids.caption);
                        });
                        b.label("").dim().bind(&mut ids.method);
                    });
                ids.details = b.column().spacing(0).children(|b| {
                    b.separator();
                    for k in 0..DETAIL_ROWS {
                        b.row().spacing(16).min_height(26).children(|b| {
                            b.label(detail_row(k)).dim().width(120);
                            b.label("").fill().bind(&mut ids.values[k]);
                        });
                    }
                    b.label("").small().dim().bind(&mut ids.traffic);
                });
            });
            b.card().spacing(8).children(|b| {
                b.row()
                    .spacing(14)
                    .align_items(Align::Center)
                    .children(|b| {
                        b.icon(Icon::Wifi, 32).tone(Tone::Dim);
                        b.column().spacing(2).fill().children(|b| {
                            b.heading(tr("Wi-Fi"));
                            b.caption(tr("No Wi-Fi adapter detected"))
                                .wrap()
                                .bind(&mut ids.wifi_sub);
                        });
                        b.label(tr("No Wi-Fi adapter"))
                            .dim()
                            .bind(&mut ids.wifi_state);
                        b.button(tr("Refresh"))
                            .on_click(Msg::Net(NetMsg::WifiRefresh));
                    });
                ids.wifi_list = b.column().spacing(4).visible(false).children(|b| {
                    b.separator();
                    for k in 0..WIFI_ROWS {
                        ids.wifi_rows[k] = b
                            .row()
                            .spacing(10)
                            .min_height(34)
                            .align_items(Align::Center)
                            .visible(false)
                            .children(|b| {
                                b.icon(Icon::Wifi, 16).tone(Tone::Dim);
                                b.label("").dim().small().width(38).bind(&mut ids.wifi_sigs[k]);
                                b.label("").fill().bind(&mut ids.wifi_ssids[k]);
                                b.icon(Icon::Lock, 14)
                                    .tone(Tone::Dim)
                                    .visible(false)
                                    .bind(&mut ids.wifi_locks[k]);
                                b.label("").dim().small().width(64).bind(&mut ids.wifi_secs[k]);
                                b.button(tr("Connect"))
                                    .on_click(Msg::Net(NetMsg::WifiConnect(k)))
                                    .bind(&mut ids.wifi_btns[k]);
                            });
                    }
                });
                ids.wifi_pw_box = b.column().spacing(6).visible(false).children(|b| {
                    b.separator();
                    b.label("").small().bind(&mut ids.wifi_pw_label);
                    b.row()
                        .spacing(8)
                        .align_items(Align::Center)
                        .children(|b| {
                            b.text_field("")
                                .placeholder(tr("WPA2 password"))
                                .width(220)
                                .on_submit(Msg::Net(NetMsg::WifiSubmitPassword))
                                .bind(&mut ids.wifi_pw_field);
                            b.button(tr("Connect"))
                                .primary()
                                .on_click(Msg::Net(NetMsg::WifiSubmitPassword));
                            b.button(tr("Cancel"))
                                .on_click(Msg::Net(NetMsg::WifiCancelPassword));
                        });
                });
                b.label("")
                    .small()
                    .wrap()
                    .visible(false)
                    .bind(&mut ids.wifi_msg);
            });
            ids.config = b.card().spacing(10).children(|b| {
                b.heading(tr("Configuration"));
                b.segmented(&[tr("Automatic (DHCP)"), tr("Manual")], 0)
                    .on_select(|i| Msg::Net(NetMsg::Mode(i)))
                    .bind(&mut ids.mode);
                b.caption(
                    tr("The network's DHCP server assigns the address, the gateway and the DNS server."),
                )
                .wrap()
                .bind(&mut ids.auto_hint);
                ids.manual = b.column().spacing(2).visible(false).children(|b| {
                    let [fa, fp, fg, fd] = &mut ids.fields;
                    let [ea, ep, eg, ed] = &mut ids.errors;
                    field_row(b, tr("IP address"), "192.168.1.20", 200, fa, ea, None);
                    field_row(b, tr("Prefix length"), "24", 64, fp, ep, Some(&mut ids.netmask));
                    field_row(b, tr("Gateway"), tr("Optional"), 200, fg, eg, None);
                    field_row(b, tr("DNS server"), tr("Optional"), 200, fd, ed, None);
                });
                b.separator();
                b.row()
                    .spacing(16)
                    .min_height(40)
                    .align_items(Align::Center)
                    .children(|b| {
                        b.caption(tr("Saved in /data/etc/net.conf and used again at every start."))
                            .wrap()
                            .fill();
                        b.button(tr("Apply"))
                            .primary()
                            .enabled(false)
                            .on_click(Msg::Net(NetMsg::Apply))
                            .bind(&mut ids.apply);
                    });
                b.label("").small().wrap().visible(false).bind(&mut ids.result);
                b.label("")
                    .small()
                    .tone(Tone::Danger)
                    .wrap()
                    .visible(false)
                    .bind(&mut ids.result_error);
                b.caption("").wrap().visible(false).bind(&mut ids.note);
            });
        },
    )
}

/// What the configuration card asks for.
#[derive(Clone, PartialEq)]
enum Want {
    Dhcp,
    Static(conf::Static),
}

pub struct NetPage {
    pub ids: NetIds,
    cx: Context<Msg>,
    watch: Option<net::Watch>,
    resource: Option<Handle>,
    iface: Option<Interface>,
    /// The user changed the mode or a field since the page last followed the interface.
    dirty: bool,
    shown: bool,
    tick: Option<SourceId>,
    /// The last status logged (one line per change, for automated checks).
    logged: String,
    /// Cached scanned Wi-Fi APs: `(ssid, security)`.
    wifi_aps: Vec<(String, u8)>,
    /// Index in `wifi_aps` awaiting a WPA2 password.
    wifi_pending: Option<usize>,
}

fn ip(a: Ipv4Addr) -> String {
    format!("{a}")
}

fn mac_text(m: [u8; 6]) -> String {
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        m[0], m[1], m[2], m[3], m[4], m[5]
    )
}

/// "1.2 MiB", "980 KiB", "312 bytes".
fn bytes_text(b: u64) -> String {
    if b < 1024 {
        format!("{b} bytes")
    } else {
        crate::size_text(b)
    }
}

impl NetPage {
    pub fn new(ids: NetIds, cx: &Context<Msg>) -> NetPage {
        let watch = net::Watch::new().ok();
        if let Some(w) = &watch {
            let _ = cx.watch(w, net::Watch::SIGNAL, |_| Msg::Net(NetMsg::Changed));
        }
        NetPage {
            ids,
            cx: cx.clone(),
            watch,
            resource: maxos_rt::process::take_startup_handle_of_type(maxos_rt::abi::obj::RESOURCE),
            iface: None,
            dirty: false,
            shown: false,
            tick: None,
            logged: String::new(),
            wifi_aps: Vec::new(),
            wifi_pending: None,
        }
    }

    /// First fill (the page is built hidden).
    pub fn init(&mut self, ui: &mut Ui<Msg>) {
        self.refresh(ui);
    }

    pub fn update(&mut self, ui: &mut Ui<Msg>, m: NetMsg) {
        match m {
            NetMsg::Changed => self.refresh(ui),
            NetMsg::Tick => {
                if let Ok(i) = net::interface() {
                    self.traffic(ui, &i);
                }
            }
            NetMsg::Mode(k) => {
                self.dirty = true;
                if k == 1 && ui.text(self.ids.fields[ADDR]).is_empty() {
                    self.prefill(ui);
                }
                self.show_mode(ui, k);
                self.validate(ui);
            }
            NetMsg::Edited => {
                self.dirty = true;
                self.validate(ui);
            }
            NetMsg::Apply => self.apply(ui),
            NetMsg::Glyph(CanvasEvent::Resized(_)) => self.draw_glyph(ui),
            NetMsg::Glyph(_) => {}
            NetMsg::WifiRefresh => self.refresh_wifi(ui),
            NetMsg::WifiConnect(idx) => self.connect_wifi_row(ui, idx),
            NetMsg::WifiSubmitPassword => self.submit_wifi_password(ui),
            NetMsg::WifiCancelPassword => {
                self.wifi_pending = None;
                ui.set_text(self.ids.wifi_pw_field, "");
                ui.set_visible(self.ids.wifi_pw_box, false);
            }
        }
    }

    /// The status icon, in the accent colour while connected.
    pub fn draw_glyph(&mut self, ui: &mut Ui<Msg>) {
        let present = self.iface.as_ref().is_some_and(|i| i.present);
        let on = self
            .iface
            .as_ref()
            .is_some_and(|i| i.present && i.link_up && i.addr.is_some());
        ui.draw_canvas(self.ids.glyph, |d| {
            let t = d.theme;
            let color = if on {
                t.colors.accent
            } else {
                t.colors.text_dim
            };
            let size = d.size();
            d.canvas.clear(Color::TRANSPARENT);
            let r = maxos_gfx::Rect::new(0, 0, size.w, size.h);
            let icon = if present { Icon::Ethernet } else { Icon::Network };
            d.icons
                .draw_centered(&mut d.canvas, icon, r, size.w.min(size.h), color);
        });
    }

    /// The page became shown or hidden, or the window was minimized or restored: the
    /// counters tick only while they can be seen.
    pub fn set_shown(&mut self, ui: &mut Ui<Msg>, shown: bool) {
        self.shown = shown;
        let want = shown && self.iface.as_ref().is_some_and(|i| i.present);
        match (want, self.tick) {
            (true, None) => {
                self.tick = Some(self.cx.every_visible(1000, Msg::Net(NetMsg::Tick)));
                if let Ok(i) = net::interface() {
                    self.traffic(ui, &i);
                }
            }
            (false, Some(t)) => {
                self.cx.cancel(t);
                self.tick = None;
            }
            _ => {}
        }
    }

    fn refresh_wifi(&mut self, ui: &mut Ui<Msg>) {
        use maxos_rt::abi::wifi;
        self.wifi_aps.clear();
        let Ok(wi) = net::wifi_info() else { return };
        if wi.flags & wifi::FLAG_PRESENT == 0 {
            ui.set_text(self.ids.wifi_sub, tr("No Wi-Fi adapter detected"));
            ui.set_text(self.ids.wifi_state, tr("No Wi-Fi adapter"));
            ui.set_visible(self.ids.wifi_list, false);
            ui.set_visible(self.ids.wifi_pw_box, false);
            return;
        }
        if wi.flags & wifi::FLAG_RF_KILL != 0 {
            ui.set_text(self.ids.wifi_sub, tr("Hardware RF-kill switch is on."));
            ui.set_text(self.ids.wifi_state, tr("Off"));
            ui.set_visible(self.ids.wifi_list, false);
            ui.set_visible(self.ids.wifi_pw_box, false);
            return;
        }
        let connected = wi.flags & wifi::FLAG_CONNECTED != 0;
        let active_len = (wi.active_ssid_len as usize).min(32);
        let active_ssid = core::str::from_utf8(&wi.active_ssid[..active_len]).unwrap_or("");
        if connected && !active_ssid.is_empty() {
            ui.set_text(
                self.ids.wifi_sub,
                &format!("Intel 7265 · {} · {}", mac_text(wi.mac), active_ssid),
            );
            ui.set_text(self.ids.wifi_state, tr("Connected"));
        } else {
            ui.set_text(self.ids.wifi_sub, &format!("Intel 7265 · {}", mac_text(wi.mac)));
            ui.set_text(self.ids.wifi_state, tr("Ready"));
        }

        let n = (wi.ap_count as usize).min(WIFI_ROWS);
        let mut shown_rows = 0usize;
        for ap in wi.aps.iter().take(n) {
            let len = (ap.ssid_len as usize).min(32);
            let Ok(s) = core::str::from_utf8(&ap.ssid[..len]) else {
                continue;
            };
            if s.is_empty() {
                continue;
            }
            let k = shown_rows;
            self.wifi_aps.push((String::from(s), ap.security));
            let is_active = connected && s == active_ssid;
            ui.set_text(self.ids.wifi_sigs[k], &format!("{}%", ap.signal.min(100)));
            ui.set_text(self.ids.wifi_ssids[k], s);
            ui.set_visible(self.ids.wifi_locks[k], ap.security != wifi::SEC_OPEN);
            let sec_text = match ap.security {
                wifi::SEC_OPEN => tr("Open"),
                wifi::SEC_WPA2 => "WPA2",
                _ => "WEP/WPA",
            };
            ui.set_text(self.ids.wifi_secs[k], sec_text);
            ui.set_text(
                self.ids.wifi_btns[k],
                if is_active { tr("Connected") } else { tr("Connect") },
            );
            ui.set_enabled(self.ids.wifi_btns[k], !is_active);
            ui.set_visible(self.ids.wifi_rows[k], true);
            shown_rows += 1;
        }
        for k in shown_rows..WIFI_ROWS {
            ui.set_visible(self.ids.wifi_rows[k], false);
        }
        ui.set_visible(self.ids.wifi_list, shown_rows > 0);
    }

    fn connect_wifi_row(&mut self, ui: &mut Ui<Msg>, idx: usize) {
        use maxos_rt::abi::wifi;
        let Some((ssid, sec)) = self.wifi_aps.get(idx).cloned() else {
            return;
        };
        if sec == wifi::SEC_OPEN {
            self.wifi_pending = None;
            ui.set_visible(self.ids.wifi_pw_box, false);
            self.do_wifi_connect(ui, &ssid, None);
        } else {
            self.wifi_pending = Some(idx);
            ui.set_text(
                self.ids.wifi_pw_label,
                &tr_fmt("Enter password for {0}:", &[&ssid]),
            );
            ui.set_text(self.ids.wifi_pw_field, "");
            ui.set_visible(self.ids.wifi_pw_box, true);
            ui.set_visible(self.ids.wifi_msg, false);
        }
    }

    fn submit_wifi_password(&mut self, ui: &mut Ui<Msg>) {
        let Some(idx) = self.wifi_pending else { return };
        let Some((ssid, _)) = self.wifi_aps.get(idx).cloned() else {
            return;
        };
        let pw = String::from(ui.text(self.ids.wifi_pw_field));
        if pw.len() < 8 || pw.len() > 63 {
            ui.set_text(
                self.ids.wifi_msg,
                tr("WPA2 passphrase must be 8–63 characters."),
            );
            ui.set_visible(self.ids.wifi_msg, true);
            return;
        }
        self.wifi_pending = None;
        ui.set_visible(self.ids.wifi_pw_box, false);
        self.do_wifi_connect(ui, &ssid, Some(&pw));
    }

    fn do_wifi_connect(&mut self, ui: &mut Ui<Msg>, ssid: &str, passphrase: Option<&str>) {
        let res = match passphrase {
            Some(pw) => net::wifi_connect_psk(ssid, pw),
            None => net::wifi_connect(ssid),
        };
        match res {
            Ok(()) => {
                ui.set_text(
                    self.ids.wifi_msg,
                    &tr_fmt("Connected to {0}.", &[ssid]),
                );
                ui.set_visible(self.ids.wifi_msg, true);
                self.refresh_wifi(ui);
            }
            Err(e) => {
                ui.set_text(
                    self.ids.wifi_msg,
                    &tr_fmt("Wi-Fi connection failed: {0}.", &[net::error_text(e)]),
                );
                ui.set_visible(self.ids.wifi_msg, true);
            }
        }
    }

    fn may_configure(&self) -> bool {
        self.resource.is_some()
            && self
                .iface
                .as_ref()
                .is_some_and(|i| i.present && !i.disabled)
    }

    /// Re-reads the interface (clearing the watch) and shows it.
    fn refresh(&mut self, ui: &mut Ui<Msg>) {
        let i = match &self.watch {
            Some(w) => w.interface(),
            None => net::interface(),
        };
        let Ok(i) = i else { return };
        let ids = &self.ids;
        let (title, caption) = status_text(&i);
        ui.set_text(ids.title, title);
        ui.set_text(ids.caption, &caption);
        let method_text = match (i.present && !i.disabled, i.dhcp.is_some()) {
            (false, _) => String::new(),
            (true, true) => String::from("eth0 \u{b7} DHCP"),
            (true, false) if i.addr.is_some() => alloc::format!("eth0 \u{b7} {}", tr("Manual")),
            (true, false) => String::from("eth0"),
        };
        ui.set_text(ids.method, &method_text);
        // Nothing to configure without an adapter: the status card says why.
        ui.set_visible(ids.details, i.present && !i.disabled);
        ui.set_visible(ids.config, i.present && !i.disabled);
        let v = detail_values(&i);
        for (k, text) in v.iter().enumerate() {
            ui.set_text(ids.values[k], text);
        }
        self.traffic(ui, &i);
        self.refresh_wifi(ui);
        let line = format!(
            "settings: network {}: {} | {} | gateway {} | dns {}",
            title.to_ascii_lowercase(),
            ui.text(self.ids.method),
            v[0],
            v[1],
            v[2]
        );
        if line != self.logged {
            println!("{}", line);
            self.logged = line;
        }
        let mode_changed = self.iface.as_ref().map(|o| o.dhcp.is_some()) != Some(i.dhcp.is_some());
        self.iface = Some(i);
        if !self.dirty || mode_changed {
            // Follow the interface until the user starts editing (and when the mode changes
            // under them, e.g. from a terminal).
            self.dirty = false;
            self.sync_form(ui);
        }
        let ok = self.may_configure();
        ui.set_enabled(self.ids.mode, ok);
        for f in self.ids.fields {
            ui.set_enabled(f, ok);
        }
        let note = self.note();
        ui.set_text(self.ids.note, note);
        ui.set_visible(self.ids.note, !note.is_empty());
        self.validate(ui);
        let shown = self.shown;
        self.set_shown(ui, shown);
        self.draw_glyph(ui);
    }

    fn note(&self) -> &'static str {
        let Some(i) = &self.iface else { return "" };
        if self.resource.is_none() && i.present && !i.disabled {
            tr("Changing the network needs permission: open Settings from the launcher.")
        } else {
            ""
        }
    }

    fn traffic(&mut self, ui: &mut Ui<Msg>, i: &Interface) {
        let r = &i.raw;
        ui.set_text(
            self.ids.traffic,
            &tr_fmt("Received {0} \u{b7} sent {1}", &[bytes_text(r.rx_bytes).as_str(), bytes_text(r.tx_bytes).as_str()]),
        );
    }

    /// The form from the interface: its mode, and its current values as the manual ones.
    fn sync_form(&mut self, ui: &mut Ui<Msg>) {
        let Some(i) = &self.iface else { return };
        let k = if i.dhcp.is_some() || !i.present { 0 } else { 1 };
        ui.set_selected(self.ids.mode, Some(k));
        self.prefill(ui);
        self.show_mode(ui, k);
    }

    fn prefill(&mut self, ui: &mut Ui<Msg>) {
        let Some(i) = &self.iface else { return };
        let (a, p) = i.addr.map_or((String::new(), String::new()), |(a, p)| {
            (ip(a), format!("{p}"))
        });
        ui.set_text(self.ids.fields[ADDR], &a);
        ui.set_text(self.ids.fields[PREFIX], &p);
        ui.set_text(
            self.ids.fields[GATEWAY],
            &i.gateway.map(ip).unwrap_or_default(),
        );
        ui.set_text(
            self.ids.fields[DNS],
            &i.dns.first().copied().map(ip).unwrap_or_default(),
        );
    }

    fn show_mode(&mut self, ui: &mut Ui<Msg>, k: usize) {
        ui.set_visible(self.ids.manual, k == 1);
        ui.set_visible(self.ids.auto_hint, k == 0);
    }

    /// Checks the fields, shows their messages; returns what Apply would do, if valid.
    fn validate(&mut self, ui: &mut Ui<Msg>) -> Option<Want> {
        let manual = ui.selected(self.ids.mode) == Some(1);
        let text: [String; FIELDS] =
            core::array::from_fn(|k| String::from(ui.text(self.ids.fields[k])));
        let mut errs: [Option<&'static str>; FIELDS] = [None; FIELDS];
        let addr = conf::parse_addr(&text[ADDR])
            .map_err(|e| errs[ADDR] = Some(e))
            .ok();
        let prefix = conf::parse_prefix(&text[PREFIX])
            .map_err(|e| errs[PREFIX] = Some(e))
            .ok();
        if let (Some(a), Some(p)) = (addr, prefix)
            && let Err(e) = conf::check_host(a, p)
        {
            errs[ADDR] = Some(e);
        }
        let gateway = match (addr, prefix) {
            (Some(a), Some(p)) => conf::check_gateway(&text[GATEWAY], a, p),
            // Checked against the network once the address and prefix are valid.
            _ => conf::parse_dns(&text[GATEWAY]),
        }
        .map_err(|e| errs[GATEWAY] = Some(e))
        .ok();
        let dns = conf::parse_dns(&text[DNS])
            .map_err(|e| errs[DNS] = Some(e))
            .ok();
        ui.set_text(
            self.ids.netmask,
            &prefix.map_or(String::new(), |p| {
                {
                    let mask = format!("{}", conf::fmt_ip(conf::netmask(p)));
                    tr_fmt("Netmask {0}", &[mask.as_str()])
                }
            }),
        );
        for k in 0..FIELDS {
            let e = errs[k].filter(|_| manual);
            ui.set_text(self.ids.errors[k], e.unwrap_or(""));
            ui.set_visible(self.ids.errors[k], e.is_some());
        }
        let want = if !manual {
            Some(Want::Dhcp)
        } else if let (Some(a), Some(p), Some(g), Some(d)) = (addr, prefix, gateway, dns) {
            Some(Want::Static(conf::Static {
                addr: a,
                prefix: p,
                gateway: g,
                dns: d.into_iter().collect(),
            }))
        } else {
            None
        };
        let changed = want
            .as_ref()
            .is_some_and(|w| Some(w) != self.current().as_ref());
        ui.set_enabled(self.ids.apply, self.may_configure() && changed);
        want
    }

    /// The interface's configuration in the form's terms (`None`: no address, not DHCP).
    fn current(&self) -> Option<Want> {
        let i = self.iface.as_ref()?;
        if i.dhcp.is_some() {
            return Some(Want::Dhcp);
        }
        let (a, p) = i.addr?;
        Some(Want::Static(conf::Static {
            addr: a.0,
            prefix: p,
            gateway: i.gateway.map(|g| g.0),
            dns: i.dns.iter().take(1).map(|d| d.0).collect(),
        }))
    }

    fn apply(&mut self, ui: &mut Ui<Msg>) {
        // Enter in a field lands here too: only what the enabled button would do.
        let Some(want) = self.validate(ui) else {
            return;
        };
        if !self.may_configure() || Some(&want) == self.current().as_ref() {
            return;
        }
        let Some(res) = &self.resource else { return };
        let c = match &want {
            Want::Dhcp => conf::NetConf::Dhcp,
            Want::Static(s) => conf::NetConf::Static(s.clone()),
        };
        let what = describe(&c);
        let (text, failed) = match net::apply_conf(res, &c) {
            Err(e) => {
                println!("settings: network {} failed: {:?}", what, e);
                (tr_fmt("Could not apply it: {0}.", &[net::error_text(e)]), true)
            }
            Ok(()) => match net::save_conf(&c) {
                Ok(()) => {
                    println!("settings: network {} applied and saved", what);
                    (
                        String::from(tr("Applied, and saved for the next start.")),
                        false,
                    )
                }
                Err(e) => {
                    println!("settings: network {} applied, not saved: {:?}", what, e);
                    let why = if e == Error::NOT_FOUND {
                        tr("there is no /data disk")
                    } else {
                        tr("/data cannot be written")
                    };
                    let t = tr_fmt("Applied until the next restart: it could not be saved ({0}).", &[why]);
                    (t, true)
                }
            },
        };
        let (show, hide) = if failed {
            (self.ids.result_error, self.ids.result)
        } else {
            (self.ids.result, self.ids.result_error)
        };
        ui.set_text(show, &text);
        ui.set_visible(show, true);
        ui.set_visible(hide, false);
        // What the interface now does arrives through the watch; until then, Apply is done.
        self.dirty = false;
        ui.set_enabled(self.ids.apply, false);
    }
}

fn describe(c: &conf::NetConf) -> String {
    match c {
        conf::NetConf::Dhcp => String::from("dhcp"),
        conf::NetConf::Static(s) => {
            let mut t = format!("static {}/{}", conf::fmt_ip(s.addr), s.prefix);
            if let Some(g) = s.gateway {
                t.push_str(&format!(" gw {}", conf::fmt_ip(g)));
            }
            for d in &s.dns {
                t.push_str(&format!(" dns {}", conf::fmt_ip(*d)));
            }
            t
        }
    }
}

/// The status card's title and caption.
fn status_text(i: &Interface) -> (&'static str, String) {
    if i.disabled {
        return (
            tr("Networking is off"),
            String::from(tr("Started with net=off: only this computer itself (127.0.0.1) can be reached.")),
        );
    }
    if !i.present {
        return (
            tr("No network adapter"),
            String::from(tr("This computer has no network card. Start it with one (cargo xtask run adds one unless --no-net) to connect.")),
        );
    }
    if !i.link_up {
        return (
            tr("Disconnected"),
            String::from(tr("The network link is down: the cable is unplugged or the link was turned off.")),
        );
    }
    match (i.addr, i.dhcp) {
        (Some(_), Some(_)) if i.lease_secs > 0 => (
            tr("Connected"),
            tr_fmt("Wired \u{b7} address assigned by DHCP ({0} lease)", &[lease_text(i.lease_secs).as_str()]),
        ),
        (Some(_), Some(_)) => (
            tr("Connected"),
            String::from(tr("Wired \u{b7} address assigned by DHCP")),
        ),
        (Some(_), None) => (tr("Connected"), String::from(tr("Wired \u{b7} manual address"))),
        (None, Some(_)) => (
            tr("Connecting\u{2026}"),
            String::from(tr("Asking the network for an address (DHCP)\u{2026}")),
        ),
        (None, None) => (
            tr("No address"),
            String::from(tr("Choose Automatic, or enter an address below.")),
        ),
    }
}

/// Values of [`DETAIL_ROWS`].
fn detail_values(i: &Interface) -> [String; 4] {
    let none = || String::from(tr("None"));
    let addr = i.addr.map_or_else(none, |(a, p)| {
        let (ia, pp) = (ip(a), format!("{p}"));
        let nm = format!("{}", conf::fmt_ip(conf::netmask(p)));
        tr_fmt("{0} / {1}  (netmask {2})", &[ia.as_str(), pp.as_str(), nm.as_str()])
    });
    let gw = i.gateway.map_or_else(none, ip);
    let dns = if i.dns.is_empty() {
        none()
    } else {
        let v: Vec<String> = i.dns.iter().map(|d| ip(*d)).collect();
        v.join(", ")
    };
    [addr, gw, dns, mac_text(i.mac)]
}

fn lease_text(s: u32) -> String {
    match s {
        0..=119 => format!("{s} s"),
        120..=7199 => format!("{} min", s / 60),
        7200..=172_799 => format!("{} h", s / 3600),
        _ => {
            let n = s / 86_400;
            let days = format!("{n}");
            if n == 1 {
                tr_fmt("{0} day", &[days.as_str()])
            } else {
                tr_fmt("{0} days", &[days.as_str()])
            }
        }
    }
}

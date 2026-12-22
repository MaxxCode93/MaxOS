//! # maxos-wm — the compositor engine and desktop shell of MaxOS
//!
//! Everything the compositor process does except talking to the kernel: the scene (windows,
//! stacking, focus, move/resize/maximize/minimize/fullscreen, snapping), server-side window
//! decorations, damage-tracked compositing, the client protocol state machine
//! ([`maxos_proto`]), keyboard layouts and auto-repeat, cursor images, and the built-in shell
//! (wallpaper, panel with taskbar / status / clock, app launcher, quick-settings & power menu,
//! Alt-Tab switcher).
//!
//! It is a pure library (`no_std` + `alloc`, no syscalls, no globals, no clock): the host —
//! the compositor's glue binary — feeds input, time and client messages, and drains pixels,
//! damage, client messages, cursor changes and host actions.
//!
//! ## Host contract
//!
//! **Setup.** Parse the fonts once (`maxos_ui::leak_font`), build a [`Config`] (screen size,
//! theme, layout, the launcher's [`AppEntry`] list) and call [`Engine::new`]. Map the
//! framebuffer and wrap it in a `maxos_gfx::Canvas` for every frame.
//!
//! **Inputs** (each takes `now`, a monotonic time in ms):
//! - pointer: [`Engine::pointer_motion`] (absolute screen pixels; scale the tablet's
//!   0..32767 range first), [`Engine::pointer_motion_relative`], [`Engine::pointer_button`]
//!   ([`maxos_proto::Button`]; [`button_from_evdev`] maps `BTN_*`), [`Engine::pointer_scroll`]
//!   (pixels; a wheel notch ≈ [`WHEEL_NOTCH`] px);
//! - keyboard: [`Engine::key`] with raw evdev codes (layout, modifiers, Caps Lock, dead
//!   keys and auto-repeat are done here);
//! - clients: [`Engine::client_connected`] → [`ClientId`], then per message either
//!   [`Engine::client_message`] (raw bytes + handles) or decode yourself and call
//!   [`Engine::client_request`]; [`Engine::client_disconnected`] when the channel closes;
//! - time: [`Engine::tick`] when [`Engine::next_deadline`] passes;
//! - settings: [`Engine::set_status`], [`Engine::set_wall_clock`], [`Engine::set_dark`],
//!   [`Engine::set_layout`], [`Engine::set_reduce_motion`], [`Engine::set_apps`],
//!   [`Engine::resize_screen`], [`Engine::set_timezone`], [`Engine::set_clock_24h`],
//!   [`Engine::set_scale`].
//!
//! **Scale and resolution.** Everything the engine draws (frames, panel, launcher, menus,
//! switcher, cursors) is sized by the UI scale ([`Config::scale`], [`Engine::set_scale`]);
//! positions and sizes in the API stay physical pixels. A scale change keeps each window's
//! logical size and relative position (re-fitting maximized / tiled / fullscreen ones) and
//! tells clients through `Configure` + the settings event. A resolution requested through
//! [`maxos_proto::Setting::Resolution`] is not applied by the engine: it emits
//! [`HostAction::SetResolution`]; the host switches the display and reports the outcome with
//! [`Engine::resolution_changed`].
//!
//! **Desktop settings.** [`Engine::settings`] reports the current [`maxos_proto::Settings`];
//! clients read and change them through the protocol ([`maxos_proto::Request::GetSettings`],
//! [`maxos_proto::Request::SetSetting`]), the user through the shell (quick menu, layout chip).
//! The engine validates and applies every change at once (repaint + client notification) and,
//! for changes made by a client or the user (not the host's own `set_*` calls), emits
//! [`HostAction::SettingChanged`] so the host can persist it. [`prefs`] is the pure parser /
//! serializer of the preferences file and the defaults < file < command line resolution.
//!
//! **Client memory.** When a client attaches a buffer ([`maxos_proto::Request::AttachBuffer`],
//! one `Vmo` handle), the glue maps the `Vmo` read-only. On commit the engine copies the
//! damaged rows through the glue's [`ClientMemory`] into its own private copy, so a client
//! drawing during the copy cannot tear the screen and the client buffer is never read while
//! compositing. When the engine no longer needs a buffer it emits
//! [`HostAction::ReleaseBuffer`] (unmap + close the handle).
//!
//! **Outputs.**
//! - pixels: when [`Engine::frame_due`]`(now)`, call [`Engine::render`] with a canvas over
//!   the framebuffer; it returns the damaged [`maxos_gfx::Region`] to present (flush exactly
//!   those rectangles). Frames are paced to [`Config::frame_interval_ms`].
//! - client messages: [`Engine::next_event`] until `None` → encode with
//!   [`maxos_proto::Event::encode`] and write to the client's channel;
//! - host actions: [`Engine::next_action`] ([`HostAction`]: launch, power off, reboot,
//!   release a buffer, disconnect a misbehaving client);
//! - cursor: [`Engine::take_cursor`] (image changed: upload [`Engine::cursor_image`] with
//!   its hotspot, or hide) and [`Engine::pointer`] (move the hardware cursor). With
//!   [`Config::software_cursor`] the engine draws the cursor itself instead.
//!
//! **Idle.** With nothing animating, no key held and no commits, [`Engine::next_deadline`]
//! is only the clock's next minute (or `None` with [`Config::clock`] off), and `tick`/`render`
//! do no work and allocate nothing.
//!
//! ```ignore
//! // The glue loop (pseudo-Rust; `sys` is the MaxOS syscall layer).
//! let mut eng = Engine::new(config, fonts);
//! loop {
//!     let deadline = eng.next_deadline();               // None: sleep until an event
//!     let ready = sys::wait_many(&handles, deadline);   // input queue, listener, clients
//!     let now = sys::monotonic_ms();
//!     for ev in input_queue.drain() {
//!         match ev {
//!             Abs { x, y } => eng.pointer_motion(now, x * w / 32768, y * h / 32768),
//!             Key { code, down } if code >= 0x110 => {
//!                 if let Some(b) = button_from_evdev(code) { eng.pointer_button(now, b, down) }
//!             }
//!             Key { code, down } => eng.key(now, code, down),
//!             Wheel { notches } => eng.pointer_scroll(now, 0, -notches * WHEEL_NOTCH),
//!         }
//!     }
//!     if let Some(ch) = listener.accept() {
//!         match eng.client_connected() { Some(id) => clients.insert(id, ch), None => drop(ch) }
//!     }
//!     for (id, ch) in clients.readable() {
//!         while let Some((bytes, handles)) = ch.read() {              // bounded per loop
//!             match maxos_proto::Request::decode(&bytes, &handles) {
//!                 Ok(req) => {
//!                     if let Request::AttachBuffer { buffer, .. } = &req { maps.map(id, *buffer) }
//!                     eng.client_request(now, id, req, &maps);
//!                 }
//!                 Err(_) => eng.client_message(now, id, &bytes, &handles, &maps), // reports it
//!             }
//!         }
//!         if ch.closed() { eng.client_disconnected(now, id) }
//!     }
//!     eng.tick(now);
//!     if eng.frame_due(now) {
//!         let damage = eng.render(now, &mut fb_canvas);
//!         display.present(damage.rects());
//!     }
//!     while let Some((id, ev)) = eng.next_event() { ev.encode(&mut buf, &mut hs)?; clients[id].write(&buf) }
//!     while let Some(a) = eng.next_action() { /* Launch → spawn, PowerOff → psci, ReleaseBuffer → unmap+close, ... */ }
//!     if let Some(c) = eng.take_cursor() { gpu.set_cursor(c.map(|k| eng.cursor_image(k))) }
//!     gpu.move_cursor(eng.pointer());
//! }
//! ```
//!
//! ## Limits (per client, enforced; violations answer [`maxos_proto::Event::Error`], then
//! disconnect after [`MAX_ERRORS`])
//!
//! [`MAX_CLIENTS`] clients, [`MAX_WINDOWS_PER_CLIENT`] windows each ([`MAX_WINDOWS`] in
//! total), window and buffer sides ≤ [`MAX_WINDOW_DIM`], [`MAX_CLIENT_PIXELS`] pixels of
//! window copies per client (32 MiB), [`MAX_QUEUED_EVENTS`] undrained events per client.
//! Damage outside the buffer is clipped, commits without a buffer are rejected, a vanished
//! client's windows close with an animation drawn from the compositor's own copies.
//!
//! ## Shortcuts
//!
//! Alt+Tab / Alt+Shift+Tab: window switcher (release Alt to pick). Logo tapped alone or
//! Alt+F1: launcher (type to filter, arrows, Enter). Alt+F4: close. Alt+F10: maximize.
//! Alt+F11: fullscreen. Logo+Up: maximize, Logo+Down: restore / minimize, Logo+Left/Right:
//! tile to a half. Double-click a title bar: maximize. Drag a title bar to the top edge to
//! maximize, to the left/right edge to tile.
#![no_std]
#![warn(missing_docs)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod apps;
mod clients;
mod cursor;
mod desktop;
mod engine;
mod input;
pub mod keymap;
mod lock;
mod look;
pub mod prefs;
mod render;
mod shell;
mod window;
mod wm;

use alloc::string::String;
use alloc::vec::Vec;

pub use cursor::{CursorImage, CursorKind, CursorSet};
pub use desktop::{DesktopEntry, DesktopItemKind};
pub use engine::{Engine, Stats, WindowInfo};
pub use keymap::{KeyEvent, Keyboard, Layout};
pub use lock::{ElevationRequest, SessionState, SessionUser};
pub use maxos_i18n::Lang;
pub use maxos_gfx::{Point, Rect, Region, Size};
pub use maxos_ui::{Fonts, Icon};
pub use window::Mode;

/// Maximum simultaneously connected clients.
pub const MAX_CLIENTS: usize = 64;
/// Maximum windows per client.
pub const MAX_WINDOWS_PER_CLIENT: usize = 16;
/// Maximum windows overall.
pub const MAX_WINDOWS: usize = 256;
/// Largest window content / buffer side in pixels.
pub const MAX_WINDOW_DIM: i32 = 8192;
/// Pixels of compositor-side window copies a client may own (32 MiB).
pub const MAX_CLIENT_PIXELS: usize = 8 * 1024 * 1024;
/// Undrained events per client before it is disconnected.
pub const MAX_QUEUED_EVENTS: usize = 1024;
/// Protocol errors tolerated before a client is disconnected.
pub const MAX_ERRORS: u32 = 32;
/// Pixels per wheel notch (suggested scale for [`Engine::pointer_scroll`]).
pub const WHEEL_NOTCH: i32 = 48;

/// Identifies a connected client (assigned by [`Engine::client_connected`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientId(pub u32);

/// An application the launcher offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    /// Display name.
    pub name: String,
    /// Icon.
    /// App icon shown in the toast header.
    pub icon: Icon,
    /// What the host runs ([`HostAction::Launch`]), e.g. a path in the initramfs.
    pub command: String,
}

impl AppEntry {
    /// Convenience constructor.
    pub fn new(name: &str, icon: Icon, command: &str) -> AppEntry {
        AppEntry { name: String::from(name), icon, command: String::from(command) }
    }
}

/// Battery state shown in the panel, when the machine has one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Battery {
    /// Charge in percent (0..=100).
    pub percent: u8,
    /// Charging (AC connected and charge rising).
    pub charging: bool,
}

/// Kind of primary network connection shown in the panel and flyout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetworkKind {
    /// No active connection.
    #[default]
    None,
    /// Wired Ethernet connection (`eth0`).
    Ethernet,
    /// Wireless connection (`iwm`).
    Wifi,
}

/// Summary of one scanned Wi-Fi access point for [`NetworkStatus`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WifiScanAp {
    /// Network SSID (UTF-8, truncated to `ssid_len` bytes).
    pub ssid: [u8; 32],
    /// Valid byte length of [`Self::ssid`].
    pub ssid_len: u8,
    /// Signal quality (`0..=100`).
    pub signal: u8,
    /// True when the network requires authentication (WEP/WPA/WPA2).
    pub secured: bool,
}

impl WifiScanAp {
    /// SSID as a UTF-8 slice.
    pub fn ssid_str(&self) -> &str {
        let n = (self.ssid_len as usize).min(self.ssid.len());
        core::str::from_utf8(&self.ssid[..n]).unwrap_or("")
    }
}

/// Network adapter and IPv4 summary shown in the panel, tooltip and flyout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetworkStatus {
    /// Active connection type (`None` when no adapter or link is down).
    pub kind: NetworkKind,
    /// True when at least one wired adapter (`eth0`) is present.
    pub eth_present: bool,
    /// True when the wired link is up (`FLAG_LINK_UP`).
    pub eth_link_up: bool,
    /// True when networking was disabled with `net=off`.
    pub disabled: bool,
    /// True when an IPv4 address is configured.
    pub has_ip: bool,
    /// Configured IPv4 address.
    pub ipv4: [u8; 4],
    /// Subnet prefix length (e.g. `24`).
    pub prefix: u8,
    /// Default gateway IPv4 (`[0; 4]` when absent).
    pub gateway: [u8; 4],
    /// True when a default gateway is configured.
    pub has_gateway: bool,
    /// Primary and secondary DNS IPv4s.
    pub dns: [[u8; 4]; 2],
    /// Number of valid entries in [`Self::dns`] (`0..=2`).
    pub dns_count: u8,
    /// True when DHCP is active on the interface.
    pub dhcp: bool,
    /// True when a Wi-Fi adapter (`iwm`) is present.
    pub wifi_present: bool,
    /// Connected Wi-Fi SSID (UTF-8, truncated to `wifi_ssid_len` bytes).
    pub wifi_ssid: [u8; 32],
    /// Valid byte length of [`Self::wifi_ssid`].
    pub wifi_ssid_len: u8,
    /// Wi-Fi signal strength (0..=100) when connected.
    pub wifi_signal: u8,
    /// Up to 6 scanned Wi-Fi access points for the network flyout.
    pub wifi_aps: [WifiScanAp; 6],
    /// Number of valid entries in [`Self::wifi_aps`] (`0..=6`).
    pub wifi_ap_count: u8,
}

impl NetworkStatus {
    /// True when the active connection has both an IPv4 address and a gateway.
    pub fn has_internet(&self) -> bool {
        !self.disabled && self.has_ip && self.has_gateway && (self.eth_link_up || self.kind == NetworkKind::Wifi)
    }

    /// True when the link is up and waiting for an address (e.g. DHCP).
    pub fn is_waiting_ip(&self) -> bool {
        !self.disabled && ((self.eth_present && self.eth_link_up && !self.has_ip) || (self.kind == NetworkKind::Wifi && !self.has_ip))
    }

    /// Connected Wi-Fi SSID as a UTF-8 slice (empty when none).
    pub fn wifi_ssid_str(&self) -> &str {
        let n = (self.wifi_ssid_len as usize).min(self.wifi_ssid.len());
        core::str::from_utf8(&self.wifi_ssid[..n]).unwrap_or("")
    }
}

/// System status shown in the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// CPU load in percent (0..=100).
    pub cpu: u8,
    /// Memory in use (any unit, same as `mem_total`).
    pub mem_used: u64,
    /// Total memory.
    pub mem_total: u64,
    /// Battery, `None` on machines without one (the panel shows no item then).
    pub battery: Option<Battery>,
    /// Network interface and connectivity summary.
    pub network: NetworkStatus,
}

/// Notification urgency: critical toasts stay until closed and show over fullscreen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Urgency {
    #[default]
    /// Expires after the timeout; hidden under fullscreen and do-not-disturb.
    Normal,
    /// Stays until closed; shows over fullscreen and do-not-disturb.
    Critical,
}

/// A notification toast (bottom-right, above the panel). Built by the host or, later,
/// by apps through the compositor protocol; shown with [`Engine::push_notification`].
#[derive(Clone, Debug)]
pub struct Notification {
    /// App icon shown in the toast header.
    pub icon: Icon,
    /// App name shown in the toast header.
    pub app: String,
    /// Toast title (one line, elided).
    pub title: String,
    /// Toast body (wrapped, up to three lines).
    pub body: String,
    /// Normal or critical (see [`Urgency`]).
    pub urgency: Urgency,
    /// Expiry in ms (0 = default; critical toasts never expire).
    pub timeout_ms: u32,
}

impl Notification {
    /// A normal-urgency notification with no body and the default timeout.
    pub fn new(icon: Icon, app: &str, title: &str) -> Notification {
        Notification { icon, app: String::from(app), title: String::from(title), body: String::new(), urgency: Urgency::Normal, timeout_ms: 0 }
    }
    /// Set the body text.
    pub fn body(mut self, body: &str) -> Notification {
        self.body = String::from(body);
        self
    }
    /// Set the urgency.
    pub fn urgency(mut self, urgency: Urgency) -> Notification {
        self.urgency = urgency;
        self
    }
    /// Set the expiry in ms (0 = default; critical never expires).
    pub fn timeout_ms(mut self, timeout_ms: u32) -> Notification {
        self.timeout_ms = timeout_ms;
        self
    }
}

/// Engine configuration.
#[derive(Clone, Debug)]
pub struct Config {
    /// Screen size in pixels.
    pub screen: Size,
    /// Start in the dark theme.
    pub dark: bool,
    /// Keyboard layout.
    pub layout: Layout,
    /// No animations.
    pub reduce_motion: bool,
    /// Draw the cursor into the framebuffer (fallback when there is no hardware cursor).
    pub software_cursor: bool,
    /// Cursor image size in pixels at 100 % (32 = 1×); images are rasterized at this size
    /// times the UI scale, at most 64.
    pub cursor_size: i32,
    /// UI scale in percent (one of [`maxos_proto::SCALES`]; lowered to
    /// [`maxos_proto::clamp_scale`] if the screen is too small for it).
    pub scale: u16,
    /// The mode the display booted in (offered by the Settings app; default: `screen`).
    pub boot_screen: Option<Size>,
    /// The display cannot change mode (firmware framebuffer): only `screen` is offered.
    pub fixed_resolution: bool,
    /// Minimum time between frames (ms); 16 ≈ 60 Hz.
    pub frame_interval_ms: u32,
    /// Show the clock (wakes the engine once a minute).
    pub clock: bool,
    /// Time zone the host's wall clock is shifted by (minutes east of UTC; reported in
    /// [`Engine::settings`], see [`Engine::set_timezone`]).
    pub tz_minutes: i32,
    /// 24-hour panel clock (`false`: 12-hour with AM/PM).
    pub clock_24h: bool,
    /// Interface language (the desktop's own texts are not translated yet).
    pub language: Lang,
    /// Wallpaper preset (`0`: MaxOS, `1`: Waves, `2`: Aurora, `3`: Minimal).
    pub wallpaper: u8,
    /// Accent colour preset (`0`: Mint, `1`: Blue, `2`: Violet, `3`: Amber, `4`: Coral).
    pub accent: u8,
    /// Desktop icon size (`0`: Small, `1`: Medium, `2`: Large).
    pub desktop_icon_size: u8,
    /// Compact taskbar (`true`: 40 px, `false`: 48 px).
    pub panel_compact: bool,
    /// Delay before key auto-repeat (ms).
    pub repeat_delay_ms: u16,
    /// Auto-repeat interval (ms).
    pub repeat_interval_ms: u16,
    /// Apps offered by the launcher.
    pub apps: Vec<AppEntry>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            screen: Size::new(1280, 800),
            dark: false,
            layout: Layout::Us,
            reduce_motion: false,
            software_cursor: false,
            cursor_size: 32,
            scale: 100,
            boot_screen: None,
            fixed_resolution: false,
            frame_interval_ms: 16,
            clock: true,
            tz_minutes: 0,
            clock_24h: false,
            language: Lang::En,
            wallpaper: 0,
            accent: 0,
            desktop_icon_size: 1,
            panel_compact: false,
            repeat_delay_ms: 500,
            repeat_interval_ms: 33,
            apps: Vec::new(),
        }
    }
}

/// Something only the host can do, drained with [`Engine::next_action`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostAction {
    /// Start an app (the launcher's [`AppEntry::command`]).
    Launch {
        /// The command.
        command: String,
    },
    /// Associate the Wi-Fi adapter to an open network by SSID.
    WifiConnect {
        /// Target SSID.
        ssid: String,
    },
    /// Create a new folder on the user's Desktop and refresh desktop icons.
    DesktopNewFolder,
    /// Delete a file or folder on the user's Desktop (moves to Trash) and refresh desktop icons.
    DesktopDelete {
        /// Absolute path inside `/Data/Users/Max/Desktop`.
        path: String,
    },
    /// Permanently delete a file or folder on the user's Desktop (`Shift+Delete`).
    DesktopDeletePermanent {
        /// Absolute path inside `/Data/Users/Max/Desktop`.
        path: String,
    },
    /// Empty the user's Trash (`/Data/Users/Max/.Trash`) and refresh desktop icons.
    DesktopEmptyTrash,
    /// Paste (copy or move) files/folders from the clipboard onto the user's Desktop.
    DesktopPaste {
        /// Source paths (one per clipboard line).
        paths: alloc::vec::Vec<String>,
        /// True for Cut (`Ctrl+X`), false for Copy (`Ctrl+C`).
        cut: bool,
    },
    /// Refresh the desktop icons from `/Data/Users/Max/Desktop`.
    DesktopRefresh,
    /// Persist desktop grid cell positions `(id, col, row)`.
    DesktopSaveLayout {
        /// `(entry_id, col, row)` pairs.
        positions: alloc::vec::Vec<(String, i32, i32)>,
    },
    /// Rename a desktop item (updates `name=` inside `.link` or renames the file/folder).
    DesktopRename {
        /// Absolute path inside `/Data/Users/Max/Desktop`.
        path: String,
        /// New display/file name.
        new_name: String,
    },
    /// Move a desktop file or folder into another desktop folder.
    DesktopMoveToFolder {
        /// Source file or folder path inside `/Data/Users/Max/Desktop`.
        src: String,
        /// Destination folder path inside `/Data/Users/Max/Desktop`.
        dst_dir: String,
    },
    /// Create a `.link` shortcut on the user's Desktop for a launcher app.
    DesktopPinApp {
        /// Display name.
        name: String,
        /// Command to launch.
        command: String,
        /// Icon name (`Icon::name()`).
        icon: String,
    },
    /// User submitted a login or unlock password attempt.
    LoginAttempt {
        /// Target user ID.
        user_id: u16,
        /// Password entered by the user.
        password: String,
    },
    /// Session was locked (`Win+L` or menu).
    LockSession,
    /// User requested to sign out of the active session.
    Logout,
    /// Response to an Admin elevation modal ([]).
    ElevationResponse {
        /// Request ID from [].
        id: u64,
        /// True when the user clicked Authorize, false when cancelled.
        approved: bool,
        /// Admin password entered in the modal.
        password: String,
    },
    /// Power the machine off.
    PowerOff,
    /// Reboot.
    Reboot,
    /// The engine no longer uses this buffer handle: unmap it and close the handle.
    ReleaseBuffer {
        /// Owner.
        client: ClientId,
        /// The handle from [`maxos_proto::Request::AttachBuffer`].
        buffer: u32,
    },
    /// The client misbehaved (too many errors, not draining its events): close its channel
    /// and then call [`Engine::client_disconnected`].
    Disconnect {
        /// The client.
        client: ClientId,
    },
    /// A client or the user changed a desktop setting (already applied and validated):
    /// persist it (see [`prefs`]). Not emitted for the host's own `set_*` calls.
    SettingChanged {
        /// The new value.
        setting: maxos_proto::Setting,
    },
    /// The user asked for another screen mode (validated): switch the display to it, then
    /// call [`Engine::resolution_changed`] with the mode the display is in afterwards
    /// (unchanged if the switch failed).
    SetResolution {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },
    /// A client asked for the active user's public profile ([`maxos_proto::Request::GetProfile`]).
    ProfileQuery {
        /// Requesting client.
        client: ClientId,
    },
    /// A client asked to update the active user's display name.
    SetOwnDisplayName {
        /// Requesting client.
        client: ClientId,
        /// New display name.
        display_name: String,
    },
    /// A client asked to change or clear the active user's own password.
    ChangeOwnPassword {
        /// Requesting client.
        client: ClientId,
        /// Current password (empty if none is set).
        current_password: String,
        /// New password (empty to remove password).
        new_password: String,
    },
}

/// Access to client buffer memory, implemented by the glue over its mappings.
pub trait ClientMemory {
    /// Copies `dst.len()` pixels starting at pixel `offset` (from the start of the mapping)
    /// of `client`'s buffer `buffer` into `dst`. Returns false if the buffer is unknown or
    /// the range is outside the mapping (the commit is then rejected). The engine only asks
    /// for ranges inside `stride × height` of the attached buffer, but the glue must still
    /// bounds-check against the real mapping. Reading shared memory that the client may be
    /// writing concurrently must be done with a raw/volatile copy in the glue.
    fn read(&self, client: ClientId, buffer: u32, offset: usize, dst: &mut [u32]) -> bool;
}

/// A [`ClientMemory`] with no buffers (every commit fails): for tests and for clients that
/// only use the protocol's non-pixel parts.
pub struct NoMemory;

impl ClientMemory for NoMemory {
    fn read(&self, _: ClientId, _: u32, _: usize, _: &mut [u32]) -> bool {
        false
    }
}

/// Maps an evdev button code (`BTN_LEFT` …) to a [`maxos_proto::Button`].
pub fn button_from_evdev(code: u16) -> Option<maxos_proto::Button> {
    use keymap::evdev::*;
    use maxos_proto::Button;
    Some(match code {
        BTN_LEFT => Button::Left,
        BTN_RIGHT => Button::Right,
        BTN_MIDDLE => Button::Middle,
        BTN_SIDE => Button::Back,
        BTN_EXTRA => Button::Forward,
        _ => return None,
    })
}

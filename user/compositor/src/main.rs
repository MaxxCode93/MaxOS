//! compositor: the MaxOS desktop. A thin, single-threaded glue around [`maxos_wm::Engine`]
//! (window management, decorations, shell, compositing — all pure library code): it owns the
//! display, the input queue and the client connections, and feeds the engine events and time.
//!
//! # Event loop
//! One `wait_many` over: the input queue, the `"compositor"` service listener, one timer,
//! `PRESENT_DONE` while a present is in flight, and every client channel (`READABLE` while
//! the client is under its budgets, `WRITABLE` while its outbox is non-empty, `PEER_CLOSED`).
//! Each iteration drains input, reads a bounded number of messages per client, accepts new
//! clients, advances the engine's timers, renders + presents a frame if one is due and none is
//! in flight, then flushes client events, host actions and cursor changes. Idle = blocked in
//! `wait_many` with the timer at the engine's next deadline (the clock's next minute) or, while
//! the panel is visible, the next status sample (every [`STATUS_PERIOD_MS`]).
//!
//! # Frames
//! Damage-only: the engine returns the region it composited; exactly those rectangles are
//! presented. Nothing is drawn while a present is in flight (the host may still be reading
//! the framebuffer). Frames are paced by the engine (`frame_interval_ms`), and the timer is
//! armed early by the measured host timer lateness (macOS coalesces QEMU timers), so frames
//! land on the 60 Hz grid instead of drifting to ~40 fps.
//!
//! # Boot options and rights
//! See [`options::Options`]; init passes the kernel command line as arguments. Startup
//! handles (from init): the display, the input queue and — for power off / reboot from the
//! shell menu — a duplicate of the root resource.

#![no_std]
#![no_main]

extern crate alloc;

mod clients;
mod input;
mod options;
mod prefs;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use maxos_gfx::{Canvas, Font, Size};
use maxos_i18n::{tr, tr_fmt};
use maxos_proto::Request;
use maxos_rt::abi::{WaitItem, limits, obj, signals};
use maxos_rt::display::{self, Display, Framebuffer};
use maxos_rt::handle::{wait_item, wait_many};
use maxos_rt::input::{InputEvent, InputQueue};
use maxos_rt::process::{self, Command};
use maxos_rt::service::{self, Listener};
use maxos_rt::sysinfo::{self, Timer};
use maxos_rt::time::Instant;
use maxos_rt::{Error, Handle, println};
use maxos_wm::{
    Battery, Config, DesktopEntry, DesktopItemKind, Engine, HostAction, Icon, Notification, Status,
    Urgency,
};

use clients::{Buffer, Client, Memory};
use options::Options;

maxos_rt::entry!(main);

/// Status (CPU, memory) sampling period while the panel is visible.
const STATUS_PERIOD_MS: u64 = 2000;
/// Fixed wait items before the client channels: input, listener, timer, display.
const FIXED_ITEMS: usize = 4;
/// Clients the glue serves: one wait slot each, within the kernel's `wait_many` limit.
const MAX_CLIENTS: usize = limits::WAIT_MANY_MAX - FIXED_ITEMS;

fn ms(ns: u64) -> u64 {
    ns / 1_000_000
}

fn load_font(path: &str) -> Option<&'static Font<'static>> {
    let bytes = maxos_rt::fs::map_static(path).ok()?;
    maxos_ui::leak_font(bytes)
}

/// CPU load from the kernel's per-CPU idle counters.
#[derive(Default)]
struct Sampler {
    idle_ns: u64,
    at_ns: u64,
    /// `perfpanel`: this sample is offset.
    flip: bool,
}

impl Sampler {
    fn sample(&mut self) -> Option<Status> {
        let s = sysinfo::system().ok()?;
        let n = (s.cpu_count as usize).clamp(1, s.idle_ns.len());
        let idle: u64 = s.idle_ns[..n].iter().sum();
        let (di, dt) = (
            idle.saturating_sub(self.idle_ns),
            s.uptime_ns.saturating_sub(self.at_ns),
        );
        self.idle_ns = idle;
        self.at_ns = s.uptime_ns;
        let total = dt.saturating_mul(n as u64).max(1);
        let cpu = 100u64.saturating_sub(di.min(total) * 100 / total) as u8;
        Some(Status {
            cpu,
            mem_used: s.total_ram.saturating_sub(s.free_ram) / 1024,
            mem_total: s.total_ram / 1024,
            battery: None,
            ..Default::default()
        })
    }
}

/// Frame-time and latency statistics (logged with the `perf` option).
#[derive(Default)]
struct Perf {
    frames: u32,
    render_ns: u64,
    render_max: u64,
    present_ns: u64,
    pixels: u64,
    window_start: u64,
    /// Kernel time of a key press whose effect has not been presented yet, and the engine's
    /// commit count then.
    key_pending: Option<(u64, u64)>,
    key_lat: Vec<u64>,
}

/// `perf`: a theme switch requested by a client, timed until every window has been
/// repainted by its client and that frame is on screen.
struct ThemeProbe {
    t0: u64,
    windows: usize,
    /// Clients with a window that have not committed since the switch.
    waiting: Vec<maxos_wm::ClientId>,
    /// The frame showing the last repaint is being presented.
    presenting: bool,
}

struct Compositor {
    opts: Options,
    eng: Engine,
    store: prefs::Store,
    #[allow(dead_code)]
    user_store: maxos_app::users::UserStore,
    active_user: maxos_app::users::UserRecord,
    theme_probe: Option<ThemeProbe>,
    display: Display,
    input: InputQueue,
    fb: Framebuffer,
    /// Off-screen frame the engine renders into (same layout as `fb`); only the damaged
    /// rectangles are copied to `fb`, so the screen never shows a half-painted frame.
    back: Vec<u32>,
    listener: Listener,
    timer: Timer,
    root: Option<Handle>,
    /// init's service control, as a launcher holds it (handed on to `services` apps).
    services: Option<Handle>,
    /// Capabilities `apps.conf` grants to launched commands.
    grants: Vec<options::Grant>,
    clients: Vec<Client>,
    decoder: input::Decoder,
    /// Present in flight: (start ns, includes a commit made after a key press).
    in_flight: Option<(u64, bool)>,
    late_ema: u64,
    sampler: Sampler,
    next_status: u64,
    next_clock_sync: u64,
    perf: Perf,
    // Reused buffers (no per-frame allocation).
    rects: Vec<display::Rect>,
    items: Vec<WaitItem>,
    evs: Box<[InputEvent; 256]>,
    msg: Vec<u8>,
    hs: Vec<Handle>,
    raw: Vec<u32>,
    enc: Vec<u8>,
    enc_h: Vec<u32>,
    cursor: Box<[u32; 64 * 64]>,
    first_frame: bool,
    start_ns: u64,
    /// Last logged window list and launcher / switcher state (`wmlog`).
    wm_seen: (Vec<maxos_wm::WindowInfo>, bool, bool),
    desktop_stamp: Option<(u64, u64)>,
    trash_stamp: Option<(u64, u64)>,
}

fn desktop_dir() -> String {
    alloc::format!("{}/Desktop", maxos_rt::env::home())
}

fn desktop_stamp() -> Option<(u64, u64)> {
    maxos_rt::fs::metadata(&desktop_dir())
        .ok()
        .map(|m| (m.mtime, m.size))
}

fn trash_stamp() -> Option<(u64, u64)> {
    maxos_rt::fs::metadata(&maxos_rt::env::trash_dir())
        .ok()
        .map(|m| (m.mtime, m.size))
}

fn load_desktop_positions() -> Vec<(String, (i32, i32))> {
    let path = alloc::format!("{}/.positions", desktop_dir());
    let Ok(txt) = maxos_rt::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in txt.lines() {
        let Some((id, coords)) = line.split_once('=') else { continue };
        let Some((cs, rs)) = coords.split_once(',') else { continue };
        if let (Ok(c), Ok(r)) = (cs.trim().parse::<i32>(), rs.trim().parse::<i32>()) {
            out.push((String::from(id), (c, r)));
        }
    }
    out
}

fn save_desktop_positions(positions: &[(String, i32, i32)]) -> Result<(), maxos_rt::Error> {
    // Live sessions without a persistent /Data disk cannot persist layout; don't spam warnings.
    if maxos_rt::fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_err() {
        return Ok(());
    }
    let dir = desktop_dir();
    maxos_rt::fs::create_dir_all(&dir)?;
    let mut txt = String::new();
    for (id, c, r) in positions {
        txt.push_str(&alloc::format!("{id}={c},{r}\n"));
    }
    maxos_rt::fs::write(&alloc::format!("{dir}/.positions"), txt.as_bytes())
}

fn quote_arg(s: &str) -> String {
    alloc::format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn split_command_args(command: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_arg = false;
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in command.chars() {
        if escape {
            cur.push(ch);
            in_arg = true;
            escape = false;
            continue;
        }
        match quote {
            Some(q) => {
                if ch == '\\' && q == '"' {
                    escape = true;
                } else if ch == q {
                    quote = None;
                } else {
                    cur.push(ch);
                }
                in_arg = true;
            }
            None => {
                if ch == '\\' {
                    escape = true;
                    in_arg = true;
                } else if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_arg = true;
                } else if ch.is_whitespace() {
                    if in_arg {
                        args.push(core::mem::take(&mut cur));
                        in_arg = false;
                    }
                } else {
                    cur.push(ch);
                    in_arg = true;
                }
            }
        }
    }
    if in_arg {
        args.push(cur);
    }
    args
}

fn parse_link(txt: &str) -> (Option<String>, Option<String>, Option<Icon>) {
    let (mut name, mut cmd, mut icon) = (None, None, None);
    for line in txt.lines() {
        let line = line.trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        match k.trim() {
            "name" if !v.is_empty() => name = Some(String::from(v)),
            "command" if !v.is_empty() => cmd = Some(String::from(v)),
            "icon" => icon = Icon::from_name(v),
            _ => {}
        }
    }
    (name, cmd, icon)
}

fn session_users(store: &maxos_app::users::UserStore) -> Vec<maxos_wm::SessionUser> {
    store
        .users
        .iter()
        .map(|u| maxos_wm::SessionUser {
            id: u.id,
            username: u.username.clone(),
            display_name: u.display_name.clone(),
            is_admin: u.is_admin(),
            has_password: u.has_password(),
        })
        .collect()
}

fn build_desktop_icons() -> Vec<DesktopEntry> {
    let positions = load_desktop_positions();
    let cell_for = |id: &str| positions.iter().find(|(k, _)| k == id).map(|(_, p)| *p);

    let mut out = Vec::new();
    out.push(DesktopEntry {
        id: String::from("__this_pc__"),
        label: String::from(tr("This PC")),
        icon: Icon::Computer,
        command: alloc::format!("{} this-pc:", maxos_rt::abi::paths::BIN_FILES),
        path: None,
        kind: DesktopItemKind::ThisPc,
        cell: cell_for("__this_pc__"),
        badge: false,
    });
    let user_home = maxos_rt::env::home();
    let user_name = maxos_rt::env::user();
    out.push(DesktopEntry {
        id: String::from("__user_home__"),
        label: user_name,
        icon: Icon::User,
        command: alloc::format!(
            "{} {}",
            maxos_rt::abi::paths::BIN_FILES,
            quote_arg(&user_home)
        ),
        path: None,
        kind: DesktopItemKind::UserFolder,
        cell: cell_for("__user_home__"),
        badge: false,
    });
    out.push(DesktopEntry {
        id: String::from("__trash__"),
        label: String::from(tr("Trash")),
        icon: Icon::Trash,
        command: alloc::format!(
            "{} {}",
            maxos_rt::abi::paths::BIN_FILES,
            &maxos_rt::env::trash_dir()
        ),
        path: None,
        kind: DesktopItemKind::Trash,
        cell: cell_for("__trash__"),
        badge: maxos_app::trash::count() > 0,
    });
    let dir = desktop_dir();
    if let Ok(rd) = maxos_rt::fs::read_dir(&dir) {
        let mut ents: Vec<(String, bool)> = rd
            .flatten()
            .filter(|e| !e.name.starts_with('.'))
            .map(|e| {
                let is_dir = e.is_dir();
                (e.name, is_dir)
            })
            .collect();
        ents.sort_by(|a, b| (!a.1, a.0.to_lowercase()).cmp(&(!b.1, b.0.to_lowercase())));
        for (name, is_dir) in ents {
            let full = alloc::format!("{dir}/{name}");
            let cell = cell_for(&name);
            if is_dir {
                out.push(DesktopEntry {
                    id: name.clone(),
                    label: name,
                    icon: Icon::Folder,
                    command: alloc::format!("{} {}", maxos_rt::abi::paths::BIN_FILES, quote_arg(&full)),
                    path: Some(full),
                    kind: DesktopItemKind::Folder,
                    cell,
                    badge: false,
                });
            } else if let Some(stem) = name.strip_suffix(".link") {
                let (lname, lcmd, licon) = maxos_rt::fs::read_to_string(&full)
                    .map(|t| parse_link(&t))
                    .unwrap_or((None, None, None));
                out.push(DesktopEntry {
                    id: name.clone(),
                    label: lname.unwrap_or_else(|| String::from(stem)),
                    icon: licon.unwrap_or(Icon::FileText),
                    command: lcmd.unwrap_or_default(),
                    path: Some(full),
                    kind: DesktopItemKind::Link,
                    cell,
                    badge: false,
                });
            } else {
                let lower = name.to_lowercase();
                let is_img = lower.ends_with(".png")
                    || lower.ends_with(".jpg")
                    || lower.ends_with(".jpeg")
                    || lower.ends_with(".bmp")
                    || lower.ends_with(".tga")
                    || lower.ends_with(".ppm")
                    || lower.ends_with(".pgm")
                    || lower.ends_with(".gif");
                let icon = if is_img || lower.ends_with(".webp") {
                    Icon::Image
                } else {
                    Icon::FileText
                };
                let opener = if is_img {
                    maxos_rt::abi::paths::BIN_PRISMA
                } else {
                    maxos_rt::abi::paths::BIN_EDITOR
                };
                out.push(DesktopEntry {
                    id: name.clone(),
                    label: name,
                    icon,
                    command: alloc::format!("{} {}", opener, quote_arg(&full)),
                    path: Some(full),
                    kind: DesktopItemKind::File,
                    cell,
                    badge: false,
                });
            }
        }
    }
    out
}

fn rename_desktop_entry(path: &str, new_name: &str) -> Result<(), &'static str> {
    let dir = desktop_dir();
    let prefix = alloc::format!("{dir}/");
    let new_name = new_name.trim();
    if !path.starts_with(&prefix) || new_name.is_empty() || new_name.contains('/') {
        return Err(tr("Invalid name"));
    }
    if path.ends_with(".link") {
        let txt = maxos_rt::fs::read_to_string(path).map_err(|_| tr("Could not rename item"))?;
        let mut out = String::new();
        let mut replaced = false;
        for line in txt.lines() {
            if line.trim_start().starts_with("name=") {
                if !replaced {
                    out.push_str(&alloc::format!("name={new_name}\n"));
                    replaced = true;
                }
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        if !replaced {
            out.push_str(&alloc::format!("name={new_name}\n"));
        }
        maxos_rt::fs::write(path, out.as_bytes()).map_err(|_| tr("Could not rename item"))?;
        return Ok(());
    }
    let dst = alloc::format!("{dir}/{new_name}");
    if maxos_rt::fs::metadata(&dst).is_ok() {
        return Err(tr("An item with that name already exists"));
    }
    maxos_rt::fs::rename(path, &dst).map_err(|_| tr("Could not rename item"))?;
    if let Some(old_id) = path.strip_prefix(&prefix) {
        let mut pos = load_desktop_positions();
        let mut changed = false;
        for (id, _) in &mut pos {
            if id == old_id {
                *id = String::from(new_name);
                changed = true;
            }
        }
        if changed {
            let flat: Vec<(String, i32, i32)> = pos.into_iter().map(|(id, (c, r))| (id, c, r)).collect();
            let _ = save_desktop_positions(&flat);
        }
    }
    Ok(())
}

fn move_desktop_to_folder(src: &str, dst_dir: &str) -> Result<(), &'static str> {
    let prefix = alloc::format!("{}/", desktop_dir());
    if !src.starts_with(&prefix) || !dst_dir.starts_with(&prefix) || src == dst_dir {
        return Ok(());
    }
    let Some(name) = src.rsplit('/').next() else {
        return Err(tr("Could not move item"));
    };
    let dst = alloc::format!("{dst_dir}/{name}");
    if maxos_rt::fs::metadata(&dst).is_ok() {
        return Err(tr("An item with that name already exists"));
    }
    maxos_rt::fs::rename(src, &dst).map_err(|_| tr("Could not move item"))
}

fn pin_app_to_desktop(name: &str, command: &str, icon: &str) {
    let dir = desktop_dir();
    let _ = maxos_rt::fs::create_dir_all(&dir);
    let mut base = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == ' ' {
            base.push(ch);
        }
    }
    let base = base.trim();
    let base = if base.is_empty() { "app" } else { base };
    let body = alloc::format!("name={name}\ncommand={command}\nicon={icon}\n");
    let first = alloc::format!("{dir}/{base}.link");
    if maxos_rt::fs::metadata(&first).is_err() {
        let _ = maxos_rt::fs::write(&first, body.as_bytes());
        return;
    }
    for n in 2..100 {
        let cand = alloc::format!("{dir}/{base} ({n}).link");
        if maxos_rt::fs::metadata(&cand).is_err() {
            let _ = maxos_rt::fs::write(&cand, body.as_bytes());
            return;
        }
    }
}

fn create_desktop_folder() -> Result<(), &'static str> {
    let dir = desktop_dir();
    maxos_rt::fs::create_dir_all(&dir).map_err(|_| tr("Could not create folder"))?;
    let base = tr("New folder");
    let first = alloc::format!("{dir}/{base}");
    if maxos_rt::fs::metadata(&first).is_err() {
        return maxos_rt::fs::create_dir(&first).map_err(|_| tr("Could not create folder"));
    }
    for n in 2..100 {
        let cand = alloc::format!("{dir}/{base} ({n})");
        if maxos_rt::fs::metadata(&cand).is_err() {
            return maxos_rt::fs::create_dir(&cand).map_err(|_| tr("Could not create folder"));
        }
    }
    Err(tr("Could not create folder"))
}

fn delete_desktop_permanent(path: &str) -> Result<(), &'static str> {
    let prefix = alloc::format!("{}/", desktop_dir());
    if !path.starts_with(&prefix) {
        return Ok(());
    }
    let meta = maxos_rt::fs::metadata(path).map_err(|_| tr("Could not delete item"))?;
    if meta.is_dir() {
        maxos_rt::fs::remove_dir_all(path).map_err(|_| tr("Could not delete item"))
    } else {
        maxos_rt::fs::remove_file(path).map_err(|_| tr("Could not delete item"))
    }
}

fn delete_desktop_entry(path: &str) -> Result<(), &'static str> {
    let prefix = alloc::format!("{}/", desktop_dir());
    if !path.starts_with(&prefix) {
        return Ok(());
    }
    if maxos_app::trash::is_trashable(path) {
        return maxos_app::trash::move_to_trash(path)
            .map(|_| ())
            .map_err(|_| tr("Could not move item to Trash"));
    }
    delete_desktop_permanent(path)
}

fn copy_tree(src: &str, dst: &str) -> Result<(), maxos_rt::Error> {
    let meta = maxos_rt::fs::metadata(src)?;
    if meta.is_dir() {
        maxos_rt::fs::create_dir_all(dst)?;
        for e in maxos_rt::fs::read_dir(src)? {
            let e = e?;
            copy_tree(
                &alloc::format!("{src}/{}", e.name),
                &alloc::format!("{dst}/{}", e.name),
            )?;
        }
        Ok(())
    } else {
        maxos_rt::fs::copy(src, dst)?;
        Ok(())
    }
}

fn unique_desktop_dest(name: &str) -> String {
    let dir = desktop_dir();
    let first = alloc::format!("{dir}/{name}");
    if maxos_rt::fs::metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = if !name.starts_with('.') {
        match name.rfind('.') {
            Some(i) if i > 0 => (&name[..i], &name[i..]),
            _ => (name, ""),
        }
    } else {
        (name, "")
    };
    for n in 2..100 {
        let cand = alloc::format!("{dir}/{stem} ({n}){ext}");
        if maxos_rt::fs::metadata(&cand).is_err() {
            return cand;
        }
    }
    alloc::format!("{dir}/{name}_copy")
}

fn paste_to_desktop(paths: &[String], cut: bool) -> Result<(), &'static str> {
    let dir = desktop_dir();
    maxos_rt::fs::create_dir_all(&dir).map_err(|_| tr("Could not paste items"))?;
    for src in paths {
        let meta = maxos_rt::fs::metadata(src).map_err(|_| tr("Could not paste items"))?;
        let Some(name) = src.rsplit('/').next().filter(|s| !s.is_empty()) else {
            continue;
        };
        let dst = unique_desktop_dest(name);
        if cut && maxos_rt::fs::rename(src, &dst).is_ok() {
            continue;
        }
        // Never remove `src` unless every file/subdirectory copied cleanly.
        copy_tree(src, &dst).map_err(|_| tr("Could not paste items"))?;
        if cut {
            let rm = if meta.is_dir() {
                maxos_rt::fs::remove_dir_all(src)
            } else {
                maxos_rt::fs::remove_file(src)
            };
            if rm.is_err() {
                return Err(tr("Could not remove original after move"));
            }
        }
    }
    Ok(())
}

fn main() -> i32 {
    let start_ns = Instant::now().as_nanos();
    let mut opts = Options::parse(process::args().skip(1));
    let (Some(display), Some(input)) = (Display::take_startup(), InputQueue::take_startup()) else {
        println!("compositor: needs the display and input handles");
        return 1;
    };
    let root = process::take_startup_handle_of_type(obj::RESOURCE);
    // init's service control (`maxos_rt::initctl`), handed on to `services` apps only.
    let services = maxos_rt::initctl::take_startup_for_launcher();
    let info = match display.info() {
        Ok(i) => i,
        Err(e) => {
            println!("compositor: display info: {:?}", e);
            return 1;
        }
    };
    // A plain framebuffer has no hardware cursor (draw it) and may have a fixed mode.
    opts.sw_cursor |= info.flags & maxos_rt::abi::display::FLAG_NO_HW_CURSOR != 0;
    let fixed = info.flags & maxos_rt::abi::display::FLAG_FIXED_MODE != 0;
    let fonts = match (
        load_font(maxos_rt::abi::paths::FONT_UI),
        load_font(maxos_rt::abi::paths::FONT_UI_LIGHT),
        load_font(maxos_rt::abi::paths::FONT_MONO),
    ) {
        (Some(ui), Some(light), Some(mono)) => maxos_ui::Fonts { ui, light, mono },
        _ => {
            println!("compositor: cannot load the fonts in /fonts");
            return 1;
        }
    };
    let t_setup = Instant::now().as_nanos();
    let (apps, grants) = options::load_apps();
    let user_store = maxos_app::users::load_or_init();
    let active_user = user_store
        .users
        .first()
        .cloned()
        .unwrap_or_else(|| maxos_app::users::UserStore::default_admin().users.remove(0));
    let _ = maxos_rt::env::set_var("USER", &active_user.username);
    let _ = maxos_rt::env::set_var("HOME", &active_user.home);
    let _ = maxos_app::users::ensure_home_dirs(&active_user.home);
    let (settings, store) = prefs::load(process::args().skip(1));
    // A persisted (or `res=`) mode other than the boot mode: switch before the first frame.
    let boot = maxos_proto::Resolution::new(info.width as u16, info.height as u16);
    let mut screen = Size::new(info.width as i32, info.height as i32);
    let want = settings.resolution;
    if want.width > 0 && want != boot {
        if fixed {
            println!(
                "compositor: resolution {} not offered (fixed mode), keeping {}",
                want, boot
            );
        } else if maxos_proto::resolution_allowed(want, boot, boot) {
            match display.set_mode(want.width as u32, want.height as u32) {
                Ok(()) => screen = Size::new(want.width as i32, want.height as i32),
                Err(e) => println!(
                    "compositor: cannot switch to {}: {:?}, keeping {}",
                    want, e, boot
                ),
            }
        } else {
            println!(
                "compositor: resolution {} not offered, keeping {}",
                want, boot
            );
        }
    }
    let fb = match display.map_framebuffer() {
        Ok(f) => f,
        Err(e) => {
            println!("compositor: cannot map the framebuffer: {:?}", e);
            return 1;
        }
    };
    let listener = match service::register("compositor") {
        Ok(l) => l,
        Err(e) => {
            println!("compositor: cannot register the service: {:?}", e);
            return 1;
        }
    };
    let Ok(timer) = Timer::create() else {
        println!("compositor: no timer");
        return 1;
    };
    let cfg = Config {
        screen,
        scale: settings.scale,
        boot_screen: Some(Size::new(info.width as i32, info.height as i32)),
        fixed_resolution: fixed,
        dark: settings.dark,
        layout: maxos_wm::Layout::from_code(&settings.layout).unwrap_or_default(),
        reduce_motion: settings.reduce_motion,
        software_cursor: opts.sw_cursor,
        tz_minutes: settings.tz_minutes,
        clock_24h: settings.clock_24h,
        language: maxos_wm::Lang::from_code(&settings.language).unwrap_or_default(),
        wallpaper: settings.wallpaper,
        accent: settings.accent,
        desktop_icon_size: settings.desktop_icon_size,
        panel_compact: settings.panel_compact,
        apps,
        ..Config::default()
    };
    let napps = cfg.apps.len();
    let mut eng = Engine::new(cfg, fonts);
    eng.set_desktop_icons(build_desktop_icons());
    if opts.fake_notify {
        eng.push_notification(Notification::new(Icon::Settings, "MaxOS", "Copia terminada").body("3 archivos copiados a Descargas."));
        eng.push_notification(
            Notification::new(Icon::Battery, "MaxOS", "Batería baja")
                .body("Queda un 15 % de batería. Conecta el cargador.")
                .urgency(Urgency::Critical),
        );
        eng.push_notification(
            Notification::new(Icon::Refresh, "MaxOS", "Actualización disponible").body(
                "Hay una versión nueva del sistema lista para instalar. Reinicia cuando puedas para aplicarla; tus archivos y ajustes se conservan tal como están ahora mismo.",
            ),
        );
    }
    println!("compositor: language {}", eng.language().code());
    let t_engine = Instant::now().as_nanos();
    println!(
        "compositor: {}x{}, {} apps, layout {}, {} theme, tz {:+} min, scale {} %{}{}{} (setup {} us, engine {} us)",
        screen.w,
        screen.h,
        napps,
        eng.layout().short_name(),
        if settings.dark { "dark" } else { "light" },
        settings.tz_minutes,
        eng.scale().percent(),
        if opts.sw_cursor {
            ", software cursor"
        } else {
            ""
        },
        if fixed { ", fixed mode" } else { "" },
        if root.is_some() {
            ""
        } else {
            ", no power control"
        },
        (t_setup - start_ns) / 1000,
        (t_engine - t_setup) / 1000,
    );
    let force_autologin = process::args().any(|a| a == "autologin");
    eng.set_session_users(session_users(&user_store), active_user.id);
    if !force_autologin && user_store.should_show_login() {
        eng.set_session_state(maxos_wm::SessionState::Login);
    }
    let mut c = Compositor {
        opts,
        eng,
        store,
        user_store,
        active_user,
        theme_probe: None,
        display,
        input,
        fb,
        listener,
        timer,
        root,
        services,
        grants,
        clients: Vec::new(),
        decoder: input::Decoder::default(),
        in_flight: None,
        late_ema: 0,
        sampler: Sampler::default(),
        next_status: 0,
        next_clock_sync: 0,
        perf: Perf::default(),
        rects: Vec::with_capacity(32),
        items: Vec::with_capacity(limits::WAIT_MANY_MAX),
        evs: Box::new([InputEvent::default(); 256]),
        msg: Vec::with_capacity(512),
        hs: Vec::with_capacity(4),
        raw: Vec::with_capacity(4),
        enc: Vec::with_capacity(256),
        enc_h: Vec::new(),
        cursor: Box::new([0; 64 * 64]),
        back: Vec::new(),
        first_frame: true,
        start_ns,
        wm_seen: (Vec::new(), false, false),
        desktop_stamp: desktop_stamp(),
        trash_stamp: trash_stamp(),
    };
    c.setup_cursor();
    c.run()
}

impl Compositor {
    fn setup_cursor(&mut self) {
        // Start where the pointer really is (after a restart it is not the screen centre).
        if let Ok(i) = self.display.info()
            && (0..i.width as i32).contains(&i.cursor_x)
            && (0..i.height as i32).contains(&i.cursor_y)
            && (i.cursor_x, i.cursor_y) != (0, 0)
        {
            self.eng.pointer_motion(0, i.cursor_x, i.cursor_y);
        }
        let p = self.eng.pointer();
        let _ = self.display.move_cursor(p.x, p.y);
        if self.opts.sw_cursor {
            let _ = self.display.hide_cursor();
            let _ = self.display.track_cursor(false);
            let _ = self.eng.take_cursor();
        } else {
            let _ = self.display.track_cursor(true);
        }
    }

    fn run(&mut self) -> i32 {
        loop {
            let (now_ns, now) = self.now();
            self.periodic(now);
            self.eng.tick(now);
            self.frame(now);
            self.flush_outputs(now);
            let requested = self.arm_timer(now_ns);
            if let Err(e) = self.wait() {
                println!("compositor: wait failed: {:?}", e);
                return 1;
            }
            if self.items[2].observed & signals::SIGNALED != 0
                && let Some(req) = requested
            {
                let late = Instant::now().as_nanos().saturating_sub(req);
                self.late_ema = ((self.late_ema * 7 + late.min(8_000_000)) / 8).min(8_000_000);
            }
            self.dispatch();
        }
    }

    /// The time in ns, and the engine's time in ms. The latter runs ahead by the measured
    /// host timer lateness: the timer is armed that much early, and a wake-up that early must
    /// count as on time (or the loop would spin until the deadline really passes).
    fn now(&self) -> (u64, u64) {
        let ns = Instant::now().as_nanos();
        (ns, ms(ns + self.late_ema) + 1)
    }

    /// Wall clock re-sync (minute granularity) and status samples.
    fn periodic(&mut self, now: u64) {
        if now >= self.next_clock_sync {
            let local = maxos_rt::time::wall_clock_ns()
                .ok()
                .map(|ns| (ns / 1_000_000) as i64 + self.eng.timezone() as i64 * 60_000);
            self.eng.set_wall_clock(now, local);
            self.next_clock_sync = now + if self.eng.cal_open() { 1_000 } else { 10_000 };
        }
        if now >= self.next_status && self.eng.panel_visible() {
            if let Some(mut s) = self.sampler.sample() {
                if self.opts.perf_panel {
                    self.sampler.flip = !self.sampler.flip;
                    if self.sampler.flip {
                        s.cpu = (s.cpu + 37) % 100;
                    }
                }
                // Battery: the fake override wins; else the kernel's info
                // (absent until the EC driver lands, so no item in QEMU).
                s.battery = match self.opts.fake_battery {
                    Some((percent, charging)) => Some(Battery { percent, charging }),
                    None => sysinfo::battery().ok().and_then(|b| {
                        (b.present != 0).then_some(Battery {
                            percent: b.percent.min(100) as u8,
                            charging: b.charging != 0,
                        })
                    }),
                };
                s.network = sample_network();
                self.eng.set_status(s);
            }
            self.next_status = now + STATUS_PERIOD_MS;
            let st = desktop_stamp();
            let ts = trash_stamp();
            if st != self.desktop_stamp || ts != self.trash_stamp {
                self.refresh_desktop();
            }
        }
        self.store.tick(now);
    }

    /// Renders and presents a frame if one is due and the previous one has completed.
    fn frame(&mut self, now: u64) {
        if self.in_flight.is_some() || !self.eng.frame_due(now) {
            return;
        }
        // Does this frame show a client's answer to the pending key press?
        let key = self
            .perf
            .key_pending
            .is_some_and(|(_, c)| self.eng.stats().commits > c);
        let t0 = Instant::now().as_nanos();
        let (w, h, stride) = (
            self.fb.width() as i32,
            self.fb.height() as i32,
            self.fb.stride(),
        );
        if self.back.len() != stride * h as usize {
            self.back.clear();
            self.back.resize(stride * h as usize, 0);
        }
        let Some(mut canvas) = Canvas::new(&mut self.back, w, h, stride) else {
            return;
        };
        let damage = self.eng.render(now, &mut canvas);
        let t1 = Instant::now().as_nanos();
        for c in &mut self.clients {
            c.commits = 0;
        }
        self.rects.clear();
        for r in damage.iter() {
            let r = r.intersect(&maxos_gfx::Rect::new(0, 0, w, h));
            if !r.is_empty() {
                let fbp = self.fb.pixels();
                for y in r.y..r.y + r.h {
                    let o = y as usize * stride + r.x as usize;
                    let n = r.w as usize;
                    fbp[o..o + n].copy_from_slice(&self.back[o..o + n]);
                }
                self.rects.push(display::Rect::new(
                    r.x as u32, r.y as u32, r.w as u32, r.h as u32,
                ));
            }
        }
        if self.rects.is_empty() {
            return;
        }
        if let Some(p) = &mut self.theme_probe
            && p.waiting.is_empty()
        {
            p.presenting = true;
        }
        match self.display.present(&self.rects) {
            Ok(_) => self.in_flight = Some((t1, key)),
            Err(e) => println!("compositor: present failed: {:?}", e),
        }
        // Only settled states (no animation in progress).
        if self.opts.wmlog && !self.eng.wants_frame() {
            self.log_windows();
        }
        if self.opts.perf {
            let p = &mut self.perf;
            p.frames += 1;
            p.render_ns += t1 - t0;
            p.render_max = p.render_max.max(t1 - t0);
            p.pixels += damage.area();
        }
    }

    /// Arms the timer for the earliest deadline; returns it (ns) if any.
    fn arm_timer(&mut self, now_ns: u64) -> Option<u64> {
        let mut deadline = self
            .eng
            .next_deadline()
            .map(|t| t.saturating_mul(1_000_000));
        if self.eng.panel_visible() {
            let s = self.next_status * 1_000_000;
            deadline = Some(deadline.map_or(s, |d| d.min(s)));
        }
        if let Some(t) = self.store.deadline() {
            let s = t.saturating_mul(1_000_000);
            deadline = Some(deadline.map_or(s, |d| d.min(s)));
        }
        if self.opts.perf && self.perf.frames > 0 {
            let s = self.perf.window_start + 2_000_000_000;
            deadline = Some(deadline.map_or(s, |d| d.min(s)));
        }
        let d = deadline.map(|d| d.saturating_sub(self.late_ema).max(now_ns));
        let _ = self.timer.set(d.map(Instant::from_nanos));
        d
    }

    fn wait(&mut self) -> Result<usize, Error> {
        self.items.clear();
        self.items.push(wait_item(&self.input, signals::READABLE));
        self.items
            .push(wait_item(&self.listener, signals::READABLE));
        self.items.push(wait_item(&self.timer, signals::SIGNALED));
        // PRESENT_DONE is level-triggered (asserted while idle): wait for it only in flight.
        let ds = if self.in_flight.is_some() {
            signals::PRESENT_DONE
        } else {
            0
        };
        self.items.push(wait_item(&self.display, ds));
        for c in &self.clients {
            let mut s = signals::PEER_CLOSED;
            if c.readable() {
                s |= signals::READABLE;
            }
            if !c.outbox.is_empty() {
                s |= signals::WRITABLE;
            }
            self.items.push(wait_item(&c.ch, s));
        }
        wait_many(&mut self.items, None)
    }

    /// Handles everything the wait reported.
    fn dispatch(&mut self) {
        let (_, now) = self.now();
        if self.items[3].observed & signals::PRESENT_DONE != 0
            && let Some((t, key)) = self.in_flight.take()
        {
            let done = Instant::now().as_nanos();
            self.perf.present_ns += done - t;
            if key && let Some((k, _)) = self.perf.key_pending.take() {
                self.perf.key_lat.push(done.saturating_sub(k));
            }
            if let Some(p) = self.theme_probe.take_if(|p| p.presenting) {
                println!(
                    "compositor: perf theme switch: {} clients repainted, on screen in {} us",
                    p.windows,
                    (done - p.t0) / 1000
                );
            }
            if self.first_frame {
                self.first_frame = false;
                println!(
                    "compositor: ready, first frame on screen at {} ms uptime ({} ms after start)",
                    done / 1_000_000,
                    (done - self.start_ns) / 1_000_000
                );
            }
        }
        if self.items[0].observed & signals::READABLE != 0 {
            // Bounded: at most 4 batches per iteration, the rest waits for the next one.
            for _ in 0..4 {
                match self.input.read(&mut self.evs[..]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        self.decoder.feed(&mut self.eng, now, &self.evs[..n]);
                    }
                }
            }
            if self.decoder.debug_chord && self.opts.debug_keys {
                println!("compositor: debug chord, crashing on purpose");
                panic!("debug chord");
            }
            self.decoder.debug_chord = false;
            if self.decoder.last_key_ns != 0 {
                self.perf.key_pending = Some((self.decoder.last_key_ns, self.eng.stats().commits));
                self.decoder.last_key_ns = 0;
            }
        }
        for k in 0..self.clients.len() {
            let obs = self.items.get(FIXED_ITEMS + k).map_or(0, |i| i.observed);
            if obs & signals::WRITABLE != 0 {
                self.clients[k].flush();
            }
            if obs & signals::READABLE != 0 {
                self.read_client(k, now);
            } else if obs & signals::PEER_CLOSED != 0 {
                self.clients[k].dead = true;
            }
        }
        if self.items[1].observed & signals::READABLE != 0 {
            self.accept();
        }
        self.reap(now);
    }

    fn read_client(&mut self, k: usize, now: u64) {
        for _ in 0..clients::READ_BUDGET {
            if !self.clients[k].readable() {
                return;
            }
            match self.clients[k].ch.read(&mut self.msg, &mut self.hs) {
                Ok(()) => {}
                Err(Error::SHOULD_WAIT) => return,
                Err(_) => {
                    // PEER_CLOSED (and drained) or a broken channel.
                    self.clients[k].dead = true;
                    return;
                }
            }
            let id = self.clients[k].id;
            self.raw.clear();
            self.raw.extend(self.hs.iter().map(|h| h.raw()));
            match Request::decode(&self.msg, &self.raw) {
                Ok(Request::AttachBuffer {
                    window,
                    buffer,
                    width,
                    height,
                    stride,
                }) => {
                    let (b, ok) = Buffer::attach(self.hs.remove(0), width, height, stride);
                    self.clients[k].buffers.push(b);
                    // An unusable buffer (not a VMO, smaller than declared) is made invalid so
                    // the engine rejects it (BadValue, then ReleaseBuffer closes our handle).
                    let (width, height, stride) = if ok {
                        (width, height, stride)
                    } else {
                        (0, 0, 0)
                    };
                    let req = Request::AttachBuffer {
                        window,
                        buffer,
                        width,
                        height,
                        stride,
                    };
                    let mem = Memory(&self.clients);
                    self.eng.client_request(now, id, req, &mem);
                }
                Ok(req) => {
                    if matches!(req, Request::Commit { .. }) {
                        self.clients[k].commits += 1;
                        if let Some(p) = &mut self.theme_probe {
                            p.waiting.retain(|c| *c != id);
                        }
                    }
                    if self.opts.perf
                        && let Request::SetSetting {
                            setting: maxos_proto::Setting::Dark(_),
                        } = req
                    {
                        let mut waiting = Vec::new();
                        for w in self.eng.windows() {
                            if !waiting.contains(&w.client) {
                                waiting.push(w.client);
                            }
                        }
                        self.theme_probe = Some(ThemeProbe {
                            t0: Instant::now().as_nanos(),
                            windows: waiting.len(),
                            waiting,
                            presenting: false,
                        });
                    }
                    let mem = Memory(&self.clients);
                    self.eng.client_request(now, id, req, &mem);
                }
                Err(_) => {
                    // Malformed: our handles close here; the engine reports and counts it.
                    self.hs.clear();
                    self.eng
                        .client_message(now, id, &[], &[], &maxos_wm::NoMemory);
                }
            }
            self.hs.clear();
        }
    }

    fn accept(&mut self) {
        for _ in 0..8 {
            let (ch, pid) = match self.listener.try_accept() {
                Ok(x) => x,
                Err(_) => return,
            };
            if self.clients.len() >= MAX_CLIENTS {
                println!("compositor: too many clients, refusing pid {}", pid);
                continue;
            }
            match self.eng.client_connected() {
                Some(id) => self.clients.push(Client::new(id, ch, pid)),
                None => println!("compositor: engine refused pid {}", pid),
            }
        }
    }

    /// Drops dead clients (their windows close with the engine's animation).
    fn reap(&mut self, now: u64) {
        let mut k = 0;
        while k < self.clients.len() {
            if self.clients[k].dead {
                let c = self.clients.remove(k);
                self.eng.client_disconnected(now, c.id);
            } else {
                k += 1;
            }
        }
    }

    fn switch_active_user(&mut self, user: maxos_app::users::UserRecord) {
        self.active_user = user;
        let _ = maxos_rt::env::set_var("USER", &self.active_user.username);
        let _ = maxos_rt::env::set_var("HOME", &self.active_user.home);
        let _ = maxos_app::users::ensure_home_dirs(&self.active_user.home);
        let (settings, store) = prefs::load(process::args().skip(1));
        self.store = store;
        self.eng.set_dark(settings.dark);
        self.eng.set_wallpaper(settings.wallpaper);
        self.eng.set_accent(settings.accent);
        self.eng.set_desktop_icon_size(settings.desktop_icon_size);
        self.eng.set_panel_compact(settings.panel_compact);
        self.eng.set_reduce_motion(settings.reduce_motion);
        self.eng.set_clock_24h(settings.clock_24h);
        if let Some(layout) = maxos_wm::Layout::from_code(&settings.layout) {
            self.eng.set_layout(layout);
        }
        if let Some(scale) = maxos_ui::Scale::new(settings.scale) {
            self.eng.set_scale(scale);
        }
        let lang = if settings.language == "en" {
            maxos_i18n::Lang::En
        } else {
            maxos_i18n::Lang::Es
        };
        self.eng.set_language(lang);
        self.refresh_desktop();
        self.eng.set_session_users(session_users(&self.user_store), self.active_user.id);
    }

    fn refresh_desktop(&mut self) {
        self.desktop_stamp = desktop_stamp();
        self.trash_stamp = trash_stamp();
        self.eng.set_desktop_icons(build_desktop_icons());
    }

    /// Client events, host actions, cursor.
    fn flush_outputs(&mut self, now: u64) {
        while let Some((id, ev)) = self.eng.next_event() {
            if ev.encode(&mut self.enc, &mut self.enc_h).is_err() {
                continue;
            }
            if let Some(c) = self.clients.iter_mut().find(|c| c.id == id) {
                c.send(&self.enc);
            }
        }
        while let Some(a) = self.eng.next_action() {
            match a {
                HostAction::ReleaseBuffer { client, buffer } => {
                    if let Some(c) = self.clients.iter_mut().find(|c| c.id == client) {
                        c.release(buffer);
                    }
                }
                HostAction::Disconnect { client } => {
                    if let Some(c) = self.clients.iter_mut().find(|c| c.id == client) {
                        println!(
                            "compositor: disconnecting misbehaving client {} (pid {})",
                            client.0, c.pid
                        );
                        c.dead = true;
                    }
                }
                HostAction::LoginAttempt { user_id, password } => {
                    self.user_store = maxos_app::users::load_or_init();
                    if let Some(u) = self.user_store.find_by_id(user_id).cloned() {
                        if maxos_app::users::UserStore::verify_password(&u, &password) {
                            if self.eng.session_state() == maxos_wm::SessionState::Locked {
                                self.eng.login_succeeded(user_id);
                            } else {
                                self.switch_active_user(u);
                                self.eng.login_succeeded(user_id);
                            }
                        } else {
                            self.eng.login_failed(tr("Incorrect password"));
                        }
                    } else {
                        self.eng.login_failed(tr("User not found"));
                    }
                }
                HostAction::LockSession => {}
                HostAction::Logout => {
                    self.store.flush_now();
                    for cl in &mut self.clients {
                        cl.dead = true;
                    }
                    self.user_store = maxos_app::users::load_or_init();
                    self.eng.set_session_users(session_users(&self.user_store), self.active_user.id);
                    self.eng.set_session_state(maxos_wm::SessionState::Login);
                }
                HostAction::ElevationResponse { id: _, approved, password } => {
                    if approved {
                        self.user_store = maxos_app::users::load_or_init();
                        let ok = self.user_store.users.iter().any(|u| {
                            u.is_admin() && maxos_app::users::UserStore::verify_password(u, &password)
                        });
                        if ok {
                            self.eng.close_elevation();
                        } else {
                            self.eng.elevation_error(tr("Incorrect Admin password"));
                        }
                    }
                }
                HostAction::Launch { command } => {
                    let hs = self.grant(&command);
                    let caps = self.app_caps(&command);
                    launch(&command, hs, &self.active_user, caps)
                }
                HostAction::WifiConnect { ssid } => {
                    match maxos_rt::net::wifi_connect(&ssid) {
                        Ok(()) => {
                            self.eng.push_notification(Notification::new(
                                Icon::Wifi,
                                tr("Wi-Fi"),
                                &tr_fmt("Connected to {0}.", &[ssid.as_str()]),
                            ));
                        }
                        Err(_) => {
                            self.eng.push_notification(Notification::new(
                                Icon::Warning,
                                tr("Wi-Fi"),
                                &tr_fmt("Could not connect to {0}.", &[ssid.as_str()]),
                            ));
                        }
                    }
                    self.next_status = 0;
                }
                HostAction::DesktopNewFolder => {
                    if let Err(msg) = create_desktop_folder() {
                        self.eng.push_notification(Notification::new(Icon::Warning, tr("Desktop"), msg));
                    }
                    self.refresh_desktop();
                }
                HostAction::DesktopDelete { path } => {
                    if let Err(msg) = delete_desktop_entry(&path) {
                        self.eng.push_notification(Notification::new(Icon::Warning, tr("Desktop"), msg));
                    }
                    self.refresh_desktop();
                }
                HostAction::DesktopDeletePermanent { path } => {
                    if let Err(msg) = delete_desktop_permanent(&path) {
                        self.eng.push_notification(Notification::new(Icon::Warning, tr("Desktop"), msg));
                    }
                    self.refresh_desktop();
                }
                HostAction::DesktopEmptyTrash => {
                    if maxos_app::trash::empty().is_err() {
                        self.eng.push_notification(Notification::new(
                            Icon::Warning,
                            tr("Trash"),
                            tr("Could not empty Trash"),
                        ));
                    }
                    self.refresh_desktop();
                }
                HostAction::DesktopPaste { paths, cut } => {
                    if let Err(msg) = paste_to_desktop(&paths, cut) {
                        self.eng.push_notification(Notification::new(Icon::Warning, tr("Desktop"), msg));
                    }
                    self.refresh_desktop();
                }
                HostAction::DesktopRefresh => {
                    self.refresh_desktop();
                }
                HostAction::DesktopSaveLayout { positions } => {
                    if save_desktop_positions(&positions).is_err() {
                        self.eng.push_notification(Notification::new(
                            Icon::Warning,
                            tr("Desktop"),
                            tr("Could not save desktop layout"),
                        ));
                    }
                }
                HostAction::DesktopRename { path, new_name } => {
                    if let Err(msg) = rename_desktop_entry(&path, &new_name) {
                        self.eng.push_notification(Notification::new(Icon::Warning, tr("Desktop"), msg));
                    }
                    self.refresh_desktop();
                }
                HostAction::DesktopMoveToFolder { src, dst_dir } => {
                    if let Err(msg) = move_desktop_to_folder(&src, &dst_dir) {
                        self.eng.push_notification(Notification::new(Icon::Warning, tr("Desktop"), msg));
                    }
                    self.refresh_desktop();
                }
                HostAction::DesktopPinApp { name, command, icon } => {
                    pin_app_to_desktop(&name, &command, &icon);
                    self.refresh_desktop();
                    let ic = Icon::from_name(&icon).unwrap_or(Icon::Star);
                    self.eng.push_notification(
                        Notification::new(ic, &name, tr("Pin to desktop")),
                    );
                }
                HostAction::SettingChanged { setting } => {
                    if matches!(setting, maxos_proto::Setting::Scale(_)) {
                        self.log_display();
                    }
                    if maxos_wm::prefs::is_user_personalization(&setting) || self.active_user.is_admin() {
                        self.store.changed(&setting, now);
                    }
                }
                HostAction::ProfileQuery { client } => {
                    let u = &self.active_user;
                    self.eng.push_client_event(
                        client,
                        maxos_proto::Event::ProfileInfo {
                            username: u.username.clone(),
                            display_name: u.display_name.clone(),
                            home: u.home.clone(),
                            is_admin: u.is_admin(),
                            has_password: u.has_password(),
                        },
                    );
                }
                HostAction::SetOwnDisplayName { client, display_name } => {
                    self.user_store = maxos_app::users::load_or_init();
                    let id = self.active_user.id;
                    let code = match self.user_store.set_display_name(id, display_name.trim()) {
                        Ok(()) => {
                            if maxos_app::users::save(&self.user_store).is_ok() {
                                if let Some(u) = self.user_store.find_by_id(id).cloned() {
                                    self.active_user = u;
                                }
                                self.eng.set_session_users(session_users(&self.user_store), self.active_user.id);
                                0
                            } else {
                                5
                            }
                        }
                        Err(_) => 4,
                    };
                    self.eng.push_client_event(
                        client,
                        maxos_proto::Event::ProfileResult { ok: code == 0, code },
                    );
                    let u = &self.active_user;
                    self.eng.push_client_event(
                        client,
                        maxos_proto::Event::ProfileInfo {
                            username: u.username.clone(),
                            display_name: u.display_name.clone(),
                            home: u.home.clone(),
                            is_admin: u.is_admin(),
                            has_password: u.has_password(),
                        },
                    );
                }
                HostAction::ChangeOwnPassword {
                    client,
                    current_password,
                    new_password,
                } => {
                    self.user_store = maxos_app::users::load_or_init();
                    let id = self.active_user.id;
                    let verified = self
                        .user_store
                        .find_by_id(id)
                        .is_some_and(|u| maxos_app::users::UserStore::verify_password(u, &current_password));
                    let code = if !verified {
                        1
                    } else {
                        let res = if new_password.is_empty() {
                            self.user_store.clear_password(id)
                        } else {
                            maxos_app::users::set_password(&mut self.user_store, id, &new_password)
                        };
                        match res {
                            Ok(()) => {
                                if maxos_app::users::save(&self.user_store).is_ok() {
                                    if let Some(u) = self.user_store.find_by_id(id).cloned() {
                                        self.active_user = u;
                                    }
                                    self.eng.set_session_users(session_users(&self.user_store), self.active_user.id);
                                    0
                                } else {
                                    5
                                }
                            }
                            Err(maxos_app::users::UserError::InvalidPassword) => 2,
                            Err(maxos_app::users::UserError::NoEntropy) => 3,
                            Err(_) => 5,
                        }
                    };
                    self.eng.push_client_event(
                        client,
                        maxos_proto::Event::ProfileResult { ok: code == 0, code },
                    );
                    let u = &self.active_user;
                    self.eng.push_client_event(
                        client,
                        maxos_proto::Event::ProfileInfo {
                            username: u.username.clone(),
                            display_name: u.display_name.clone(),
                            home: u.home.clone(),
                            is_admin: u.is_admin(),
                            has_password: u.has_password(),
                        },
                    );
                }
                HostAction::SetResolution { width, height } => {
                    self.switch_mode(width, height, now);
                }
                HostAction::PowerOff | HostAction::Reboot => {
                    let reboot = matches!(a, HostAction::Reboot);
                    self.store.flush_now();
                    println!(
                        "compositor: {}",
                        if reboot { "reboot" } else { "power off" }
                    );
                    match &self.root {
                        Some(r) => {
                            let _ = sysinfo::poweroff(r, reboot);
                        }
                        None => println!("compositor: no root resource, cannot power off"),
                    }
                }
            }
        }
        // Clients that died while being written to.
        if self.clients.iter().any(|c| c.dead) {
            self.reap(now);
        }
        if let Some(c) = self.eng.take_cursor() {
            self.upload_cursor(c);
        }
        if self.opts.perf {
            self.perf_log();
        }
    }

    /// Logs the display mode and UI scale (startup line style; tests read it).
    fn log_display(&self) {
        let s = self.eng.screen_size();
        println!(
            "compositor: display {}x{} scale {} %",
            s.w,
            s.h,
            self.eng.scale().percent()
        );
    }

    /// Switches the display to `w × h` (asked for by the user through the settings): waits
    /// for an in-flight present, sets the mode, maps the new framebuffer (dropping the old
    /// mapping) and re-lays out the desktop; the pointer keeps its relative position. If the
    /// switch fails the desktop stays in its mode and clients are told so.
    fn switch_mode(&mut self, w: u32, h: u32, now: u64) {
        let old = self.eng.screen_size();
        if self.in_flight.take().is_some() {
            // The host may still be reading the old framebuffer.
            let _ = self.display.wait_present_done(Some(Instant::after(
                maxos_rt::time::Duration::from_millis(500),
            )));
        }
        let t0 = Instant::now().as_nanos();
        let r = self
            .display
            .set_mode(w, h)
            .and_then(|_| self.display.map_framebuffer());
        match r {
            Ok(fb) => {
                // The old mapping is unmapped here.
                self.fb = fb;
                self.back = Vec::new();
                let size = Size::new(self.fb.width() as i32, self.fb.height() as i32);
                let p = self.eng.pointer();
                self.eng.resolution_changed(size);
                let (x, y) = (
                    (p.x as i64 * size.w as i64 / old.w.max(1) as i64) as i32,
                    (p.y as i64 * size.h as i64 / old.h.max(1) as i64) as i32,
                );
                self.eng.pointer_motion(now, x, y);
                let p = self.eng.pointer();
                let _ = self.display.move_cursor(p.x, p.y);
                println!(
                    "compositor: mode {}x{} in {} us",
                    size.w,
                    size.h,
                    (Instant::now().as_nanos() - t0) / 1000
                );
                self.log_display();
            }
            Err(e) => {
                println!(
                    "compositor: cannot switch to {}x{}: {:?}, staying at {}x{}",
                    w, h, e, old.w, old.h
                );
                if self.fb.mode_serial() != self.display.info().map_or(0, |i| i.mode_serial) {
                    // The mode changed but mapping failed: there is no way back; stay up
                    // with the old mapping (not shown) rather than crash.
                    println!("compositor: framebuffer lost after a mode switch");
                }
                self.eng.resolution_changed(old);
            }
        }
    }

    /// `wmlog`: prints the window list when it changed (after animations settle).
    fn log_windows(&mut self) {
        let (l, s) = (self.eng.launcher_open(), self.eng.switcher_open());
        let wins = self.eng.windows();
        if wins == self.wm_seen.0 && (l, s) == (self.wm_seen.1, self.wm_seen.2) {
            return;
        }
        println!(
            "compositor: windows {} launcher {} switcher {}",
            wins.len(),
            l as u8,
            s as u8
        );
        for w in &wins {
            let (f, c) = (w.frame, w.content);
            println!(
                "compositor: window c{}w{} {:?} frame {},{} {}x{} content {},{} {}x{} {:?}{}{}{}",
                w.client.0,
                w.id,
                w.title,
                f.x,
                f.y,
                f.w,
                f.h,
                c.x,
                c.y,
                c.w,
                c.h,
                w.mode,
                if w.minimized { " minimized" } else { "" },
                if w.focused { " focused" } else { "" },
                if w.mapped { "" } else { " unmapped" },
            );
        }
        self.wm_seen = (wins, l, s);
    }

    fn upload_cursor(&mut self, kind: Option<maxos_wm::CursorKind>) {
        if self.opts.sw_cursor {
            return;
        }
        let Some(kind) = kind else {
            let _ = self.display.hide_cursor();
            return;
        };
        let img = self.eng.cursor_image(kind);
        let n = display::CURSOR_SIZE as usize;
        self.cursor.fill(0);
        let (w, h) = (
            img.width.clamp(0, n as i32) as usize,
            img.height.clamp(0, n as i32) as usize,
        );
        for y in 0..h {
            let src = &img.pixels[y * img.width as usize..][..w];
            self.cursor[y * n..y * n + w].copy_from_slice(src);
        }
        let hx = img.hotspot.x.clamp(0, n as i32 - 1) as u32;
        let hy = img.hotspot.y.clamp(0, n as i32 - 1) as u32;
        if let Err(e) = self.display.set_cursor(&self.cursor[..], hx, hy) {
            println!("compositor: set_cursor: {:?}", e);
        }
    }

    fn perf_log(&mut self) {
        let now = Instant::now().as_nanos();
        let p = &mut self.perf;
        if p.frames == 0 {
            p.window_start = now;
            return;
        }
        let dt = now.saturating_sub(p.window_start);
        if dt < 2_000_000_000 {
            return;
        }
        let f = p.frames as u64;
        let (lat_avg, lat_max) = if p.key_lat.is_empty() {
            (0, 0)
        } else {
            (
                p.key_lat.iter().sum::<u64>() / p.key_lat.len() as u64,
                p.key_lat.iter().copied().max().unwrap_or(0),
            )
        };
        println!(
            "compositor: perf {} frames in {} ms ({} fps), render avg {} us max {} us, present {} us, {} KPix/frame, key-to-photon {} x avg {} us max {} us",
            f,
            dt / 1_000_000,
            f * 1_000_000_000 / dt,
            p.render_ns / f / 1000,
            p.render_max / 1000,
            p.present_ns / f / 1000,
            p.pixels / f / 1000,
            p.key_lat.len(),
            lat_avg / 1000,
            lat_max / 1000
        );
        *p = Perf {
            window_start: now,
            ..Perf::default()
        };
    }
}

// The `process`/`network` grants (BASIC plus these rights) never carry the secret store's.
const _: () = {
    use maxos_rt::abi::rights;
    assert!((rights::BASIC | rights::OPEN_PROCESS | rights::NET_ADMIN) & rights::SECRETS == 0);
};

impl Compositor {
    /// The startup handles `apps.conf` grants `command`: a duplicate of the root resource
    /// reduced to what `process`/`network` need (never power off), for `secrets` a separate
    /// duplicate with exactly `BASIC | SECRETS` (so no other right travels with it into the
    /// terminal and the program it runs), and for `services` a write-only duplicate of
    /// init's service-control channel. None for other commands.
    fn app_caps(&self, command: &str) -> u64 {
        use maxos_rt::abi::caps;
        let bin = split_command_args(command).into_iter().next().unwrap_or_default();
        let mut req = match bin.as_str() {
            "/Apps/calc" | "/Apps/about" | "/Apps/widgets" => 0,
            "/Apps/settings" => {
                caps::FS_HOME | caps::FS_STORAGE | caps::FS_CONFIG | caps::USER_ADMIN | caps::TIME_SET
            }
            "/Apps/files" => caps::FS_HOME | caps::FS_STORAGE | caps::FS_ALL_USERS | caps::DISK_FORMAT,
            "/Apps/profile" => caps::FS_HOME,
            "/Apps/browser" => caps::FS_HOME,
            _ => caps::FS_HOME | caps::FS_STORAGE,
        };
        if let Some(g) = self
            .grants
            .iter()
            .find(|g| g.command == command || bin == g.command)
        {
            if g.caps & options::caps::PROCESS != 0 {
                req |= caps::PROC_ADMIN;
            }
            if g.caps & options::caps::NETWORK != 0 {
                req |= caps::NET_ADMIN;
            }
            if g.caps & options::caps::SERVICES != 0 {
                req |= caps::SERVICE_CTL;
            }
            if g.caps & options::caps::SECRETS != 0 {
                req |= caps::SECRETS;
            }
        }
        req & self.active_user.allowed_caps()
    }

    fn grant(&self, command: &str) -> Vec<Handle> {
        use maxos_rt::abi::rights;
        let mut out = Vec::new();
        let bin = split_command_args(command).into_iter().next();
        let Some(g) = self.grants.iter().find(|g| g.command == command || bin.as_deref() == Some(g.command.as_str())) else {
            return out;
        };
        let mut r = 0;
        let allowed = self.active_user.allowed_caps();
        if g.caps & options::caps::PROCESS != 0 && (allowed & maxos_rt::abi::caps::PROC_ADMIN) != 0 {
            r |= rights::OPEN_PROCESS;
        }
        if g.caps & options::caps::NETWORK != 0 && (allowed & maxos_rt::abi::caps::NET_ADMIN) != 0 {
            r |= rights::NET_ADMIN;
        }
        if r != 0
            && let Some(h) = self
                .root
                .as_ref()
                .and_then(|root| root.duplicate(rights::BASIC | r).ok())
        {
            out.push(h);
        }
        if g.caps & options::caps::SECRETS != 0
            && let Some(h) = self
                .root
                .as_ref()
                .and_then(|root| root.duplicate(maxos_rt::secret::LAUNCH_RIGHTS).ok())
        {
            out.push(h);
        }
        if g.caps & options::caps::SERVICES != 0
            && let Some(h) = self
                .services
                .as_ref()
                .and_then(|s| maxos_rt::initctl::duplicate_for_app(s).ok())
        {
            out.push(h);
        }
        out
    }
}

/// Samples the kernel's network interface state for the panel icon, tooltip and flyout.
fn sample_network() -> maxos_wm::NetworkStatus {
    let mut ns = maxos_wm::NetworkStatus::default();
    let Ok(iface) = maxos_rt::net::interface() else {
        return ns;
    };
    ns.eth_present = iface.present;
    ns.eth_link_up = iface.link_up;
    ns.disabled = iface.disabled;
    ns.dhcp = iface.dhcp.is_some();
    if !iface.disabled && iface.present && iface.link_up {
        ns.kind = maxos_wm::NetworkKind::Ethernet;
    }
    if let Some((ip, prefix)) = iface.addr {
        ns.has_ip = true;
        ns.ipv4 = ip.0;
        ns.prefix = prefix;
    }
    if let Some(gw) = iface.gateway {
        ns.has_gateway = true;
        ns.gateway = gw.0;
    }
    for d in iface.dns.iter().take(2) {
        ns.dns[ns.dns_count as usize] = d.0;
        ns.dns_count += 1;
    }
    if let Ok(wi) = maxos_rt::net::wifi_info() {
        use maxos_rt::abi::wifi;
        ns.wifi_present = wi.flags & wifi::FLAG_PRESENT != 0;
        if wi.flags & wifi::FLAG_CONNECTED != 0 {
            ns.kind = maxos_wm::NetworkKind::Wifi;
            let n = (wi.active_ssid_len as usize).min(32);
            ns.wifi_ssid[..n].copy_from_slice(&wi.active_ssid[..n]);
            ns.wifi_ssid_len = n as u8;
            ns.wifi_signal = wi.active_signal;
        }
        let mut count = 0usize;
        for ap in wi.aps.iter().take((wi.ap_count as usize).min(wifi::MAX_APS)) {
            if count >= ns.wifi_aps.len() {
                break;
            }
            let len = (ap.ssid_len as usize).min(32);
            if len == 0 || core::str::from_utf8(&ap.ssid[..len]).is_err() {
                continue;
            }
            ns.wifi_aps[count].ssid[..len].copy_from_slice(&ap.ssid[..len]);
            ns.wifi_aps[count].ssid_len = len as u8;
            ns.wifi_aps[count].signal = ap.signal;
            ns.wifi_aps[count].secured = ap.security != wifi::SEC_OPEN;
            count += 1;
        }
        ns.wifi_ap_count = count as u8;
    }
    ns
}

/// Starts an app: `command` is a path followed by whitespace-separated arguments; `caps` are
/// passed as startup handles.
fn launch(
    command: &str,
    handles: Vec<Handle>,
    user: &maxos_app::users::UserRecord,
    app_caps: u64,
) {
    let args = split_command_args(command);
    let Some((path, rest)) = args.split_first() else { return };
    let t = Instant::now().as_nanos();
    let mut cmd = Command::new(path).args(rest.iter().map(String::as_str));
    cmd = cmd
        .env("USER", &user.username)
        .env("HOME", &user.home)
        .identity(user.id, &user.username, app_caps);
    for h in handles {
        cmd = cmd.handle(h);
    }
    match cmd.spawn() {
        // The child runs on its own; dropping our handle does not stop it.
        Ok(p) => println!(
            "compositor: launched {} (pid {}) at {} ms",
            command,
            p.pid(),
            t / 1_000_000
        ),
        Err(e) => println!("compositor: cannot launch {}: {:?}", command, e),
    }
}

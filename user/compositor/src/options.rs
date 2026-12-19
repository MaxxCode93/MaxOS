//! Configuration: boot options (forwarded by init from the kernel command line) and the
//! launcher's app list (`/etc/apps.conf`).

use alloc::vec::Vec;

use maxos_rt::println;
use maxos_wm::AppEntry;

/// Where the launcher's app list lives in the system image.
pub const APPS_CONF: &str = maxos_rt::abi::paths::APPS_CONF;

/// Desktop options. Unknown tokens are ignored (init forwards the whole kernel command line).
/// The desktop *settings* tokens (`kbd=`, `theme=`, `tz=`, `hosttz=`, `reducemotion`,
/// `clock=`, `scale=`, `res=`) are read by [`maxos_wm::prefs::Overrides`]: they override the preferences file
/// for this boot (see `prefs.rs`).
///
/// | token | effect |
/// |---|---|
/// | `swcursor` | draw the pointer into the framebuffer (screenshots show it) |
/// | `perf` | log frame / latency statistics every few seconds |
/// | `perfpanel` | (measurement) offset every other CPU sample so each status period repaints the panel's gauges: with `perf`, one panel-tick frame per 2 s window |
/// | `wmlog` | log the window list (geometry, state) whenever it changes (tests) |
/// | `debugkeys` | Ctrl+Alt+Shift+F12 crashes the compositor on purpose (restart tests) |
/// | `fakebattery=NN[+]` | (measurement) show a fake battery at NN % in the panel (`+`: charging), overriding the kernel's battery info |
/// | `fakenotify` | (measurement) show three example notification toasts at startup |
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub sw_cursor: bool,
    pub perf: bool,
    pub perf_panel: bool,
    pub wmlog: bool,
    pub debug_keys: bool,
    /// `fakebattery=NN[+]`: (percent, charging) shown instead of the real battery.
    pub fake_battery: Option<(u8, bool)>,
    /// `fakenotify`: example toasts at startup.
    pub fake_notify: bool,
}

impl Options {
    pub fn parse<'a>(args: impl Iterator<Item = &'a str>) -> Options {
        let mut o = Options::default();
        for a in args {
            match a.split_once('=') {
                Some(("cursor", "sw")) => o.sw_cursor = true,
                Some(("fakebattery", v)) => {
                    let (num, charging) = match v.strip_suffix('+') {
                        Some(n) => (n, true),
                        None => (v, false),
                    };
                    if let Ok(pct) = num.parse::<u8>() {
                        o.fake_battery = Some((pct.min(100), charging));
                    }
                }
                _ => match a {
                    "swcursor" => o.sw_cursor = true,
                    "perf" => o.perf = true,
                    "perfpanel" => o.perf_panel = true,
                    "wmlog" => o.wmlog = true,
                    "debugkeys" => o.debug_keys = true,
                    "fakenotify" => o.fake_notify = true,
                    _ => {}
                },
            }
        }
        o
    }
}

pub use maxos_wm::apps::{Grant, caps};

/// Reads the launcher's app list (empty, with a log line, if the file is missing); problems
/// are logged one line each.
pub fn load_apps() -> (Vec<AppEntry>, Vec<Grant>) {
    match maxos_rt::fs::map_static(APPS_CONF) {
        Ok(b) => {
            let a = maxos_wm::apps::parse(core::str::from_utf8(b).unwrap_or(""));
            for p in &a.problems {
                println!("compositor: {}:{}", APPS_CONF, p);
            }
            (a.entries, a.grants)
        }
        Err(e) => {
            println!("compositor: no {}: {:?}", APPS_CONF, e);
            (Vec::new(), Vec::new())
        }
    }
}

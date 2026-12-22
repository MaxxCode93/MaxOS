//! Desktop preferences glue: loads [`maxos_wm::prefs::PATH`] at startup and writes changed
//! settings back, debounced, from a small writer thread so the frame loop never waits for the
//! disk.
//!
//! * **Load** (before the engine exists, so the first frame already has the right theme): one
//!   `open` + `read` of a file of a few hundred bytes. A missing `/data` or file means
//!   defaults; any problem with the contents is reported as **one** warning line and the
//!   affected settings keep their defaults ([`maxos_wm::prefs`] is total).
//! * **Save**: every [`maxos_wm::HostAction::SettingChanged`] updates the in-memory document
//!   (unknown keys and comments of the file are kept) and (re)arms a [`DEBOUNCE_MS`] deadline;
//!   when it passes, the text is handed to the writer thread, which replaces the file
//!   atomically (`desktop.conf.tmp` + `rename`) and commits the volume (`sync`). Settings given on the kernel command line are never written:
//!   only what the user changes is.
//! * **Power off / reboot**: [`Store::flush_now`] writes any pending change synchronously
//!   (after an in-flight write finished) before the host powers off, which commits the disk.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use maxos_proto::{Setting, Settings};
use maxos_rt::fs;
use maxos_rt::sync::{Condvar, Mutex};
use maxos_rt::time::Instant;
use maxos_rt::{Error, println};
use maxos_wm::prefs::{self, Overrides, Prefs};

/// Quiet time after the last change before the file is written (a slider being dragged
/// writes once, when it stops).
pub const DEBOUNCE_MS: u64 = 400;

/// Startup settings: defaults < `hosttz=` < the file < the command line.
pub fn load<'a>(args: impl Iterator<Item = &'a str>) -> (Settings, Store) {
    let t0 = Instant::now().as_nanos();
    let mut cmd_warnings = Vec::new();
    let o = Overrides::parse(args, &mut cmd_warnings);
    for w in &cmd_warnings {
        println!("compositor: boot option: {}", w);
    }
    let (bytes, note) = match fs::read(prefs::PATH) {
        Ok(b) => (Some(b), None),
        Err(Error::NOT_FOUND) => (None, None),
        Err(e) => (None, Some(e)),
    };
    let user_conf = maxos_rt::env::personalization_conf();
    let (user_bytes, user_note) = match fs::read(&user_conf) {
        Ok(b) => (Some(b), None),
        Err(Error::NOT_FOUND) => (None, None),
        Err(e) => (None, Some(e)),
    };
    let mut machine_warnings = Vec::new();
    let machine_doc = bytes
        .as_deref()
        .map(|b| Prefs::parse(b, &mut machine_warnings))
        .unwrap_or_default();
    let mut s = Settings::default();
    if let Some(m) = o.host_tz_minutes {
        s.tz_minutes = m;
    }
    prefs::apply_machine_file(&machine_doc, &mut s, &mut machine_warnings);

    let mut user_warnings = Vec::new();
    let user_doc = user_bytes
        .as_deref()
        .map(|b| Prefs::parse(b, &mut user_warnings))
        .unwrap_or_default();
    prefs::apply_file(&user_doc, &mut s, &mut user_warnings);

    // Re-apply explicit command-line overrides.
    if let Some(d) = o.dark {
        s.dark = d;
    }
    if let Some(l) = o.layout {
        s.layout = String::from(l.code());
    }
    if let Some(l) = o.language {
        s.language = String::from(l.code());
    }
    if let Some(m) = o.tz_minutes {
        s.tz_minutes = m;
    }
    if let Some(r) = o.reduce_motion {
        s.reduce_motion = r;
    }
    if let Some(c) = o.clock_24h {
        s.clock_24h = c;
    }
    if let Some(k) = o.scale {
        s.scale = k;
    }
    if let Some(r) = o.resolution {
        s.resolution = r;
    }
    let us = (Instant::now().as_nanos() - t0) / 1000;
    if let Some(e) = note {
        println!(
            "compositor: warning: cannot read {}: {:?}, using defaults",
            prefs::PATH,
            e
        );
    } else if !machine_warnings.is_empty() {
        println!(
            "compositor: warning: {}: {} problem(s) ignored, defaults used for them (first: {})",
            prefs::PATH,
            machine_warnings.len(),
            machine_warnings[0]
        );
    }
    if let Some(e) = user_note {
        println!(
            "compositor: warning: cannot read {}: {:?}, using defaults",
            user_conf,
            e
        );
    } else if !user_warnings.is_empty() {
        println!(
            "compositor: warning: {}: {} problem(s) ignored (first: {})",
            user_conf,
            user_warnings.len(),
            user_warnings[0]
        );
    }
    println!(
        "compositor: preferences {} in {} us",
        if bytes.is_some() || user_bytes.is_some() {
            "loaded"
        } else {
            "not found, defaults"
        },
        us
    );
    (
        s,
        Store {
            doc: machine_doc,
            user_doc,
            dirty_machine: false,
            dirty_user: false,
            due: None,
            writer: None,
        },
    )
}

/// The preferences documents (machine + per-user personalization) and their pending writes.
pub struct Store {
    doc: Prefs,
    user_doc: Prefs,
    dirty_machine: bool,
    dirty_user: bool,
    /// When the debounced write is due (engine ms).
    due: Option<u64>,
    writer: Option<Arc<Shared>>,
}

#[derive(Default)]
struct Shared {
    /// Texts waiting for the writer thread: `(machine_text, user_text)`.
    pending: Mutex<Option<(Option<String>, Option<String>)>>,
    wake: Condvar,
    /// Held by whoever is writing the file (the thread, or `flush_now`).
    io: Mutex<Option<Error>>,
}

impl Store {
    /// Records a change made by the user; the file is written [`DEBOUNCE_MS`] after the last
    /// one.
    pub fn changed(&mut self, s: &Setting, now: u64) {
        if prefs::is_user_personalization(s) {
            prefs::store(&mut self.user_doc, s);
            self.dirty_user = true;
        } else {
            prefs::store(&mut self.doc, s);
            self.dirty_machine = true;
        }
        self.due = Some(now + DEBOUNCE_MS);
    }

    /// The debounced write's deadline, if one is pending.
    pub fn deadline(&self) -> Option<u64> {
        self.due
    }

    /// Hands the dirty files to the writer thread if its deadline passed. Never blocks on the disk.
    pub fn tick(&mut self, now: u64) {
        if self.due.is_none_or(|d| now < d) {
            return;
        }
        self.due = None;
        let machine = self.dirty_machine.then(|| self.doc.to_text());
        let user = self.dirty_user.then(|| self.user_doc.to_text());
        self.dirty_machine = false;
        self.dirty_user = false;
        if machine.is_none() && user.is_none() {
            return;
        }
        if self.writer.is_none() {
            let sh = Arc::new(Shared::default());
            let t = sh.clone();
            match maxos_rt::thread::Builder::new()
                .stack_size(64 * 1024)
                .spawn(move || writer(&t))
            {
                Ok(_) => self.writer = Some(sh),
                Err(e) => {
                    println!(
                        "compositor: no settings writer thread ({:?}), writing inline",
                        e
                    );
                    let _ = write_both(machine.as_deref(), user.as_deref(), &mut None);
                    return;
                }
            }
        }
        if let Some(sh) = &self.writer {
            *sh.pending.lock() = Some((machine, user));
            sh.wake.notify_one();
        }
    }

    /// Writes a pending change now (power off / reboot), after any write in flight.
    pub fn flush_now(&mut self) {
        let queued = self.writer.as_ref().and_then(|sh| sh.pending.lock().take());
        let pending_due = self.due.take().is_some();
        if !pending_due && queued.is_none() && !self.dirty_machine && !self.dirty_user {
            // Nothing pending; still wait for a write in flight to finish.
            if let Some(sh) = &self.writer {
                drop(sh.io.lock());
            }
            return;
        }
        let machine = if self.dirty_machine || queued.as_ref().is_some_and(|(m, _)| m.is_some()) {
            self.dirty_machine = false;
            Some(self.doc.to_text())
        } else {
            None
        };
        let user = if self.dirty_user || queued.as_ref().is_some_and(|(_, u)| u.is_some()) {
            self.dirty_user = false;
            Some(self.user_doc.to_text())
        } else {
            None
        };
        match &self.writer {
            Some(sh) => {
                let mut last = sh.io.lock();
                let _ = write_both(machine.as_deref(), user.as_deref(), &mut last);
            }
            None => {
                let _ = write_both(machine.as_deref(), user.as_deref(), &mut None);
            }
        }
    }
}

fn writer(sh: &Shared) {
    loop {
        let (machine, user) = {
            let mut p = sh.pending.lock();
            loop {
                if let Some(t) = p.take() {
                    break t;
                }
                p = sh.wake.wait(p);
            }
        };
        let mut last = sh.io.lock();
        let _ = write_both(machine.as_deref(), user.as_deref(), &mut last);
    }
}

fn write_both(
    machine: Option<&str>,
    user: Option<&str>,
    last: &mut Option<Error>,
) -> Result<(), Error> {
    if let Some(text) = machine {
        write_logged(prefs::PATH, text, last)?;
    }
    if let Some(text) = user {
        let user_home = maxos_rt::env::home();
        let _ = fs::create_dir_all(&user_home);
        let user_conf = maxos_rt::env::personalization_conf();
        write_logged(&user_conf, text, last)?;
    }
    Ok(())
}

/// Replaces the file atomically; logs the outcome (a repeated error only once).
fn write_logged(path: &str, text: &str, last: &mut Option<Error>) -> Result<(), Error> {
    let t0 = Instant::now().as_nanos();
    let r = write_atomic(path, text);
    match r {
        Ok(()) => {
            *last = None;
            println!(
                "compositor: settings saved to {} ({} bytes, {} us)",
                path,
                text.len(),
                (Instant::now().as_nanos() - t0) / 1000
            );
        }
        Err(e) if *last != Some(e) => {
            *last = Some(e);
            let why = match e {
                Error::NOT_FOUND => "no /Data volume",
                Error::READ_ONLY => "/Data is read-only",
                Error::NO_SPACE => "/Data is full",
                _ => "I/O error",
            };
            println!(
                "compositor: settings not saved ({}: {:?}); they apply until reboot",
                why, e
            );
        }
        Err(_) => {}
    }
    r
}

fn write_atomic(path: &str, text: &str) -> Result<(), Error> {
    if !fs::exists(maxos_rt::abi::paths::DATA_DIR) {
        return Err(Error::NOT_FOUND);
    }
    // Durable now rather than at the next background commit: we are off the frame loop, and
    // a setting the user just changed should survive a power cut.
    fs::write_atomic(path, text)
}

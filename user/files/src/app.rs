//! The Files app: state, messages and their handling.

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use files_core::fmt::{self, Clock};
use files_core::history::History;
use files_core::kinds::{self, FOLDER, Opener, Sniffed};
use files_core::listing::{Col, Entry, Listing, Sort};
use files_core::names;
use files_core::path::{file_name, is_within, join, parent, resolve};
use files_core::plan::{self, Choice, Mode, PlanError, Source, Step};
use maxos_app::Context;
use maxos_app::dialogs::{DialogMsg, Dialogs, MessageBox};
use maxos_i18n::{tr, tr_fmt};
use maxos_rt::channel::Channel;
use maxos_rt::error::Error;
use maxos_rt::fs::{self, File};
use maxos_rt::println;
use maxos_rt::process::Command;
use maxos_rt::time::Instant;
use maxos_ui::*;

use crate::archive;
use crate::computer::{Act, FORMAT_ERASE_PROTECTED, Pc};
use crate::tree::{TAct, Tree};
use crate::errors;
use crate::jobs::{self, Job, LoadState, SizeState, Waker};
use crate::ops::{self, OpKind, OpState};
use crate::places::{self, Places, THIS_PC};
use crate::view::{self, SIDEBAR_W, W};

/// The text editor, by convention: `/bin/editor <path>`.
const EDITOR: &str = maxos_rt::abi::paths::BIN_EDITOR;
const PRISMA: &str = maxos_rt::abi::paths::BIN_PRISMA;

/// Commands from menus, toolbar buttons and shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Open,
    OpenText,
    NewFolder,
    NewFile,
    Rename,
    Delete,
    Restore,
    EmptyTrash,
    Copy,
    Cut,
    Paste,
    Duplicate,
    SendToDesktop,
    SelectAll,
    CopyPath,
    QuickLook,
    Properties,
    FolderProperties,
    ToggleHidden,
    ToggleSystem,
}

#[derive(Clone)]
pub enum Msg {
    Back,
    Forward,
    Up,
    Refresh,
    PathSubmit,
    Filter,
    Place(usize),
    Select,
    Activate(usize),
    Context(usize),
    Header(usize),
    Key(Key, Modifiers),
    Focus(bool),
    Resized(Size),
    Wake,
    Cmd(Cmd),
    More,
    DialogEdit,
    DialogOk,
    DialogCancel,
    Conflict(Choice),
    ApplyAll(bool),
    CancelOp,
    ShowOpBar(u32),
    DismissInfo,
    CloseRequested,
    /// Events of the shared dialogs (`maxos_app::dialogs`).
    Dialog(DialogMsg),
    DeleteAnswer(Option<usize>),
    /// Desktop time zone and 12/24-hour clock changed.
    Clock(i32, bool),
    /// Input of the «This PC» canvas (B3/V3b).
    Pc(CanvasEvent),
    PcOpen(usize),
    PcMount(usize),
    PcProps(usize),
    PcEject(usize),
    PcRename(usize),
    PcFormat(usize),
    PcFormatFs(usize),
    PcFormatAnswer(Option<usize>),
    /// The last confirmation before erasing a protected drive.
    PcFormatErase(Option<usize>),
    /// The folder tree of the sidebar (V3d), and a place picked from the context menu.
    Tree(CanvasEvent),
    Crumbs(CanvasEvent),
    GoPath(String),
}

impl From<DialogMsg> for Msg {
    fn from(m: DialogMsg) -> Msg {
        Msg::Dialog(m)
    }
}

/// Builds an in-window dialog card on the toolkit's modal layer (dimmed window, input
/// confined to the card, focus restored when it closes).
fn modal_card(ui: &mut Ui<Msg>, f: impl FnOnce(&mut Builder<'_, Msg>)) {
    ui.open_modal(|b| {
        b.card().width(400).spacing(12).children(f);
    });
}

/// A directory load in progress.
struct Load {
    job: Arc<Job<LoadState>>,
    /// Reloading the folder on screen (swap when complete) rather than opening a new one
    /// (show rows as they come).
    refresh: bool,
    stamp: (u64, u64),
    acc: Vec<Entry>,
    /// Names to select when done (empty: keep the current selection on refresh).
    select: Vec<String>,
    t0: u64,
    first_ms: Option<u64>,
}

struct CachedDir {
    path: String,
    stamp: (u64, u64),
    entries: Vec<(alloc::boxed::Box<str>, u64, u64, u8)>,
}

#[derive(Default)]
struct DirCache(Vec<CachedDir>);

impl DirCache {
    fn get(&mut self, path: &str, stamp: (u64, u64)) -> Option<Vec<Entry>> {
        if stamp == (0, 0) {
            return None;
        }
        let pos = self.0.iter().position(|c| c.path == path && c.stamp == stamp)?;
        let item = self.0.remove(pos);
        let out = item
            .entries
            .iter()
            .map(|(n, sz, mt, ty)| Entry::new(n, *sz, *mt, *ty))
            .collect();
        self.0.push(item);
        Some(out)
    }

    fn put(&mut self, path: String, stamp: (u64, u64), entries: &[Entry]) {
        if stamp == (0, 0) || entries.len() > 5000 {
            return;
        }
        self.0.retain(|c| c.path != path);
        if self.0.len() >= 16 {
            self.0.remove(0);
        }
        let snap = entries
            .iter()
            .map(|e| (e.name.clone(), e.size, e.mtime, e.ty))
            .collect();
        self.0.push(CachedDir {
            path,
            stamp,
            entries: snap,
        });
    }

    fn invalidate(&mut self, path: &str) {
        self.0.retain(|c| c.path != path);
    }
}

/// A file operation in progress.
struct Op {
    job: Arc<Job<OpState>>,
    serial: u32,
    bar: bool,
    /// The clipboard was a cut: empty it when the move succeeded.
    clear_clip: bool,
}

struct Clip {
    mode: Mode,
    items: Vec<Source>,
}

enum NameFor {
    NewFolder,
    NewFile,
    Rename { old: String, is_dir: bool },
}

enum Dialog {
    None,
    Name {
        what: NameFor,
        field: WidgetId,
        error: WidgetId,
        ok: WidgetId,
    },
    Delete {
        items: Vec<(String, bool)>,
    },
    Conflict {
        steps: Vec<Step>,
        mode: Mode,
        clear_clip: bool,
        at: usize,
        all: bool,
    },
    Props {
        size: WidgetId,
        contains: WidgetId,
        job: Option<Arc<Job<SizeState>>>,
    },
    QuickLook,
    RenameDrive {
        dev: String,
        field: WidgetId,
    },
    FormatDrive {
        dev: String,
        name: String,
        fs_idx: usize,
        label: WidgetId,
    },
}

/// What is selected, by value.
struct Sel {
    name: String,
    is_dir: bool,
    size: u64,
    ty: u8,
}

pub struct Files {
    cx: Context<Msg>,
    w: W,
    rx: Channel,
    waker: Waker,
    cwd: String,
    /// The current folder is on a read-only filesystem.
    ro: bool,
    history: History,
    load: Option<Load>,
    load_error: Option<Error>,
    op: Option<Op>,
    op_gen: u32,
    clip: Option<Clip>,
    dialog: Dialog,
    dialogs: Dialogs<Msg>,
    typeahead: String,
    typeahead_at: u64,
    /// (mtime, entry count) of the folder when it was loaded: skip refreshes on focus
    /// when it did not change.
    stamp: (u64, u64),
    sidebar: bool,
    clock: Clock,
    quit_after_op: bool,
    /// When the last load finished (ms): focus changes right after it need no refresh.
    loaded_at: u64,
    /// The «This PC» view (B3/V3b).
    pc: Pc,
    pending_format: Option<(String, u8, String)>,
    dir_cache: DirCache,
    /// The sidebar folder tree (V3d).
    tree: Tree,
    /// Clickable breadcrumb segments for the address bar.
    crumb_items: Vec<(String, String)>,
    crumb_rects: Vec<(Rect, String)>,
    crumb_hover: Option<usize>,
}

fn now_ms() -> u64 {
    Instant::now().as_nanos() / 1_000_000
}

fn quoted(s: &str) -> String {
    format!("\u{201c}{s}\u{201d}")
}

/// The name shown for a folder (title, messages).
const FILES_PREFS_NAME: &str = ".files.conf";

fn load_files_prefs() -> (bool, bool) {
    let path = maxos_rt::env::files_conf();
    let Ok(text) = fs::read_to_string(&path) else {
        return (false, false);
    };
    let mut hidden = false;
    let mut system = false;
    for line in text.lines() {
        if let Some((k, v)) = line.trim().split_once('=') {
            let on = matches!(v.trim(), "1" | "true" | "yes");
            match k.trim() {
                "show_hidden" => hidden = on,
                "show_system" => system = on,
                _ => {}
            }
        }
    }
    (hidden, system)
}

fn save_files_prefs(hidden: bool, system: bool) {
    let home_owned = places::home();
    let home = home_owned.as_str();
    if !fs::metadata(home).is_ok_and(|m| m.is_dir() && !m.read_only()) {
        return;
    }
    let path = format!("{home}/{FILES_PREFS_NAME}");
    let body = format!(
        "show_hidden={}\nshow_system={}\n",
        u8::from(hidden),
        u8::from(system)
    );
    let _ = fs::write_atomic(&path, body);
}

fn display_name(path: &str) -> &str {
    match path {
        "/" => tr("System"),
        p if p == maxos_rt::abi::paths::SYSTEM_DIR => tr("System"),
        p if p == maxos_rt::abi::paths::APPS_DIR => tr("Programs"),
        p if p == maxos_rt::abi::paths::DATA_DIR => tr("Data disk"),
        p if p == places::home() => tr("Home"),
        THIS_PC => tr("This PC"),
        p if p == places::trash_dir() => tr("Trash"),
        p => file_name(p),
    }
}

fn dir_stamp(path: &str) -> (u64, u64) {
    fs::metadata(path).map_or((0, 0), |m| (m.mtime, m.size))
}

/// Local time zone from the kernel command line (`tz=<minutes>`, as the desktop uses).
fn tz_minutes() -> i32 {
    let cmd = maxos_rt::sysinfo::cmdline().unwrap_or_default();
    for a in cmd.split_whitespace() {
        if let Some(v) = a.strip_prefix("tz=")
            && let Ok(m) = v.parse::<i32>()
            && (-24 * 60..=24 * 60).contains(&m)
        {
            return m;
        }
    }
    0
}

impl Files {
    pub fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>, start: Option<String>, home: bool) -> Files {
        let (rx, waker) = jobs::wake_channel().expect("files: wake channel");
        let clock = Clock::new(maxos_rt::time::wall_clock_ns().unwrap_or(0), tz_minutes());
        let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
        let mut w = W::default();
        view::build(
            ui,
            &mut w,
            Places::favourites(home),
            Listing::new(clock),
        );
        let _ = data;
        let (pref_hidden, pref_system) = load_files_prefs();
        let mut pc = Pc::default();
        pc.set_show_hidden(pref_hidden);
        let mut tree = Tree::default();
        tree.set_show_system(pref_system);
        let mut f = Files {
            cx: cx.clone(),
            w,
            rx,
            waker,
            cwd: String::new(),
            ro: false,
            history: History::new(),
            load: None,
            load_error: None,
            op: None,
            op_gen: 0,
            clip: None,
            dialog: Dialog::None,
            dialogs: Dialogs::new(),
            typeahead: String::new(),
            typeahead_at: 0,
            stamp: (0, 0),
            sidebar: true,
            clock,
            quit_after_op: false,
            loaded_at: 0,
            pc,
            pending_format: None,
            dir_cache: DirCache::default(),
            tree,
            crumb_items: Vec::new(),
            crumb_rects: Vec::new(),
            crumb_hover: None,
        };
        f.model_mut(ui).set_show_hidden(pref_hidden);
        if cx
            .watch(&f.rx, maxos_rt::abi::signals::READABLE, |_| Msg::Wake)
            .is_err()
        {
            println!("files: cannot watch the worker channel");
        }
        ui.on_key(|k, m, _| Some(Msg::Key(k, m)));
        cx.watch_settings(|s| Msg::Clock(s.tz_minutes, s.clock_24h));
        ui.on_focus_change(Msg::Focus);
        ui.on_resize(Msg::Resized);
        ui.on_close_requested(Msg::CloseRequested);
        f.rebuild_sidebar(ui, true);
        f.adapt(ui, ui.size());
        let arrow = f.model(ui).sort_arrow();
        ui.set_list_sort(f.w.list, arrow);
        let mut note = None;
        let target = match start {
            Some(p) if p == THIS_PC => String::from(THIS_PC),
            Some(p) if p == places::trash_dir() => {
                let t = places::trash_dir();
                let _ = fs::create_dir_all(&t);
                t
            }
            Some(p) => {
                // A relative path is taken from the working directory, like every
                // command-line program does (`files home` typed in `/data`).
                let p = resolve(&maxos_rt::env::current_dir(), &places::home(), &p);
                match fs::metadata(&p) {
                    Ok(m) if m.is_dir() => p,
                    Ok(_) => {
                        // A file: show it selected in its folder.
                        let dir = String::from(parent(&p).unwrap_or("/"));
                        f.go(ui, dir, false, vec![String::from(file_name(&p))]);
                        ui.focus(f.w.list);
                        return f;
                    }
                    Err(e) => {
                        note = Some(tr_fmt("Can\u{2019}t open {0}: {1}",
                            &[quoted(&p).as_str(), errors::reason(e).as_str()],
                        ));
                        if home {
                            String::from(&places::home())
                        } else {
                            String::from("/")
                        }
                    }
                }
            }
            None => String::from(THIS_PC),
        };
        f.go(ui, target, false, Vec::new());
        if let Some(n) = note {
            f.info(ui, &n, true);
        } else if !data {
            f.info(
                ui,
                tr("No data disk is attached: only the read-only system is available."),
                false,
            );
        }
        ui.focus(f.w.list);
        f
    }

    // ---- model access ------------------------------------------------------------------------

    fn model<'u>(&self, ui: &'u Ui<Msg>) -> &'u Listing {
        ui.list_model::<Listing>(self.w.list)
            .expect("the file list holds a Listing")
    }

    fn model_mut<'u>(&self, ui: &'u mut Ui<Msg>) -> &'u mut Listing {
        ui.list_model_mut::<Listing>(self.w.list)
            .expect("the file list holds a Listing")
    }

    fn selection(&self, ui: &Ui<Msg>) -> Vec<Sel> {
        let m = self.model(ui);
        ui.selection(self.w.list)
            .into_iter()
            .filter_map(|r| m.get(r))
            .map(|e| Sel {
                name: String::from(&*e.name),
                is_dir: e.is_dir(),
                size: e.size,
                ty: e.ty,
            })
            .collect()
    }

    fn selected_names(&self, ui: &Ui<Msg>) -> Vec<String> {
        self.selection(ui).into_iter().map(|s| s.name).collect()
    }

    /// Selects the rows showing `names` (the first one becomes the cursor).
    fn select_names(&self, ui: &mut Ui<Msg>, names: &[String]) {
        let m = self.model(ui);
        let set: BTreeSet<&str> = names.iter().map(String::as_str).collect();
        let first = names.first().and_then(|n| m.row_of(n));
        let mut rows: Vec<usize> = Vec::with_capacity(names.len());
        if let Some(f) = first {
            rows.push(f);
        }
        for r in 0..m.rows() {
            if Some(r) != first && m.get(r).is_some_and(|e| set.contains(&*e.name)) {
                rows.push(r);
            }
        }
        ui.set_selection(self.w.list, &rows);
    }

    // ---- navigation ----------------------------------------------------------------------------

    /// Opens folder `path`; `push` records the current one in the history.
    fn go(&mut self, ui: &mut Ui<Msg>, path: String, push: bool, select: Vec<String>) {
        // A prefix typed in the previous folder must not leak into this one ("Doc", Enter,
        // "notes" typed quickly would otherwise search for "docnotes").
        self.typeahead.clear();
        if push && path != self.cwd && !self.cwd.is_empty() {
            self.history.visit(&self.cwd);
        }
        let same = path == self.cwd;
        self.cwd = path;
        self.hide_info(ui);
        if !same {
            ui.set_text(self.w.search, "");
        }
        let pc = self.cwd == THIS_PC;
        ui.set_visible(self.w.list, !pc);
        if pc {
            if let Some(l) = self.load.take() {
                l.job.cancel();
            }
            self.load_error = None;
            ui.set_visible(self.w.empty, false);
            self.chrome(ui);
            self.show_pc(ui);
            return;
        }
        ui.set_visible(self.w.pc, false);
        self.start_load(ui, same, select);
        self.chrome(ui);
    }

    /// Breadcrumb segments `(label, target_path)` for `cwd`.
    fn breadcrumb_items(&self, cwd: &str) -> Vec<(String, String)> {
        let mut out = vec![(String::from(tr("This PC")), String::from(THIS_PC))];
        if cwd == THIS_PC {
            return out;
        }
        let t = places::trash_dir();
        if cwd == t {
            out.push((String::from(tr("Trash")), t));
            return out;
        }
        let mut best: Option<(&str, &str)> = None;
        for c in &self.pc.cards {
            if !c.path.is_empty()
                && is_within(cwd, &c.path)
                && best.is_none_or(|(p, _)| c.path.len() > p.len())
            {
                best = Some((c.path.as_str(), c.name.as_str()));
            }
        }
        let (base, label) = if let Some((mount, name)) = best {
            (mount, name)
        } else if is_within(cwd, maxos_rt::abi::paths::SYSTEM_DIR) {
            (maxos_rt::abi::paths::SYSTEM_DIR, tr("System"))
        } else if is_within(cwd, maxos_rt::abi::paths::APPS_DIR) {
            (maxos_rt::abi::paths::APPS_DIR, tr("Programs"))
        } else {
            return vec![(String::from(cwd), String::from(cwd))];
        };
        out.push((String::from(label), String::from(base)));
        let rest = cwd[base.len()..].trim_start_matches('/');
        let mut cur = String::from(base);
        for comp in rest.split('/').filter(|s| !s.is_empty()) {
            cur = join(&cur, comp);
            out.push((String::from(comp), cur.clone()));
        }
        out
    }

    fn draw_crumbs(&mut self, ui: &mut Ui<Msg>) {
        let id = self.w.crumbs;
        let items = self.crumb_items.clone();
        let hover = self.crumb_hover;
        let mut rects: Vec<(Rect, String)> = Vec::with_capacity(items.len());
        ui.draw_canvas(id, |d| {
            let t = *d.theme;
            let size = d.size();
            if size.w <= 0 || size.h <= 0 {
                return;
            }
            d.canvas.fill_rounded_rect(
                Rect::new(0, 0, size.w, size.h),
                t.radius,
                t.colors.surface,
            );
            d.canvas.stroke_rounded_rect(
                Rect::new(0, 0, size.w, size.h),
                t.radius,
                t.line() as f32,
                t.colors.border,
            );
            let mut x = t.px(10);
            let y = TextRole::Small.baseline_in(&t, 0, size.h);
            for (i, (label, path)) in items.iter().enumerate() {
                if i > 0 {
                    let sep_w = d.text(TextRole::Small, Point::new(x, y), " \u{203A} ", t.colors.text_dim);
                    x += sep_w as i32;
                }
                let is_last = i + 1 == items.len();
                let color = if hover == Some(i) {
                    t.colors.accent
                } else if is_last {
                    t.colors.text
                } else {
                    t.colors.text_dim
                };
                let w = TextRole::Small.measure(&t, label) as i32;
                let hit_r = Rect::new(x, 0, w.max(1), size.h);
                if hover == Some(i) {
                    let pad_x = t.px(4);
                    let pad_y = t.px(4);
                    let pill = Rect::new(
                        (x - pad_x).max(t.px(2)),
                        pad_y,
                        (w + 2 * pad_x).min((size.w - x + pad_x - t.px(2)).max(1)),
                        (size.h - 2 * pad_y).max(1),
                    );
                    d.canvas.fill_rounded_rect(pill, t.pxf(5.0), t.colors.hover);
                }
                d.text(TextRole::Small, Point::new(x, y), label, color);
                rects.push((hit_r, path.clone()));
                x += w;
            }
        });
        self.crumb_rects = rects;
    }

    fn crumbs_event(&mut self, ui: &mut Ui<Msg>, e: CanvasEvent) {
        match e {
            CanvasEvent::PointerMove { pos, .. } => {
                let h = self.crumb_rects.iter().position(|(r, _)| r.contains(pos));
                if h != self.crumb_hover {
                    self.crumb_hover = h;
                    self.draw_crumbs(ui);
                }
            }
            CanvasEvent::PointerLeave => {
                if self.crumb_hover.take().is_some() {
                    self.draw_crumbs(ui);
                }
            }
            CanvasEvent::PointerDown { pos, button: MouseButton::Left, .. } => {
                if let Some((_, target)) = self.crumb_rects.iter().find(|(r, _)| r.contains(pos)) {
                    let target = target.clone();
                    if target != self.cwd {
                        self.go(ui, target, true, Vec::new());
                    }
                } else {
                    ui.set_visible(self.w.crumbs, false);
                    ui.set_visible(self.w.path, true);
                    ui.focus(self.w.path);
                    let n = ui.text(self.w.path).len();
                    ui.select_text(self.w.path, 0..n);
                }
            }
            CanvasEvent::Resized(_) => self.draw_crumbs(ui),
            _ => {}
        }
    }

    /// Windows-style friendly path for the address bar (`Este equipo › Unidad › carpeta`).
    fn display_path(&self, cwd: &str) -> String {
        if cwd == THIS_PC {
            return String::from(tr("This PC"));
        }
        let mut best: Option<(&str, &str)> = None;
        for c in &self.pc.cards {
            if !c.path.is_empty()
                && is_within(cwd, &c.path)
                && best.is_none_or(|(p, _)| c.path.len() > p.len())
            {
                best = Some((c.path.as_str(), c.name.as_str()));
            }
        }
        if let Some((mount, name)) = best {
            let rest = cwd[mount.len()..].trim_start_matches('/');
            if rest.is_empty() {
                return format!("{} \u{203A} {name}", tr("This PC"));
            }
            let tail = rest.replace('/', " \u{203A} ");
            return format!("{} \u{203A} {name} \u{203A} {tail}", tr("This PC"));
        }
        if is_within(cwd, maxos_rt::abi::paths::SYSTEM_DIR) {
            let rest = cwd[maxos_rt::abi::paths::SYSTEM_DIR.len()..].trim_start_matches('/');
            if rest.is_empty() {
                return format!("{} \u{203A} {}", tr("This PC"), tr("System"));
            }
            return format!(
                "{} \u{203A} {} \u{203A} {}",
                tr("This PC"),
                tr("System"),
                rest.replace('/', " \u{203A} ")
            );
        }
        if is_within(cwd, maxos_rt::abi::paths::APPS_DIR) {
            let rest = cwd[maxos_rt::abi::paths::APPS_DIR.len()..].trim_start_matches('/');
            if rest.is_empty() {
                return format!("{} \u{203A} {}", tr("This PC"), tr("Programs"));
            }
            return format!(
                "{} \u{203A} {} \u{203A} {}",
                tr("This PC"),
                tr("Programs"),
                rest.replace('/', " \u{203A} ")
            );
        }
        String::from(cwd)
    }

    /// Parent folder, or `This PC` when already at the root of a drive/system folder.
    fn parent_or_pc(&self, cwd: &str) -> Option<String> {
        if cwd == THIS_PC {
            return None;
        }
        if cwd == "/"
            || cwd == maxos_rt::abi::paths::DATA_DIR
            || cwd == maxos_rt::abi::paths::SYSTEM_DIR
            || cwd == maxos_rt::abi::paths::APPS_DIR
            || self.pc.cards.iter().any(|c| c.path == cwd)
        {
            return Some(String::from(THIS_PC));
        }
        let storage = maxos_rt::abi::paths::STORAGE_DIR;
        if storage != "/" && is_within(cwd, storage) {
            let rest = cwd[storage.len()..].trim_start_matches('/');
            if !rest.contains('/') {
                return Some(String::from(THIS_PC));
            }
        }
        parent(cwd).map(String::from)
    }

    /// Path field, title, buttons, sidebar highlight, volume info.
    fn chrome(&mut self, ui: &mut Ui<Msg>) {
        let shown = self.display_path(&self.cwd);
        ui.set_text(self.w.path, &shown);
        ui.set_visible(self.w.path, false);
        ui.set_visible(self.w.crumbs, true);
        self.crumb_items = self.breadcrumb_items(&self.cwd);
        self.crumb_hover = None;
        self.draw_crumbs(ui);
        ui.set_title(&tr_fmt("Files \u{2014} {0}", &[display_name(&self.cwd)]));
        ui.set_enabled(self.w.back, self.history.can_back());
        ui.set_enabled(self.w.forward, self.history.can_forward());
        ui.set_enabled(self.w.up, self.cwd != THIS_PC);
        self.sidebar_select(ui);
        self.volume(ui);
    }

    /// Free space, read-only state.
    fn volume(&mut self, ui: &mut Ui<Msg>) {
        if self.cwd == THIS_PC || archive::split(&self.cwd).is_some() {
            self.ro = true;
            ui.set_text(self.w.free, "");
            ui.set_visible(self.w.usage, false);
            ui.set_visible(self.w.lock, archive::split(&self.cwd).is_some());
            ui.set_enabled(self.w.new_folder, false);
            return;
        }
        match fs::statfs(&self.cwd) {
            Ok(s) => {
                self.ro = s.read_only();
                let total = s.total_bytes();
                let text = if self.ro && s.has_errors() {
                    String::from(tr("Read-only (disk error)"))
                } else if self.ro {
                    tr_fmt("Read-only \u{b7} {0}", &[fmt::size(total).as_str()])
                } else {
                    tr_fmt("{0} free of {1}",
                        &[fmt::size(s.avail_bytes()).as_str(), fmt::size(total).as_str()],
                    )
                };
                ui.set_text(self.w.free, &text);
                let used = if total > 0 {
                    1.0 - s.avail_bytes() as f32 / total as f32
                } else {
                    0.0
                };
                ui.set_value(self.w.usage, used);
                ui.set_visible(self.w.usage, !self.ro);
            }
            Err(_) => {
                self.ro = true;
                ui.set_text(self.w.free, "");
                ui.set_visible(self.w.usage, false);
            }
        }
        ui.set_visible(self.w.lock, self.ro);
        ui.set_enabled(self.w.new_folder, !self.ro);
    }

    fn start_load(&mut self, ui: &mut Ui<Msg>, refresh: bool, select: Vec<String>) {
        if self.cwd == THIS_PC {
            return;
        }
        if let Some((arch, inner)) = archive::split(&self.cwd) {
            if let Some(l) = self.load.take() {
                l.job.cancel();
            }
            self.load_error = None;
            match archive::list_dir(arch, inner) {
                Ok(entries) => {
                    self.model_mut(ui).set_entries(entries);
                    if !select.is_empty() {
                        self.select_names(ui, &select);
                    }
                }
                Err(e) => {
                    self.model_mut(ui).set_entries(Vec::new());
                    self.load_error = Some(e);
                }
            }
            self.loaded_at = now_ms();
            self.status(ui);
            return;
        }
        if let Some(l) = self.load.take() {
            l.job.cancel();
        }
        self.load_error = None;
        if !refresh {
            let old = self.model(ui);
            let mut l = Listing::new(self.clock);
            l.cols = old.cols.clone();
            l.sort = old.sort;
            l.show_hidden = old.show_hidden;
            ui.set_list_model(self.w.list, l);
        }
        if self.cwd == places::trash_dir() {
            let _ = fs::create_dir_all(&self.cwd);
        }
        let stamp = dir_stamp(&self.cwd);
        self.stamp = stamp;
        if refresh {
            self.dir_cache.invalidate(&self.cwd);
        } else if let Some(cached) = self.dir_cache.get(&self.cwd, stamp) {
            self.model_mut(ui).set_entries(cached);
            if !select.is_empty() {
                self.select_names(ui, &select);
            }
            self.loaded_at = now_ms();
            self.status(ui);
            return;
        }
        match jobs::load_dir(self.cwd.clone(), &self.waker) {
            Ok(job) => {
                self.load = Some(Load {
                    job,
                    refresh,
                    stamp,
                    acc: Vec::new(),
                    select,
                    t0: now_ms(),
                    first_ms: None,
                })
            }
            Err(e) => self.info(
                ui,
                &tr_fmt("Can\u{2019}t list this folder: {0}", &[errors::reason(e).as_str()]),
                true,
            ),
        }
        self.status(ui);
    }

    fn refresh(&mut self, ui: &mut Ui<Msg>, select: Vec<String>) {
        let cwd = self.cwd.clone();
        self.go(ui, cwd, false, select);
    }

    fn poll_load(&mut self, ui: &mut Ui<Msg>) {
        let Some(l) = &mut self.load else { return };
        let (batch, done, error, count) = {
            let mut st = l.job.state.lock();
            (core::mem::take(&mut st.batch), st.done, st.error, st.count)
        };
        if l.refresh {
            l.acc.extend(batch);
        } else if !batch.is_empty() {
            l.first_ms.get_or_insert(now_ms() - l.t0);
            let keep = if ui.selection(self.w.list).is_empty() {
                Vec::new()
            } else {
                self.selected_names(ui)
            };
            self.model_mut(ui).append(batch);
            if !keep.is_empty() {
                self.select_names(ui, &keep);
            }
        }
        if !done {
            ui.set_text(self.w.status, &tr_fmt("Loading\u{2026} {0} items", &[format!("{count}").as_str()]));
            return;
        }
        let Some(l) = self.load.take() else { return };
        self.loaded_at = now_ms();
        let ms = self.loaded_at - l.t0;
        if let Some(e) = error {
            if l.refresh && e == Error::NOT_FOUND {
                // The folder went away under us: show the nearest one that still exists.
                let mut p = String::from(parent(&self.cwd).unwrap_or("/"));
                while !fs::exists(&p) {
                    p = String::from(parent(&p).unwrap_or("/"));
                }
                let gone = self.cwd.clone();
                self.history.prune(|h| is_within(h, &gone));
                self.go(ui, p, false, Vec::new());
                self.info(
                    ui,
                    &tr_fmt("The folder {0} no longer exists.",
                        &[quoted(display_name(&gone)).as_str()],
                    ),
                    false,
                );
                return;
            }
            self.load_error = Some(e);
        }
        if l.refresh {
            let keep = if l.select.is_empty() {
                self.selected_names(ui)
            } else {
                l.select
            };
            self.model_mut(ui).set_entries(l.acc);
            self.select_names(ui, &keep);
        } else if !l.select.is_empty() {
            self.select_names(ui, &l.select);
        }
        let n = self.model(ui).total();
        if self.load_error.is_none() {
            let cwd = self.cwd.clone();
            let snap: Vec<Entry> = self
                .model(ui)
                .all
                .iter()
                .map(|e| Entry::new(&e.name, e.size, e.mtime, e.ty))
                .collect();
            self.dir_cache.put(cwd, l.stamp, &snap);
        }
        println!(
            "files: listed {} ({} entries): first rows {} ms, complete {} ms{}",
            self.cwd,
            n,
            l.first_ms.unwrap_or(ms),
            ms,
            if l.refresh { " (refresh)" } else { "" }
        );
        self.status(ui);
    }

    /// Re-reads the folder if it may have changed while the window was in the background.
    fn refresh_if_changed(&mut self, ui: &mut Ui<Msg>) {
        if self.load.is_some()
            || !matches!(self.dialog, Dialog::None)
            || self.ro
            || now_ms() < self.loaded_at + 1000
        {
            return;
        }
        // Folder times catch entries added, removed and renamed; small folders are reloaded
        // anyway so that size changes of files written in place show up too.
        if dir_stamp(&self.cwd) != self.stamp || self.model(ui).total() < 2000 {
            let keep = self.selected_names(ui);
            self.start_load(ui, true, keep);
            self.volume(ui);
        }
    }

    // ---- status ------------------------------------------------------------------------------

    fn status(&mut self, ui: &mut Ui<Msg>) {
        let sel = self.selection(ui);
        let m = self.model(ui);
        let (rows, total) = (m.rows(), m.total());
        let filtered = !m.filter().is_empty();
        let hidden = m.hidden_count();
        let mut s = if self.load.is_some() && rows == 0 {
            String::from(tr("Loading\u{2026}"))
        } else if filtered {
            tr_fmt("{0} of {1} match",
                &[
                    format!("{rows}").as_str(),
                    fmt::count(total as u64, tr("item"), tr("items")).as_str(),
                ],
            )
        } else {
            let mut t = fmt::count(rows as u64, tr("item"), tr("items"));
            if hidden > 0 {
                t.push(' ');
                t.push_str(&tr_fmt("({0} hidden)", &[format!("{hidden}").as_str()]));
            }
            t
        };
        match sel.len() {
            0 => {}
            1 => {
                let e = &sel[0];
                let what = if e.is_dir {
                    fmt::items(e.size)
                } else {
                    fmt::size(e.size)
                };
                s.push_str("  \u{b7}  ");
                s.push_str(&tr_fmt("{0} selected ({1})",
                    &[quoted(&e.name).as_str(), what.as_str()],
                ));
            }
            k => {
                let bytes: u64 = sel.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
                let dirs = sel.iter().filter(|e| e.is_dir).count();
                let mut t = String::from("  \u{b7}  ");
                let nk = format!("{k}");
                if dirs == k {
                    t.push_str(&tr_fmt("{0} selected ({1})",
                        &[nk.as_str(), fmt::count(dirs as u64, tr("folder"), tr("folders")).as_str()],
                    ));
                } else if dirs > 0 {
                    t.push_str(&tr_fmt("{0} selected ({1}, {2})",
                        &[
                            nk.as_str(),
                            fmt::count(dirs as u64, tr("folder"), tr("folders")).as_str(),
                            fmt::size(bytes).as_str(),
                        ],
                    ));
                } else {
                    t.push_str(&tr_fmt("{0} selected ({1})", &[nk.as_str(), fmt::size(bytes).as_str()]));
                }
                s.push_str(&t);
            }
        }
        ui.set_text(self.w.status, &s);
        self.placeholder(ui);
    }

    /// The empty / error state over the list.
    fn placeholder(&mut self, ui: &mut Ui<Msg>) {
        let m = self.model(ui);
        let (rows, total, filter) = (m.rows(), m.total(), m.filter().is_empty());
        let show = rows == 0 && (self.load.is_none() || self.load_error.is_some());
        if show {
            let (icon_dim, title, detail) = if let Some(e) = self.load_error {
                (
                    false,
                    String::from(tr("Can\u{2019}t open this folder")),
                    tr_fmt("Because {0}", &[errors::reason(e).as_str()]),
                )
            } else if !filter {
                let f = String::from(ui.text(self.w.search));
                (
                    true,
                    String::from(tr("No matches")),
                    tr_fmt("Nothing in this folder matches {0}.", &[quoted(f.trim()).as_str()]),
                )
            } else if total > 0 {
                (
                    true,
                    String::from(tr("Only hidden items")),
                    String::from(tr("Show them with Ctrl+H.")),
                )
            } else if self.ro {
                (true, String::from(tr("This folder is empty")), String::new())
            } else {
                (
                    true,
                    String::from(tr("This folder is empty")),
                    String::from(tr("Right-click to create a folder or a file.")),
                )
            };
            let _ = icon_dim;
            ui.set_text(self.w.empty_title, &title);
            ui.set_text(self.w.empty_detail, &detail);
        }
        ui.set_visible(self.w.empty, show);
    }

    fn info(&mut self, ui: &mut Ui<Msg>, text: &str, error: bool) {
        println!("files: {} {}", if error { "error:" } else { "note:" }, text);
        ui.set_text(self.w.info_text, text);
        ui.set_visible(self.w.info_error, error);
        ui.set_visible(self.w.info_note, !error);
        ui.set_visible(self.w.info, true);
    }

    fn hide_info(&mut self, ui: &mut Ui<Msg>) {
        ui.set_visible(self.w.info, false);
    }

    // ---- layout ------------------------------------------------------------------------------

    /// Adapts to the window size: the sidebar goes below 640 px, columns drop as the list
    /// narrows, secondary toolbar buttons hide on small windows.
    fn adapt(&mut self, ui: &mut Ui<Msg>, size: Size) {
        // Thresholds and column widths are logical, like every builder size.
        let k = ui.scale();
        let size = Size::new(k.logical(size.w), k.logical(size.h));
        self.sidebar = size.w >= 640;
        ui.set_visible(self.w.sidebar, self.sidebar);
        let small = size.w < 600;
        ui.set_visible(self.w.refresh, !small);
        ui.set_visible(self.w.new_folder, !small);
        let list_w = size.w - if self.sidebar { SIDEBAR_W } else { 0 };
        let cols = Col::for_width(list_w);
        if cols != self.model(ui).cols {
            self.model_mut(ui).cols = cols;
            let (c, arrow) = (self.model(ui).columns(), self.model(ui).sort_arrow());
            ui.set_columns(self.w.list, c);
            ui.set_list_sort(self.w.list, arrow);
        }
    }

    // ---- opening -------------------------------------------------------------------------------

    fn activate(&mut self, ui: &mut Ui<Msg>, row: usize) {
        let Some((name, ty)) = self
            .model(ui)
            .get(row)
            .map(|e| (String::from(&*e.name), e.ty))
        else {
            return;
        };
        self.open(ui, &name, ty, false);
    }

    fn open(&mut self, ui: &mut Ui<Msg>, name: &str, ty: u8, force_text: bool) {
        if let Some((arch, inner)) = archive::split(&self.cwd) {
            if ty == FOLDER {
                self.go(ui, archive::join_inner(arch, inner, name), true, Vec::new());
            }
            return;
        }
        let path = join(&self.cwd, name);
        if ty == FOLDER {
            self.go(ui, path, true, Vec::new());
            return;
        }
        if !force_text && archive::is_archive_name(name) {
            self.go(ui, format!("{path}::"), true, Vec::new());
            return;
        }
        let t = kinds::get(ty);
        let how = if force_text {
            Opener::Text
        } else {
            match t.open {
                Opener::Sniff => match sniff(&path) {
                    Some(Sniffed::Elf) => Opener::Run,
                    Some(Sniffed::Text) => Opener::Text,
                    _ => Opener::Nothing,
                },
                o => o,
            }
        };
        match how {
            Opener::Run => match Command::new(&path).spawn() {
                Ok(p) => println!("files: launched {} (pid {})", path, p.pid()),
                Err(e) => self.info(ui, &errors::failed("open", name, e), true),
            },
            Opener::Text => {
                if !fs::exists(EDITOR) {
                    self.info(
                        ui,
                        &tr_fmt("{0} is a text file, but no text editor is installed ({1}).",
                            &[quoted(name).as_str(), EDITOR],
                        ),
                        true,
                    );
                    return;
                }
                match Command::new(EDITOR).arg(&path).spawn() {
                    Ok(_) => println!("files: opened {} with {}", path, EDITOR),
                    Err(e) => self.info(ui, &errors::failed("open", name, e), true),
                }
            }
            Opener::Image => {
                match Command::new(PRISMA).arg(&path).spawn() {
                    Ok(_) => println!("files: opened {} with {}", path, PRISMA),
                    Err(e) => self.info(ui, &errors::failed("open", name, e), true),
                }
            }
            _ => {
                let kind = if ty == kinds::FILE {
                    tr("this kind of file") } else { kinds::label(ty) };
                self.info(
                    ui,
                    &tr_fmt("MaxOS has no app to open {0} ({1}).", &[quoted(name).as_str(), kind]),
                    false,
                );
            }
        }
    }

    // ---- menus ---------------------------------------------------------------------------------

    fn item_menu(&mut self, ui: &mut Ui<Msg>) {
        let sel = self.selection(ui);
        if sel.is_empty() {
            return;
        }
        let one = sel.len() == 1;
        let dir = one && sel[0].is_dir;
        let rw = !self.ro;
        if maxos_app::trash::is_in_trash(&self.cwd) {
            let items = vec![
                MenuItem::new(tr("Restore"), Msg::Cmd(Cmd::Restore))
                    .icon(Icon::Refresh)
                    .enabled(!sel.is_empty()),
                MenuItem::separator(),
                MenuItem::new(tr("Delete\u{2026}"), Msg::Cmd(Cmd::Delete))
                    .icon(Icon::Trash)
                    .danger()
                    .shortcut("Del")
                    .enabled(rw && !sel.is_empty()),
            ];
            let at = ui.pointer().unwrap_or_default();
            ui.popup_menu(at, items, None);
            return;
        }
        let mut items = vec![
            MenuItem::new(tr("Open"), Msg::Cmd(Cmd::Open))
                .icon(Icon::Folder)
                .shortcut("Enter")
                .enabled(one),
        ];
        if one && !dir {
            items.push(
                MenuItem::new(tr("Open with Text Editor"), Msg::Cmd(Cmd::OpenText))
                    .icon(Icon::FileText),
            );
        }
        items.extend([
            MenuItem::separator(),
            MenuItem::new(tr("Cut"), Msg::Cmd(Cmd::Cut))
                .shortcut("Ctrl+X")
                .enabled(rw),
            MenuItem::new(tr("Copy"), Msg::Cmd(Cmd::Copy))
                .icon(Icon::Copy)
                .shortcut("Ctrl+C"),
            MenuItem::new(tr("Duplicate"), Msg::Cmd(Cmd::Duplicate))
                .shortcut("Ctrl+D")
                .enabled(rw),
            MenuItem::new(tr("Rename\u{2026}"), Msg::Cmd(Cmd::Rename))
                .icon(Icon::Edit)
                .shortcut("F2")
                .enabled(rw && one),
            MenuItem::new(tr("Quick Look"), Msg::Cmd(Cmd::QuickLook))
                .icon(Icon::Info)
                .shortcut("Space")
                .enabled(one),
            MenuItem::separator(),
            MenuItem::new(tr("Copy Path"), Msg::Cmd(Cmd::CopyPath)),
            MenuItem::new(tr("Send to desktop"), Msg::Cmd(Cmd::SendToDesktop))
                .icon(Icon::Computer)
                .enabled(archive::split(&self.cwd).is_none()),
            MenuItem::new(tr("Properties"), Msg::Cmd(Cmd::Properties))
                .icon(Icon::Info)
                .shortcut("Alt+Enter"),
            MenuItem::separator(),
            MenuItem::new(tr("Delete\u{2026}"), Msg::Cmd(Cmd::Delete))
                .icon(Icon::Trash)
                .danger()
                .shortcut("Del")
                .enabled(rw),
        ]);
        let at = ui.pointer().unwrap_or_default();
        ui.popup_menu(at, items, None);
    }

    fn folder_menu(&mut self, ui: &mut Ui<Msg>, at: Point) {
        let rw = !self.ro;
        if self.cwd == places::trash_dir() {
            let items = vec![
                MenuItem::new(tr("Empty trash"), Msg::Cmd(Cmd::EmptyTrash))
                    .icon(Icon::Trash)
                    .danger()
                    .enabled(rw && maxos_app::trash::count() > 0),
                MenuItem::separator(),
                MenuItem::new(tr("Refresh"), Msg::Refresh)
                    .icon(Icon::Refresh)
                    .shortcut("F5"),
            ];
            ui.popup_menu(at, items, None);
            return;
        }
        let hidden = self.model(ui).show_hidden;
        let items = vec![
            MenuItem::new(tr("New Folder\u{2026}"), Msg::Cmd(Cmd::NewFolder))
                .icon(Icon::Folder)
                .shortcut("Ctrl+Shift+N")
                .enabled(rw),
            MenuItem::new(tr("New Empty File\u{2026}"), Msg::Cmd(Cmd::NewFile))
                .icon(Icon::File)
                .enabled(rw),
            MenuItem::separator(),
            MenuItem::new(tr("Paste"), Msg::Cmd(Cmd::Paste))
                .shortcut("Ctrl+V")
                .enabled(rw && self.clip.is_some()),
            MenuItem::new(tr("Select All"), Msg::Cmd(Cmd::SelectAll)).shortcut("Ctrl+A"),
            MenuItem::separator(),
            MenuItem::new(
                if hidden {
                    tr("Hide Hidden Files")
                } else {
                    tr("Show Hidden Files")
                },
                Msg::Cmd(Cmd::ToggleHidden),
            )
            .icon(Icon::Eye)
            .shortcut("Ctrl+H"),
            MenuItem::new(
                if self.tree.show_system() {
                    tr("Hide System Files")
                } else {
                    tr("Show System Files")
                },
                Msg::Cmd(Cmd::ToggleSystem),
            )
            .icon(Icon::Cpu),
            MenuItem::new(tr("Refresh"), Msg::Refresh)
                .icon(Icon::Refresh)
                .shortcut("F5"),
            MenuItem::new(tr("Folder Properties"), Msg::Cmd(Cmd::FolderProperties)).icon(Icon::Info),
        ];
        ui.popup_menu(at, items, None);
    }

    /// The toolbar's "More" menu: the folder menu, plus the places when the sidebar is
    /// hidden (small windows).
    fn more_menu(&mut self, ui: &mut Ui<Msg>) {
        let r = ui.rect(self.w.more);
        let at = Point::new(r.right(), r.bottom());
        if self.sidebar {
            self.folder_menu(ui, at);
            return;
        }
        let rw = !self.ro;
        let mut items = vec![
            MenuItem::new(tr("New Folder\u{2026}"), Msg::Cmd(Cmd::NewFolder))
                .icon(Icon::Folder)
                .enabled(rw),
            MenuItem::new(tr("Paste"), Msg::Cmd(Cmd::Paste)).enabled(rw && self.clip.is_some()),
            MenuItem::new(tr("Refresh"), Msg::Refresh)
                .icon(Icon::Refresh)
                .shortcut("F5"),
            MenuItem::separator(),
        ];
        if let Some(p) = ui
            .list_model::<Places>(self.w.favourites)
            .and_then(|p| p.0.first())
        {
            items.push(
                MenuItem::new(places::label(&p.name), Msg::GoPath(p.path.clone()))
                    .icon(p.icon)
                    .enabled(p.available),
            );
        }
        let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
        for pl in Places::this_pc()
            .0
            .iter()
            .chain(Places::disks(data).0.iter())
            .chain(Places::system().0.iter())
        {
            items.push(
                MenuItem::new(places::label(&pl.name), Msg::GoPath(pl.path.clone()))
                    .icon(pl.icon)
                    .enabled(pl.available),
            );
        }
        ui.popup_menu(at, items, None);
    }

    // ---- commands ------------------------------------------------------------------------------

    fn busy(&mut self, ui: &mut Ui<Msg>) -> bool {
        if self.op.is_some() {
            self.info(
                ui,
                tr("Another operation is still running: wait for it or cancel it."),
                false,
            );
            return true;
        }
        false
    }

    fn read_only(&mut self, ui: &mut Ui<Msg>) -> bool {
        if self.ro {
            let what = if self.cwd == "/" || !is_within(&self.cwd, maxos_rt::abi::paths::DATA_DIR) {
                tr("the read-only system image")
            } else {
                tr("a read-only disk")
            };
            self.info(
                ui,
                &tr_fmt("{0} is on {1}: it can\u{2019}t be changed.",
                    &[quoted(display_name(&self.cwd)).as_str(), what],
                ),
                true,
            );
            return true;
        }
        false
    }

    fn command(&mut self, ui: &mut Ui<Msg>, c: Cmd) {
        match c {
            Cmd::Open => {
                if let Some(r) = ui
                    .selected(self.w.list)
                    .filter(|r| ui.selection(self.w.list).contains(r))
                {
                    self.activate(ui, r);
                }
            }
            Cmd::OpenText => {
                if let [s] = &self.selection(ui)[..] {
                    let (n, ty) = (s.name.clone(), s.ty);
                    self.open(ui, &n, ty, true);
                }
            }
            Cmd::NewFolder | Cmd::NewFile => {
                if self.read_only(ui) {
                    return;
                }
                let dir = c == Cmd::NewFolder;
                let base = if dir { tr("New folder") } else { tr("Untitled.txt") };
                let cwd = self.cwd.clone();
                let name = names::unique_name(base, dir, |n| fs::exists(&join(&cwd, n)));
                let what = if dir {
                    NameFor::NewFolder
                } else {
                    NameFor::NewFile
                };
                self.name_dialog(ui, what, &name, dir);
            }
            Cmd::Rename => {
                if self.read_only(ui) {
                    return;
                }
                if let [s] = &self.selection(ui)[..] {
                    let (n, d) = (s.name.clone(), s.is_dir);
                    self.name_dialog(
                        ui,
                        NameFor::Rename {
                            old: n.clone(),
                            is_dir: d,
                        },
                        &n,
                        d,
                    );
                }
            }
            Cmd::Delete => {
                let sel = self.selection(ui);
                if sel.is_empty() || self.read_only(ui) || self.busy(ui) {
                    return;
                }
                if !maxos_app::trash::is_in_trash(&self.cwd)
                    && sel.iter().all(|s| maxos_app::trash::is_trashable(&join(&self.cwd, &s.name)))
                {
                    for s in &sel {
                        let p = join(&self.cwd, &s.name);
                        if let Err(e) = maxos_app::trash::move_to_trash(&p) {
                            self.info(
                                ui,
                                &tr_fmt("Couldn\u{2019}t start: {0}", &[errors::reason(e).as_str()]),
                                true,
                            );
                            break;
                        }
                    }
                    self.start_load(ui, true, Vec::new());
                    return;
                }
                self.delete_dialog(ui, sel);
            }
            Cmd::Restore => {
                if self.cwd != places::trash_dir() {
                    return;
                }
                let sel = self.selection(ui);
                for s in &sel {
                    if let Err(e) = maxos_app::trash::restore(&s.name) {
                        self.info(
                            ui,
                            &tr_fmt("Couldn\u{2019}t start: {0}", &[errors::reason(e).as_str()]),
                            true,
                        );
                        break;
                    }
                }
                self.start_load(ui, true, Vec::new());
            }
            Cmd::EmptyTrash => {
                if self.cwd != places::trash_dir() || self.read_only(ui) {
                    return;
                }
                if let Err(e) = maxos_app::trash::empty() {
                    self.info(
                        ui,
                        &tr_fmt("Couldn\u{2019}t start: {0}", &[errors::reason(e).as_str()]),
                        true,
                    );
                }
                self.start_load(ui, true, Vec::new());
            }
            Cmd::SendToDesktop => {
                if archive::split(&self.cwd).is_some() || maxos_app::trash::is_in_trash(&self.cwd) {
                    return;
                }
                let sel = self.selection(ui);
                if sel.is_empty() {
                    return;
                }
                let desktop = join(&places::home(), "Desktop");
                if let Err(e) = fs::create_dir_all(&desktop) {
                    self.info(ui, &errors::failed("create", "Desktop", e), true);
                    return;
                }
                let quote = |p: &str| format!("\"{}\"", p.replace('\\', "\\\\").replace('"', "\\\""));
                let mut sent = 0usize;
                for s in &sel {
                    let full = join(&self.cwd, &s.name);
                    let base = s.name.strip_suffix(".link").unwrap_or(&s.name);
                    let mut dst = join(&desktop, &format!("{base}.link"));
                    if fs::metadata(&dst).is_ok() {
                        for n in 2..100 {
                            let cand = join(&desktop, &format!("{base} ({n}).link"));
                            if fs::metadata(&cand).is_err() {
                                dst = cand;
                                break;
                            }
                        }
                    }
                    let body = if !s.is_dir && s.name.ends_with(".link") {
                        fs::read_to_string(&full).unwrap_or_else(|_| {
                            format!(
                                "name={base}\ncommand={} {}\nicon=file-text\n",
                                EDITOR,
                                quote(&full)
                            )
                        })
                    } else {
                        let (icon, cmd) = if s.is_dir {
                            (
                                "folder",
                                format!("{} {}", maxos_rt::abi::paths::BIN_FILES, quote(&full)),
                            )
                        } else if archive::is_archive_name(&s.name) {
                            (
                                "folder",
                                format!(
                                    "{} {}",
                                    maxos_rt::abi::paths::BIN_FILES,
                                    quote(&format!("{full}::"))
                                ),
                            )
                        } else {
                            let ty = kinds::of_file(&s.name, false);
                            let opener = match kinds::get(ty).open {
                                Opener::Sniff => match sniff(&full) {
                                    Some(Sniffed::Elf) => Opener::Run,
                                    _ => Opener::Text,
                                },
                                o => o,
                            };
                            match opener {
                                Opener::Image => ("image", format!("{} {}", PRISMA, quote(&full))),
                                Opener::Run => ("terminal", quote(&full)),
                                _ => ("file-text", format!("{} {}", EDITOR, quote(&full))),
                            }
                        };
                        format!("name={}\ncommand={}\nicon={}\n", s.name, cmd, icon)
                    };
                    match fs::write(&dst, body.as_bytes()) {
                        Ok(()) => sent += 1,
                        Err(e) => {
                            self.info(ui, &errors::failed("create", &dst, e), true);
                            return;
                        }
                    }
                }
                if sent > 0 {
                    ui.set_text(self.w.status, tr("Send to desktop"));
                }
            }
            Cmd::Copy | Cmd::Cut => {
                let sel = self.selection(ui);
                if sel.is_empty() || (c == Cmd::Cut && self.read_only(ui)) {
                    return;
                }
                let items: Vec<Source> = sel
                    .iter()
                    .map(|s| Source {
                        path: join(&self.cwd, &s.name),
                        is_dir: s.is_dir,
                    })
                    .collect();
                let mut text = items
                    .iter()
                    .map(|s| s.path.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                if c == Cmd::Cut {
                    text = format!("\x1ecut\n{text}");
                }
                ui.request(Request::SetClipboard(text));
                let n = items.len();
                let _ = n;
                self.clip = Some(Clip {
                    mode: if c == Cmd::Copy {
                        Mode::Copy
                    } else {
                        Mode::Move
                    },
                    items,
                });
                let verb = errors::verb(if c == Cmd::Copy { "copy" } else { "move" });
                let what = if n == 1 {
                    quoted(&sel[0].name)
                } else {
                    tr_fmt("{0} items", &[format!("{n}").as_str()])
                };
                ui.set_text(
                    self.w.status,
                    &tr_fmt("Ready to {0} {1}: open a folder and paste (Ctrl+V).", &[verb, what.as_str()]),
                );
            }
            Cmd::Paste => self.paste(ui),
            Cmd::Duplicate => {
                let sel = self.selection(ui);
                if sel.is_empty() || self.read_only(ui) || self.busy(ui) {
                    return;
                }
                let items: Vec<Source> = sel
                    .iter()
                    .map(|s| Source {
                        path: join(&self.cwd, &s.name),
                        is_dir: s.is_dir,
                    })
                    .collect();
                self.start_paste(ui, items, Mode::Copy, false);
            }
            Cmd::SelectAll => {
                let n = self.model(ui).rows();
                let all: Vec<usize> = (0..n).collect();
                ui.set_selection(self.w.list, &all);
                ui.focus(self.w.list);
                self.status(ui);
            }
            Cmd::CopyPath => {
                let sel = self.selection(ui);
                let text = if sel.is_empty() {
                    self.cwd.clone()
                } else {
                    sel.iter()
                        .map(|s| join(&self.cwd, &s.name))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                ui.request(Request::SetClipboard(text));
            }
            Cmd::QuickLook => self.quick_look(ui),
            Cmd::Properties => {
                let sel = self.selection(ui);
                if sel.is_empty() {
                    self.props_dialog(ui, Vec::new());
                } else {
                    self.props_dialog(ui, sel);
                }
            }
            Cmd::FolderProperties => self.props_dialog(ui, Vec::new()),
            Cmd::ToggleHidden => {
                let keep = self.selected_names(ui);
                let on = !self.model_mut(ui).show_hidden;
                self.model_mut(ui).set_show_hidden(on);
                self.pc.set_show_hidden(on);
                if self.cwd == THIS_PC {
                    let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR)
                        .is_ok_and(|m| m.is_dir());
                    self.pc.reload(data);
                    self.draw_pc(ui);
                } else {
                    self.select_names(ui, &keep);
                }
                save_files_prefs(on, self.tree.show_system());
                self.status(ui);
            }
            Cmd::ToggleSystem => {
                let on = !self.tree.show_system();
                self.tree.set_show_system(on);
                self.tree.clear_cache();
                self.sidebar_select(ui);
                save_files_prefs(self.model(ui).show_hidden, on);
            }
        }
    }

    // ---- paste and operations ----------------------------------------------------------------

    fn paste(&mut self, ui: &mut Ui<Msg>) {
        let Some(clip) = &self.clip else {
            self.info(ui, tr("Nothing to paste: copy or cut something first."), false);
            return;
        };
        let (items, mode) = (clip.items.clone(), clip.mode);
        if self.read_only(ui) || self.busy(ui) {
            return;
        }
        // Sources may have gone since they were copied.
        let items: Vec<Source> = items.into_iter().filter(|s| fs::exists(&s.path)).collect();
        if items.is_empty() {
            self.clip = None;
            self.info(ui, tr("The copied items no longer exist."), true);
            return;
        }
        self.start_paste(ui, items, mode, mode == Mode::Move);
    }

    fn start_paste(&mut self, ui: &mut Ui<Msg>, items: Vec<Source>, mode: Mode, clear_clip: bool) {
        let steps = match plan::plan(&items, &self.cwd, mode, fs::exists) {
            Ok(s) => s,
            Err(PlanError::IntoItself(n)) => {
                let verb = errors::verb(if mode == Mode::Copy { "copy" } else { "move" });
                self.info(
                    ui,
                    &tr_fmt("Can\u{2019}t {0} the folder {1} into itself.", &[verb, quoted(&n).as_str()]),
                    true,
                );
                return;
            }
        };
        if steps.is_empty() {
            return;
        }
        match steps.iter().position(|s| s.conflict) {
            Some(at) => self.conflict_dialog(ui, steps, mode, clear_clip, at, false),
            None => self.run_paste(ui, steps, mode, clear_clip),
        }
    }

    fn run_paste(&mut self, ui: &mut Ui<Msg>, steps: Vec<Step>, mode: Mode, clear_clip: bool) {
        if steps.is_empty() {
            return;
        }
        match ops::paste(steps, mode, &self.waker) {
            Ok(job) => self.started(ui, job, clear_clip),
            Err(e) => self.info(
                ui,
                &tr_fmt("Couldn\u{2019}t start: {0}", &[errors::reason(e).as_str()]),
                true,
            ),
        }
    }

    fn started(&mut self, ui: &mut Ui<Msg>, job: Arc<Job<OpState>>, clear_clip: bool) {
        self.op_gen += 1;
        self.op = Some(Op {
            job,
            serial: self.op_gen,
            bar: false,
            clear_clip,
        });
        // Quick operations finish before the bar would flash.
        ui.after(300, Msg::ShowOpBar(self.op_gen));
    }

    fn op_text(st: &OpState) -> String {
        let what = if st.top == 1 {
            String::new()
        } else {
            format!(" {}", tr_fmt("{0} items", &[format!("{}", st.top).as_str()]))
        };
        if st.preparing {
            return tr_fmt("Preparing to {0}{1}\u{2026}", &[errors::verb(st.kind.verb()), what.as_str()]);
        }
        let mut t = String::from(st.kind.progressive());
        if !st.current.is_empty() {
            t.push_str(&format!(" {}", quoted(&st.current)));
        }
        let mut parts: Vec<String> = Vec::new();
        if st.items_total > 1 {
            parts.push(tr_fmt("{0} of {1} items",
                &[fmt::grouped(st.items_done).as_str(), fmt::grouped(st.items_total).as_str()],
            ));
        }
        if st.bytes_total > 0 {
            parts.push(tr_fmt("{0} of {1}",
                &[fmt::size(st.bytes_done).as_str(), fmt::size(st.bytes_total).as_str()],
            ));
        }
        if !parts.is_empty() {
            t.push_str(" \u{2014} ");
            t.push_str(&parts.join(", "));
        }
        t
    }

    fn poll_op(&mut self, ui: &mut Ui<Msg>) {
        let Some(op) = &self.op else { return };
        let st = op.job.state.lock();
        if !st.done {
            if op.bar {
                let (t, f) = (Self::op_text(&st), st.fraction());
                drop(st);
                ui.set_text(self.w.op_text, &t);
                ui.set_value(self.w.op_progress, f);
            }
            return;
        }
        let kind = st.kind;
        let error = st.error.clone();
        let canceled = st.canceled;
        let finished = st.finished.clone();
        let (bytes, items_done, top) = (st.bytes_done, st.items_done, st.top);
        let ms = (st.ended_ns - st.started_ns) / 1_000_000;
        drop(st);
        let clear = op.clear_clip;
        self.op = None;
        ui.set_visible(self.w.opbar, false);
        let rate = (bytes * 1000).checked_div(ms).unwrap_or(0);
        println!(
            "files: {} {}: {} items, {} bytes in {} ms ({}/s){}",
            kind.verb(),
            if error.is_some() {
                "failed"
            } else if canceled {
                "canceled"
            } else {
                "done"
            },
            items_done,
            bytes,
            ms,
            fmt::size(rate),
            error
                .as_ref()
                .map(|(e, p)| format!(" at {p}: {e:?}"))
                .unwrap_or_default()
        );
        if let Some((e, p)) = error {
            let mut msg = errors::failed(kind.verb(), file_name(&p), e);
            if top > 1 {
                msg.push(' ');
                msg.push_str(&tr_fmt("({0} of {1} done.)",
                    &[format!("{}", finished.len()).as_str(), format!("{top}").as_str()],
                ));
            }
            self.info(ui, &msg, true);
        } else if canceled {
            self.info(
                ui,
                &tr_fmt("Canceled. {0} of {1} items were done.", &[format!("{}", finished.len()).as_str(), format!("{top}").as_str()]),
                false,
            );
        } else if clear {
            self.clip = None;
        }
        let select: Vec<String> = if kind == OpKind::Delete {
            Vec::new()
        } else {
            finished
                .iter()
                .filter(|d| parent(d) == Some(self.cwd.as_str()))
                .map(|d| String::from(file_name(d)))
                .collect()
        };
        if kind != OpKind::Copy {
            let gone: Vec<String> = finished.clone();
            self.history.prune(|h| gone.iter().any(|g| is_within(h, g)));
        }
        if fs::exists(&self.cwd) {
            let info_shown = ui.is_visible(self.w.info);
            self.start_load(ui, true, select);
            self.volume(ui);
            if !info_shown {
                self.hide_info(ui);
            }
        } else {
            self.refresh(ui, Vec::new());
        }
        if self.quit_after_op {
            self.cx.quit(0);
        }
    }

    // ---- dialogs -------------------------------------------------------------------------------

    /// Records the dialog the modal layer (built just before) shows.
    fn show_dialog(&mut self, _ui: &mut Ui<Msg>, d: Dialog) {
        self.dialog = d;
    }

    fn close_dialog(&mut self, ui: &mut Ui<Msg>) {
        if let Dialog::Props { job: Some(j), .. } = &self.dialog {
            j.cancel();
        }
        self.dialog = Dialog::None;
        ui.close_modal();
        ui.focus(self.w.list);
    }

    fn name_dialog(&mut self, ui: &mut Ui<Msg>, what: NameFor, initial: &str, is_dir: bool) {
        let (title, verb) = match &what {
            NameFor::NewFolder => (String::from(tr("New Folder")), tr("Create")),
            NameFor::NewFile => (String::from(tr("New Empty File")), tr("Create")),
            NameFor::Rename { is_dir: true, .. } => (String::from(tr("Rename Folder")), tr("Rename")),
            NameFor::Rename { .. } => (String::from(tr("Rename File")), tr("Rename")),
        };
        let place = tr_fmt("In {0}", &[quoted(display_name(&self.cwd)).as_str()]);
        let (mut field, mut error, mut ok) = (WidgetId::NONE, WidgetId::NONE, WidgetId::NONE);
        modal_card(ui, |b| {
            b.column().spacing(2).children(|b| {
                b.heading(&title);
                b.caption(&place);
            });
            b.text_field(initial)
                .on_change(Msg::DialogEdit)
                .on_submit(Msg::DialogOk)
                .bind(&mut field);
            b.label("")
                .small()
                .tone(Tone::Danger)
                .max_lines(2)
                .bind(&mut error);
            b.row().spacing(8).children(|b| {
                b.spacer();
                b.button(tr("Cancel"))
                    .cancel_button()
                    .on_click(Msg::DialogCancel);
                b.button(verb)
                    .primary()
                    .default_button()
                    .on_click(Msg::DialogOk)
                    .bind(&mut ok);
            });
        });
        self.show_dialog(
            ui,
            Dialog::Name {
                what,
                field,
                error,
                ok,
            },
        );
        ui.focus(field);
        ui.select_text(field, names::stem_range(initial, is_dir));
        self.check_name(ui);
    }

    /// Validates the name field: `Ok(name)` when the button may be pressed.
    fn check_name(&mut self, ui: &mut Ui<Msg>) -> Option<String> {
        let Dialog::Name {
            what,
            field,
            error,
            ok,
        } = &self.dialog
        else {
            return None;
        };
        let (field, error, ok) = (*field, *error, *ok);
        let name = String::from(ui.text(field));
        let old = match what {
            NameFor::Rename { old, .. } => Some(old.as_str()),
            _ => None,
        };
        let verdict = match names::validate(&name) {
            Err(names::NameError::Empty) => Err(String::new()),
            Err(e) => Err(e.message()),
            Ok(()) if Some(name.as_str()) == old => Ok(name),
            Ok(()) => match fs::metadata(&join(&self.cwd, &name)) {
                Ok(m) => Err(if m.is_dir() {
                    String::from(tr("A folder with this name already exists here."))
                } else {
                    String::from(tr("A file with this name already exists here."))
                }),
                Err(_) => Ok(name),
            },
        };
        let (msg, good) = match &verdict {
            Ok(_) => (String::new(), true),
            Err(m) => (m.clone(), false),
        };
        ui.set_text(error, &msg);
        ui.set_enabled(ok, good);
        verdict.ok()
    }

    fn name_ok(&mut self, ui: &mut Ui<Msg>) {
        let Some(name) = self.check_name(ui) else {
            return;
        };
        let Dialog::Name { what, error, .. } = &self.dialog else {
            return;
        };
        let error = *error;
        let path = join(&self.cwd, &name);
        let (r, verb) = match what {
            NameFor::NewFolder => (fs::create_dir(&path), "create"),
            NameFor::NewFile => (File::create_new(&path).map(drop), "create"),
            NameFor::Rename { old, .. } if *old == name => {
                self.close_dialog(ui);
                return;
            }
            NameFor::Rename { old, .. } => {
                let from = join(&self.cwd, old);
                // `rename` replaces silently: make sure nothing appeared meanwhile.
                let r = if fs::exists(&path) {
                    Err(Error::ALREADY_EXISTS)
                } else {
                    fs::rename(&from, &path)
                };
                if r.is_ok() {
                    self.history.prune(|h| is_within(h, &from));
                    if let Some(c) = &mut self.clip {
                        c.items.retain(|s| !is_within(&s.path, &from));
                    }
                    println!("files: renamed {} -> {}", from, path);
                }
                (r, "rename")
            }
        };
        match r {
            Ok(()) => {
                if verb == "create" {
                    println!("files: created {}", path);
                }
                self.close_dialog(ui);
                self.start_load(ui, true, vec![name]);
                self.volume(ui);
            }
            Err(e) => {
                let shown = name.as_str();
                ui.set_text(error, &errors::failed(verb, shown, e));
                println!("files: error: {} {}: {:?}", verb, path, e);
            }
        }
    }

    fn delete_dialog(&mut self, ui: &mut Ui<Msg>, sel: Vec<Sel>) {
        let n = sel.len();
        let dirs = sel.iter().filter(|s| s.is_dir).count();
        let title = if n == 1 {
            tr_fmt("Delete {0}?", &[quoted(&sel[0].name).as_str()])
        } else {
            tr_fmt("Delete {0} items?", &[format!("{n}").as_str()])
        };
        let body = match (n, dirs) {
            (1, 1) if sel[0].size > 0 => tr_fmt("The folder and everything in it ({0}) will be permanently deleted. This can\u{2019}t be undone.",
                &[fmt::items(sel[0].size).to_lowercase().as_str()],
            ),
            (1, 1) => String::from(tr("The empty folder will be permanently deleted.")),
            (1, _) => {
                String::from(tr("The file will be permanently deleted. This can\u{2019}t be undone."))
            }
            (_, 0) => String::from(tr("These files will be permanently deleted. This can\u{2019}t be undone.",
            )),
            _ => String::from(tr("These items, and everything in the selected folders, will be permanently deleted. This can\u{2019}t be undone.",
            )),
        };
        // The desktop's standard confirmation (Delete is the default: Enter confirms).
        self.dialogs.message(
            ui,
            MessageBox::new(&title, &body)
                .icon(Icon::Trash)
                .destructive(tr("Delete"))
                .cancel(tr("Cancel")),
            Msg::DeleteAnswer,
        );
        let items = sel
            .into_iter()
            .map(|s| (join(&self.cwd, &s.name), s.is_dir))
            .collect();
        self.show_dialog(ui, Dialog::Delete { items });
    }

    /// The delete confirmation was answered (`Some(0)`: Delete).
    fn delete_answer(&mut self, ui: &mut Ui<Msg>, k: Option<usize>) {
        let Dialog::Delete { items } = core::mem::replace(&mut self.dialog, Dialog::None) else {
            return;
        };
        ui.focus(self.w.list);
        if k != Some(0) {
            return;
        }
        if self.cwd == places::trash_dir() {
            for (path, _) in &items {
                if let Some(id) = path.rsplit('/').next() {
                    let _ = maxos_app::trash::delete_permanently(id);
                }
            }
            self.start_load(ui, true, Vec::new());
            return;
        }
        let n = items.len();
        match ops::delete(items, &self.waker) {
            Ok(job) => {
                println!("files: deleting {n} items");
                self.started(ui, job, false);
            }
            Err(e) => self.info(
                ui,
                &tr_fmt("Couldn\u{2019}t start: {0}", &[errors::reason(e).as_str()]),
                true,
            ),
        }
    }

    /// The desktop time zone or clock style changed: dates are re-made by a reload.
    fn set_clock(&mut self, ui: &mut Ui<Msg>, tz: i32, h24: bool) {
        let clock = Clock::new(maxos_rt::time::wall_clock_ns().unwrap_or(0), tz).with_24h(h24);
        self.dialogs.set_clock(tz, h24);
        if clock == self.clock {
            return;
        }
        self.clock = clock;
        if !self.cwd.is_empty() && self.load.is_none() {
            self.start_load(ui, true, Vec::new());
        }
    }

    fn conflict_dialog(
        &mut self,
        ui: &mut Ui<Msg>,
        steps: Vec<Step>,
        mode: Mode,
        clear_clip: bool,
        at: usize,
        all: bool,
    ) {
        let s = &steps[at];
        let name = String::from(file_name(&s.dst));
        let existing_dir = fs::metadata(&s.dst).is_ok_and(|m| m.is_dir());
        let others = steps[at + 1..].iter().filter(|s| s.conflict).count();
        let taken = |p: &str| fs::exists(p) || steps.iter().any(|o| o.dst == p);
        let mut probe = s.clone();
        plan::resolve(&mut probe, Choice::KeepBoth, taken);
        let both = String::from(file_name(&probe.dst));
        let (q_name, q_dir) = (quoted(&name), quoted(display_name(&self.cwd)));
        let body = if existing_dir {
            tr_fmt("A folder named {0} already exists in {1}.", &[q_name.as_str(), q_dir.as_str()])
        } else {
            tr_fmt("A file named {0} already exists in {1}.", &[q_name.as_str(), q_dir.as_str()])
        };
        let hint = tr_fmt("Keep Both saves the new one as {0}.", &[quoted(&both).as_str()]);
        let replace_note =
            existing_dir.then_some(tr("Replacing a folder deletes everything in it first."));
        modal_card(ui, |b| {
            b.row().spacing(14).align_items(Align::Start).children(|b| {
                b.icon(Icon::Copy, 28).tone(Tone::Accent);
                b.column().spacing(6).fill().children(|b| {
                    b.heading(&tr_fmt("{0} already exists", &[quoted(&name).as_str()]));
                    b.label(&body).wrap();
                    b.label(&hint).small().dim().wrap();
                    if let Some(n) = replace_note {
                        b.label(n).small().dim().wrap();
                    }
                });
            });
            if others > 0 {
                b.checkbox(
                    &if others == 1 {
                        tr_fmt("Do the same for the {0} other conflict", &[format!("{others}").as_str()])
                    } else {
                        tr_fmt("Do the same for the {0} other conflicts", &[format!("{others}").as_str()])
                    },
                    all,
                )
                .on_toggle(Msg::ApplyAll);
            }
            b.row().spacing(8).children(|b| {
                b.button(tr("Cancel"))
                    .flat()
                    .cancel_button()
                    .on_click(Msg::DialogCancel);
                b.spacer();
                b.button(tr("Skip")).on_click(Msg::Conflict(Choice::Skip));
                b.button(tr("Replace"))
                    .destructive()
                    .on_click(Msg::Conflict(Choice::Replace));
                b.button(tr("Keep Both"))
                    .primary()
                    .default_button()
                    .on_click(Msg::Conflict(Choice::KeepBoth));
            });
        });
        self.show_dialog(
            ui,
            Dialog::Conflict {
                steps,
                mode,
                clear_clip,
                at,
                all,
            },
        );
        ui.focus(WidgetId::NONE);
    }

    fn conflict_choice(&mut self, ui: &mut Ui<Msg>, choice: Choice) {
        let Dialog::Conflict {
            steps,
            mode,
            clear_clip,
            at,
            all,
        } = core::mem::replace(&mut self.dialog, Dialog::None)
        else {
            return;
        };
        let mut steps = steps;
        let mut drop_idx: Vec<usize> = Vec::new();
        let last = if all { steps.len() } else { at + 1 };
        for k in at..last {
            if !steps[k].conflict {
                continue;
            }
            let others: Vec<String> = steps
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != k)
                .map(|(_, s)| s.dst.clone())
                .collect();
            let taken = |p: &str| fs::exists(p) || others.iter().any(|o| o == p);
            let mut s = steps[k].clone();
            if plan::resolve(&mut s, choice, taken) {
                steps[k] = s;
            } else {
                steps[k].conflict = false;
                drop_idx.push(k);
            }
        }
        let next = steps.iter().position(|s| s.conflict);
        // Drop skipped steps (indices shift: rebuild the vector).
        let kept: Vec<Step> = steps
            .into_iter()
            .enumerate()
            .filter(|(k, _)| !drop_idx.contains(k))
            .map(|(_, s)| s)
            .collect();
        match next {
            Some(_) => {
                let at = kept.iter().position(|s| s.conflict).unwrap_or(0);
                self.conflict_dialog(ui, kept, mode, clear_clip, at, false);
            }
            None => {
                self.close_dialog(ui);
                self.run_paste(ui, kept, mode, clear_clip);
            }
        }
    }

    fn quick_look(&mut self, ui: &mut Ui<Msg>) {
        let sel = self.selection(ui);
        let Some(s) = sel.first() else {
            return;
        };
        let path = join(&self.cwd, &s.name);
        let t = kinds::get(s.ty);
        let meta = fs::metadata(&path);
        let size_text = meta.as_ref().map_or_else(
            |_| String::new(),
            |m| if s.is_dir { fmt::items(m.size) } else { fmt::size(m.size) },
        );
        let mtime_text = meta
            .as_ref()
            .map_or_else(|_| String::new(), |m| self.clock.long(m.mtime));
        let subtitle = if mtime_text.is_empty() {
            format!("{} \u{b7} {}", kinds::label(s.ty), size_text)
        } else {
            format!("{} \u{b7} {} \u{b7} {}", kinds::label(s.ty), size_text, mtime_text)
        };

        let mut preview = String::new();
        let mut is_text = false;
        if !s.is_dir {
            let bytes = if let Some((arch, inner)) = archive::split(&self.cwd) {
                let base = inner.trim_matches('/');
                let member = if base.is_empty() {
                    s.name.clone()
                } else {
                    format!("{base}/{}", s.name)
                };
                archive::read_member_preview(arch, &member, 4096)
            } else if let Ok(f) = File::open(&path) {
                let mut buf = [0u8; 4096];
                f.read(&mut buf).ok().map(|n| buf[..n].to_vec())
            } else {
                None
            };
            if let Some(buf) = bytes {
                let n = buf.len();
                let slice = &buf[..n];
                let valid_len = match core::str::from_utf8(slice) {
                    Ok(txt) => txt.len(),
                    Err(e) => e.valid_up_to(),
                };
                let txt = core::str::from_utf8(&slice[..valid_len]).unwrap_or("");
                if !txt.is_empty() && !txt.bytes().any(|b| b < 0x09 || (b > 0x0d && b < 0x20)) {
                    is_text = true;
                    let mut lines = 0usize;
                    for line in txt.lines() {
                        if lines >= 60 {
                            preview.push_str("\n\u{2026}");
                            break;
                        }
                        if lines > 0 {
                            preview.push('\n');
                        }
                        preview.push_str(line);
                        lines += 1;
                    }
                    if n == 4096 && lines < 60 {
                        preview.push_str("\n\u{2026}");
                    }
                } else if n > 0 {
                    use core::fmt::Write;
                    let _ = write!(preview, "{}: ", tr("Header"));
                    for (i, b) in slice.iter().take(16).enumerate() {
                        if i > 0 {
                            preview.push(' ');
                        }
                        let _ = write!(preview, "{:02x}", b);
                    }
                }
            }
        }

        let name = s.name.clone();
        ui.open_modal(|b| {
            b.card().width(560).spacing(12).children(|b| {
                b.row().spacing(12).align_items(Align::Center).children(|b| {
                    b.icon(t.icon, 28);
                    b.column().spacing(2).fill().children(|b| {
                        b.label(&name).role(TextRole::Title).max_lines(2);
                        b.label(&subtitle).role(TextRole::Small).dim().max_lines(2);
                    });
                });
                b.separator();
                if !preview.is_empty() {
                    b.scroll().height(280).children(|b| {
                        let lbl = b.label(&preview).fill().max_lines(80);
                        if is_text {
                            let _ = lbl.role(TextRole::Mono);
                        } else {
                            let _ = lbl.dim().role(TextRole::Mono);
                        }
                    });
                } else if s.is_dir {
                    b.label(tr("Folder")).dim();
                } else {
                    b.label(tr("Empty file")).dim();
                }
                b.row().spacing(8).children(|b| {
                    b.spacer();
                    b.button(tr("Close"))
                        .primary()
                        .default_button()
                        .cancel_button()
                        .on_click(Msg::DialogCancel);
                });
            });
        });
        self.show_dialog(ui, Dialog::QuickLook);
        ui.focus(WidgetId::NONE);
    }

    fn props_dialog(&mut self, ui: &mut Ui<Msg>, sel: Vec<Sel>) {
        // Rows: (label, value); the size and contents values of folders fill in later.
        let mut rows: Vec<(&str, String)> = Vec::new();
        let (title, icon, kind);
        let mut roots: Vec<(String, bool)> = Vec::new();
        let mut size_text = String::new();
        let mut contains_text: Option<String> = None;
        match &sel[..] {
            [] | [_] => {
                let (path, is_dir, ty) = match &sel[..] {
                    [s] => (join(&self.cwd, &s.name), s.is_dir, s.ty),
                    _ => (self.cwd.clone(), true, FOLDER),
                };
                let m = fs::metadata(&path);
                let t = kinds::get(ty);
                title = String::from(if path == "/" { tr("System") } else { file_name(&path) });
                icon = t.icon;
                kind = String::from(kinds::label(ty));
                rows.push((tr("Location"), String::from(parent(&path).unwrap_or("/"))));
                match m {
                    Ok(m) => {
                        if is_dir {
                            size_text = String::from(tr("Calculating\u{2026}"));
                            contains_text = Some(fmt::items(m.size));
                            roots.push((path.clone(), true));
                        } else {
                            size_text =
                                tr_fmt("{0} ({1} bytes)", &[fmt::size(m.size).as_str(), fmt::grouped(m.size).as_str()]);
                        }
                        rows.push((tr("Created"), self.clock.long(m.crtime)));
                        rows.push((tr("Modified"), self.clock.long(m.mtime)));
                        rows.push((
                            tr("Access"),
                            String::from(if m.read_only() {
                                tr("Read-only") } else { tr("Read and write") }),
                        ));
                    }
                    Err(e) => rows.push((tr("Error"), errors::reason(e))),
                }
            }
            many => {
                title = tr_fmt("{0} items", &[format!("{}", many.len()).as_str()]);
                icon = Icon::Copy;
                let dirs = many.iter().filter(|s| s.is_dir).count();
                kind = format!(
                    "{}, {}",
                    fmt::count(dirs as u64, tr("folder"), tr("folders")),
                    fmt::count((many.len() - dirs) as u64, tr("file"), tr("files"))
                );
                rows.push((tr("Location"), self.cwd.clone()));
                size_text = String::from(tr("Calculating\u{2026}"));
                contains_text = Some(String::new());
                roots = many
                    .iter()
                    .map(|s| (join(&self.cwd, &s.name), s.is_dir))
                    .collect();
            }
        }
        let (mut size_id, mut contains_id) = (WidgetId::NONE, WidgetId::NONE);
        modal_card(ui, |b| {
            b.row().spacing(14).children(|b| {
                b.icon(icon, 36).tone(Tone::Accent);
                b.column().spacing(2).fill().children(|b| {
                    b.heading(&title);
                    b.caption(&kind);
                });
            });
            b.separator();
            b.column().spacing(6).children(|b| {
                let row = |b: &mut Builder<'_, Msg>, k: &str, v: &str| -> WidgetId {
                    let mut id = WidgetId::NONE;
                    b.row().spacing(12).align_items(Align::Start).children(|b| {
                        b.label(k).dim().width(84).text_align(TextAlign::Right);
                        b.label(v).fill().max_lines(3).bind(&mut id);
                    });
                    id
                };
                size_id = row(b, tr("Size"), &size_text);
                if let Some(c) = &contains_text {
                    contains_id = row(b, tr("Contains"), c);
                }
                for (k, v) in &rows {
                    row(b, k, v);
                }
            });
            b.row().spacing(8).children(|b| {
                b.spacer();
                b.button(tr("Close"))
                    .primary()
                    .default_button()
                    .cancel_button()
                    .on_click(Msg::DialogCancel);
            });
        });
        let job = if roots.iter().any(|r| r.1) || roots.len() > 1 {
            jobs::folder_size(roots, &self.waker).ok()
        } else {
            None
        };
        self.show_dialog(
            ui,
            Dialog::Props {
                size: size_id,
                contains: contains_id,
                job,
            },
        );
        ui.focus(WidgetId::NONE);
    }

    fn poll_props(&mut self, ui: &mut Ui<Msg>) {
        let Dialog::Props {
            size,
            contains,
            job: Some(job),
        } = &self.dialog
        else {
            return;
        };
        let st = *job.state.lock();
        let (size, contains) = (*size, *contains);
        let mut s = tr_fmt("{0} ({1} bytes)", &[fmt::size(st.bytes).as_str(), fmt::grouped(st.bytes).as_str()]);
        if !st.done {
            s = format!("{}\u{2026}", fmt::size(st.bytes));
        }
        ui.set_text(size, &s);
        let files = format!(
            "{} {}",
            fmt::grouped(st.files),
            if st.files == 1 { tr("file") } else { tr("files") }
        );
        let dirs = format!(
            "{} {}",
            fmt::grouped(st.dirs),
            if st.dirs == 1 { tr("folder") } else { tr("folders") }
        );
        let mut c = match (st.files, st.dirs) {
            (0, 0) => String::from(tr("Nothing")),
            (_, 0) => files,
            (0, _) => dirs,
            _ => format!("{files}, {dirs}"),
        };
        if st.unreadable > 0 {
            c.push(' ');
            c.push_str(&tr_fmt("({0} unreadable)", &[format!("{}", st.unreadable).as_str()]));
        }
        ui.set_text(contains, &c);
        if st.done
            && let Dialog::Props { job, .. } = &mut self.dialog
        {
            *job = None;
        }
    }

    // ---- keyboard ------------------------------------------------------------------------------

    fn key(&mut self, ui: &mut Ui<Msg>, k: Key, m: Modifiers) {
        let focus = ui.focused();
        let in_list = focus.is_none() || focus == Some(self.w.list);
        let plain = !m.ctrl && !m.alt && !m.logo;
        match k {
            Key::Char(c) if m.ctrl && !m.alt => match (c, m.shift) {
                ('c', false) => self.command(ui, Cmd::Copy),
                ('x', false) => self.command(ui, Cmd::Cut),
                ('v', false) => self.command(ui, Cmd::Paste),
                ('d', false) => self.command(ui, Cmd::Duplicate),
                ('a', false) => self.command(ui, Cmd::SelectAll),
                ('h', false) => self.command(ui, Cmd::ToggleHidden),
                ('n', true) => self.command(ui, Cmd::NewFolder),
                ('l', false) => {
                    ui.set_visible(self.w.crumbs, false);
                    ui.set_visible(self.w.path, true);
                    ui.focus(self.w.path);
                    let n = ui.text(self.w.path).len();
                    ui.select_text(self.w.path, 0..n);
                }
                ('f', false) => {
                    ui.focus(self.w.search);
                    let n = ui.text(self.w.search).len();
                    ui.select_text(self.w.search, 0..n);
                }
                _ => {}
            },
            Key::Delete if plain => self.command(ui, Cmd::Delete),
            Key::Delete if m.shift && !m.ctrl && !m.alt => {
                let sel = self.selection(ui);
                if !sel.is_empty() && !self.read_only(ui) && !self.busy(ui) {
                    self.delete_dialog(ui, sel);
                }
            }
            Key::Char('d') if m.alt && !m.ctrl => {
                ui.set_visible(self.w.crumbs, false);
                ui.set_visible(self.w.path, true);
                ui.focus(self.w.path);
                let n = ui.text(self.w.path).len();
                ui.select_text(self.w.path, 0..n);
            }
            Key::Char(' ') if plain && in_list && matches!(self.dialog, Dialog::None) => {
                self.quick_look(ui);
            }
            Key::Char(' ') if plain && matches!(self.dialog, Dialog::QuickLook) => {
                self.close_dialog(ui);
            }
            Key::F(2) => self.command(ui, Cmd::Rename),
            Key::F(5) => self.update(ui, Msg::Refresh),
            Key::Backspace if plain && in_list => self.update(ui, Msg::Up),
            Key::Up if m.alt => self.update(ui, Msg::Up),
            Key::Left if m.alt => self.update(ui, Msg::Back),
            Key::Right if m.alt => self.update(ui, Msg::Forward),
            Key::Enter if m.alt => self.command(ui, Cmd::Properties),
            Key::Escape => {
                if ui.is_visible(self.w.path) {
                    ui.set_visible(self.w.path, false);
                    ui.set_visible(self.w.crumbs, true);
                    ui.focus(if self.cwd == THIS_PC { self.w.pc } else { self.w.list });
                } else if !ui.text(self.w.search).is_empty() {
                    ui.set_text(self.w.search, "");
                    self.filter(ui);
                    ui.focus(self.w.list);
                } else if focus == Some(self.w.path) || focus == Some(self.w.search) {
                    ui.set_text(self.w.path, &self.cwd);
                    ui.focus(self.w.list);
                } else {
                    ui.set_selection(self.w.list, &[]);
                    self.status(ui);
                }
            }
            Key::Char(c) if plain && in_list && !c.is_control() => self.type_ahead(ui, c),
            _ => {}
        }
    }

    /// Typing a name's first letters jumps to it.
    fn type_ahead(&mut self, ui: &mut Ui<Msg>, c: char) {
        let now = self.cx.now_ms();
        if now.saturating_sub(self.typeahead_at) > 1000 {
            self.typeahead.clear();
        }
        self.typeahead_at = now;
        self.typeahead.extend(c.to_lowercase());
        let cur = ui.selected(self.w.list).unwrap_or(0);
        // A fresh single letter moves on to the next match; a longer prefix stays put if
        // the current row still matches.
        let from = if self.typeahead.chars().count() == 1 {
            cur + 1
        } else {
            cur
        };
        if let Some(r) = self.model(ui).find_prefix(&self.typeahead, from) {
            ui.set_selection(self.w.list, &[r]);
            ui.focus(self.w.list);
            self.status(ui);
        }
    }

    fn filter(&mut self, ui: &mut Ui<Msg>) {
        let keep = self.selected_names(ui);
        let text = String::from(ui.text(self.w.search));
        self.model_mut(ui).set_filter(&text);
        self.select_names(ui, &keep);
        self.status(ui);
    }

    fn path_submit(&mut self, ui: &mut Ui<Msg>) {
        let input = String::from(ui.text(self.w.path));
        ui.set_visible(self.w.path, false);
        ui.set_visible(self.w.crumbs, true);
        if input.trim() == self.display_path(&self.cwd) {
            ui.focus(if self.cwd == THIS_PC { self.w.pc } else { self.w.list });
            return;
        }
        if input.trim() == tr("This PC") || input.trim() == THIS_PC {
            self.go(ui, String::from(THIS_PC), true, Vec::new());
            ui.focus(self.w.pc);
            return;
        }
        let p = resolve(&self.cwd, &places::home(), &input);
        match fs::metadata(&p) {
            Ok(m) if m.is_dir() => {
                self.go(ui, p, true, Vec::new());
                ui.focus(self.w.list);
            }
            Ok(_) => {
                // A file: open its folder with it selected.
                let dir = String::from(parent(&p).unwrap_or("/"));
                self.go(ui, dir, true, vec![String::from(file_name(&p))]);
                ui.focus(self.w.list);
            }
            Err(e) => {
                let msg = if e == Error::NOT_FOUND {
                    tr_fmt("There is no folder {0}.", &[quoted(&p).as_str()])
                } else {
                    tr_fmt("Can\u{2019}t open {0}: {1}", &[quoted(&p).as_str(), errors::reason(e).as_str()])
                };
                self.info(ui, &msg, true);
            }
        }
    }

    fn sort_by(&mut self, ui: &mut Ui<Msg>, col: usize) {
        let Some(&c) = self.model(ui).cols.get(col) else {
            return;
        };
        let cur = self.model(ui).sort;
        let sort = if cur.col == c {
            Sort {
                col: c,
                asc: !cur.asc,
            }
        } else {
            // Sizes and dates: biggest / newest first.
            Sort {
                col: c,
                asc: matches!(c, Col::Name | Col::Kind),
            }
        };
        let keep = self.selected_names(ui);
        self.model_mut(ui).set_sort(sort);
        let arrow = self.model(ui).sort_arrow();
        ui.set_list_sort(self.w.list, arrow);
        self.select_names(ui, &keep);
    }

    fn place(&mut self, ui: &mut Ui<Msg>, list: WidgetId, k: usize) {
        let Some((path, ok)) = ui
            .list_model::<Places>(list)
            .and_then(|p| p.0.get(k))
            .map(|p| (p.path.clone(), p.available))
        else {
            return;
        };
        if !ok {
            self.chrome(ui);
            self.info(
                ui,
                if path.is_empty() {
                    tr("MaxOS cannot open this disk yet.")
                } else {
                    tr("This place is on the data disk, which is not attached.")
                },
                true,
            );
            return;
        }
        if path != self.cwd {
            self.go(ui, path, true, Vec::new());
        }
        ui.focus(if self.cwd == THIS_PC { self.w.pc } else { self.w.list });
    }
}

// ---- «This PC» (B3/V3b, dec. 175) ---------------------------------------------------------------

impl Files {
    /// Reads the drives again and redraws the sidebar tree (`_force` is kept for the callers).
    fn rebuild_sidebar(&mut self, ui: &mut Ui<Msg>, _force: bool) {
        let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
        self.tree.set_disks(Places::disks(data));
        self.tree.clear_cache();
        self.sidebar_select(ui);
    }

    /// Highlights the current folder: its favourite, or its row in the tree.
    fn sidebar_select(&mut self, ui: &mut Ui<Msg>) {
        let k = ui
            .list_model::<Places>(self.w.favourites)
            .and_then(|p| p.index_of(&self.cwd));
        ui.set_selected(self.w.favourites, k);
        if k.is_some() {
            self.tree.clear_selection();
        } else {
            self.tree.reveal(&self.cwd);
        }
        self.draw_tree(ui);
    }

    fn draw_tree(&mut self, ui: &mut Ui<Msg>) {
        let id = self.w.tree;
        let tree = &mut self.tree;
        ui.draw_canvas(id, |d| tree.draw(d));
        let h = self.tree.content_height();
        if h > 0 {
            ui.set_height(id, h);
        }
    }

    fn tree_event(&mut self, ui: &mut Ui<Msg>, e: CanvasEvent) {
        match self.tree.event(&e) {
            TAct::None => {}
            TAct::Redraw => self.draw_tree(ui),
            TAct::Go(path, ok) => {
                self.draw_tree(ui);
                self.go_place(ui, path, ok);
            }
            TAct::Mount(dev) => {
                self.draw_tree(ui);
                self.open_drive(ui, dev);
            }
            TAct::Menu(dev) => {
                self.draw_tree(ui);
                if self.pc.cards.is_empty() {
                    let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
                    self.pc.reload(data);
                }
                if let Some(k) = self.pc.cards.iter().position(|c| c.dev == dev) {
                    self.pc_menu(ui, k);
                }
            }
        }
    }

    /// Opens a place of the sidebar (a folder or «This PC»), or says why it cannot be opened.
    fn go_place(&mut self, ui: &mut Ui<Msg>, path: String, ok: bool) {
        if !ok {
            self.chrome(ui);
            self.info(
                ui,
                if path.is_empty() {
                    tr("MaxOS cannot open this disk yet.")
                } else {
                    tr("This place is on the data disk, which is not attached.")
                },
                true,
            );
            return;
        }
        if path != self.cwd {
            self.go(ui, path, true, Vec::new());
        }
        ui.focus(if self.cwd == THIS_PC { self.w.pc } else { self.w.list });
    }

    /// Shows the drive cards (reading the volumes again) over the file list.
    fn show_pc(&mut self, ui: &mut Ui<Msg>) {
        let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
        self.pc.reload(data);
        self.rebuild_sidebar(ui, false);
        ui.set_visible(self.w.pc, true);
        self.draw_pc(ui);
        self.pc_status(ui);
    }

    fn draw_pc(&mut self, ui: &mut Ui<Msg>) {
        let id = self.w.pc;
        let pc = &mut self.pc;
        ui.draw_canvas(id, |d| pc.draw(d));
    }

    fn pc_status(&mut self, ui: &mut Ui<Msg>) {
        let text = self.pc.status();
        ui.set_text(self.w.status, &text);
    }

    fn pc_event(&mut self, ui: &mut Ui<Msg>, e: CanvasEvent) {
        if self.cwd != THIS_PC {
            return;
        }
        match self.pc.event(&e, now_ms()) {
            Act::None => {}
            Act::Redraw => {
                self.draw_pc(ui);
                self.pc_status(ui);
            }
            Act::Open(k) => {
                self.draw_pc(ui);
                self.pc_open(ui, k);
            }
            Act::Menu(k) => {
                self.draw_pc(ui);
                self.pc_status(ui);
                self.pc_menu(ui, k);
            }
            Act::Rename(k) => {
                self.draw_pc(ui);
                self.pc_rename(ui, k);
            }
        }
    }

    /// A drive of the sidebar that is not mounted was picked: mount it (read-only if it is
    /// protected) and open it, or say why it cannot be opened (`pc_open` does both).
    fn open_drive(&mut self, ui: &mut Ui<Msg>, dev: String) {
        let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
        self.pc.reload(data);
        match self.pc.cards.iter().position(|c| c.dev == dev) {
            Some(k) => self.pc_open(ui, k),
            None => self.info(ui, tr("MaxOS cannot open this disk yet."), true),
        }
    }

    fn pc_open(&mut self, ui: &mut Ui<Msg>, k: usize) {
        let Some((dev, mut path, open, state)) = self
            .pc
            .cards
            .get(k)
            .map(|c| (c.dev.clone(), c.path.clone(), c.open, c.state))
        else {
            return;
        };
        if !open {
            self.info(ui, tr("MaxOS cannot open this disk yet."), true);
            return;
        }
        if state == 1 {
            if fs::mount_volume(&dev).is_err() {
                self.info(ui, &tr_fmt("Could not mount {0}.", &[dev.as_str()]), true);
                return;
            }
            let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
            self.pc.reload(data);
            self.rebuild_sidebar(ui, true);
            path = if maxos_rt::abi::paths::STORAGE_DIR == "/" {
                format!("/{dev}")
            } else {
                format!("{}/{dev}", maxos_rt::abi::paths::STORAGE_DIR)
            };
        }
        self.go(ui, path, true, Vec::new());
        ui.focus(self.w.list);
    }

    fn pc_mount(&mut self, ui: &mut Ui<Msg>, k: usize) {
        let Some((dev, open, state)) = self.pc.cards.get(k).map(|c| (c.dev.clone(), c.open, c.state))
        else {
            return;
        };
        if !open || state != 1 {
            return;
        }
        if fs::mount_volume(&dev).is_err() {
            self.info(ui, &tr_fmt("Could not mount {0}.", &[dev.as_str()]), true);
            return;
        }
        let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
        self.pc.reload(data);
        self.rebuild_sidebar(ui, true);
        if self.cwd == THIS_PC {
            self.draw_pc(ui);
            self.pc_status(ui);
        }
    }

    fn pc_eject(&mut self, ui: &mut Ui<Msg>, k: usize) {
        let Some((dev, ejectable)) = self
            .pc
            .cards
            .get(k)
            .map(|c| (c.dev.clone(), c.state == 0 && !c.is_data))
        else {
            return;
        };
        if !ejectable {
            return;
        }
        if fs::eject_volume(&dev).is_err() {
            self.info(ui, &tr_fmt("Could not eject {0}.", &[dev.as_str()]), true);
            return;
        }
        let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
        self.pc.reload(data);
        self.rebuild_sidebar(ui, true);
        if self.cwd == THIS_PC {
            self.draw_pc(ui);
            self.pc_status(ui);
        }
        self.info(ui, tr("Safe to remove"), false);
    }

    fn pc_rename(&mut self, ui: &mut Ui<Msg>, k: usize) {
        let Some((dev, name)) = self.pc.cards.get(k).map(|c| (c.dev.clone(), c.name.clone()))
        else {
            return;
        };
        let mut field = WidgetId::NONE;
        modal_card(ui, |b| {
            b.label(tr("Rename drive")).role(TextRole::Title);
            b.text_field(&name)
                .placeholder(tr("Drive name"))
                .on_submit(Msg::DialogOk)
                .bind(&mut field);
            b.row().spacing(8).children(|b| {
                b.spacer();
                b.button(tr("Cancel"))
                    .cancel_button()
                    .on_click(Msg::DialogCancel);
                b.button(tr("Save"))
                    .primary()
                    .default_button()
                    .on_click(Msg::DialogOk);
            });
        });
        let len = name.len();
        self.show_dialog(ui, Dialog::RenameDrive { dev, field });
        ui.focus(field);
        ui.select_text(field, 0..len);
    }

    fn rename_drive_ok(&mut self, ui: &mut Ui<Msg>) {
        let Dialog::RenameDrive { dev, field } = &self.dialog else {
            return;
        };
        let dev = dev.clone();
        let new_name = String::from(ui.text(*field).trim());
        let _ = places::save_drive_name(&dev, &new_name);
        if !new_name.is_empty() {
            let _ = fs::set_volume_label(&dev, &new_name);
        }
        self.close_dialog(ui);
        let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
        self.pc.reload(data);
        self.rebuild_sidebar(ui, true);
        if self.cwd == THIS_PC {
            self.draw_pc(ui);
            self.pc_status(ui);
        }
    }

    fn pc_format(&mut self, ui: &mut Ui<Msg>, k: usize) {
        let Some((name, dev, ok, protected)) = self
            .pc
            .cards
            .get(k)
            .map(|c| (c.name.clone(), c.dev.clone(), c.formattable, c.protected))
        else {
            return;
        };
        if !ok {
            return;
        }
        let mut label = WidgetId::NONE;
        let formats = ["MaxFS", "FAT32", "exFAT", "NTFS"];
        modal_card(ui, |b| {
            b.label(tr("Format drive")).role(TextRole::Title);
            b.label(&tr_fmt("Drive: {0} ({1})", &[name.as_str(), dev.as_str()]))
                .role(TextRole::Small)
                .dim();
            b.label(tr("File system")).role(TextRole::Small).dim();
            b.dropdown(&formats, 0).on_select(Msg::PcFormatFs);
            b.label(tr("Volume label")).role(TextRole::Small).dim();
            b.text_field("")
                .placeholder(tr("Optional label"))
                .on_submit(Msg::DialogOk)
                .bind(&mut label);
            b.label(&tr_fmt("All data on {0} will be erased.", &[dev.as_str()]))
                .role(TextRole::Small)
                .dim();
            if protected {
                b.label(tr("This drive is protected: it may hold your own files or another system."))
                    .small()
                    .tone(Tone::Danger)
                    .max_lines(4);
            }
            b.row().spacing(8).children(|b| {
                b.spacer();
                b.button(tr("Cancel"))
                    .cancel_button()
                    .on_click(Msg::DialogCancel);
                b.button(tr("Format"))
                    .destructive()
                    .default_button()
                    .on_click(Msg::DialogOk);
            });
        });
        self.show_dialog(
            ui,
            Dialog::FormatDrive {
                dev,
                name,
                fs_idx: 0,
                label,
            },
        );
        ui.focus(label);
    }

    fn format_drive_ok(&mut self, ui: &mut Ui<Msg>) {
        let Dialog::FormatDrive {
            dev,
            name,
            fs_idx,
            label,
        } = &self.dialog
        else {
            return;
        };
        let (fs_kind, fs_name) = match *fs_idx {
            1 => (maxos_abi::VolumeInfo::FS_FAT32, "FAT32"),
            2 => (maxos_abi::VolumeInfo::FS_EXFAT, "exFAT"),
            3 => (maxos_abi::VolumeInfo::FS_NTFS, "NTFS"),
            _ => (maxos_abi::VolumeInfo::FS_MAXFS, "MaxFS"),
        };
        let dev = dev.clone();
        let name = name.clone();
        let lbl = String::from(ui.text(*label).trim());
        // A protected drive carries the confirmation bit; the kernel refuses it without it.
        let protected = self.pc.cards.iter().any(|c| c.dev == dev && c.protected);
        let fs_kind = if protected {
            fs_kind | FORMAT_ERASE_PROTECTED
        } else {
            fs_kind
        };
        self.close_dialog(ui);
        self.pending_format = Some((dev.clone(), fs_kind, lbl));
        let title = tr_fmt("Format {0} as {1}?", &[name.as_str(), fs_name]);
        let body = tr_fmt("All data on {0} will be erased.", &[dev.as_str()]);
        self.dialogs.message(
            ui,
            MessageBox::new(&title, &body)
                .icon(Icon::Info)
                .destructive(tr("Format"))
                .cancel(tr("Cancel")),
            Msg::PcFormatAnswer,
        );
    }

    fn pc_format_answer(&mut self, ui: &mut Ui<Msg>, choice: Option<usize>) {
        let pending = self.pending_format.take();
        if choice != Some(0) {
            return;
        }
        let Some((dev, fs_kind, label)) = pending else {
            return;
        };
        if fs_kind & FORMAT_ERASE_PROTECTED != 0 {
            // A protected drive: one more, last confirmation before it is erased.
            let title = tr_fmt("Erase protected drive {0}?", &[dev.as_str()]);
            let body = tr("Last warning: its files, or the system installed on it, will be lost for good.");
            self.pending_format = Some((dev, fs_kind, label));
            self.dialogs.message(
                ui,
                MessageBox::new(&title, body)
                    .icon(Icon::Lock)
                    .destructive(tr("Erase"))
                    .cancel(tr("Cancel")),
                Msg::PcFormatErase,
            );
            return;
        }
        self.pc_format_run(ui, dev, fs_kind, label);
    }

    /// The last confirmation to erase a protected drive was answered (`Some(0)`: Erase).
    fn pc_format_erase(&mut self, ui: &mut Ui<Msg>, choice: Option<usize>) {
        let pending = self.pending_format.take();
        if choice != Some(0) {
            return;
        }
        if let Some((dev, fs_kind, label)) = pending {
            self.pc_format_run(ui, dev, fs_kind, label);
        }
    }

    /// Formats `dev` now (`fs_kind` may carry `FORMAT_ERASE_PROTECTED`) and refreshes the views.
    fn pc_format_run(&mut self, ui: &mut Ui<Msg>, dev: String, fs_kind: u8, label: String) {
        let result = fs::format_volume_with(&dev, fs_kind, &label);
        let fs_kind = fs_kind & !FORMAT_ERASE_PROTECTED;
        match result {
            Ok(()) => {}
            Err(maxos_rt::Error::UNSUPPORTED) => {
                self.info(ui, tr("Formatting to this file system is not implemented yet."), true);
                return;
            }
            Err(_) => {
                self.info(ui, &tr_fmt("Could not format {0}.", &[dev.as_str()]), true);
                return;
            }
        }
        let _ = places::save_drive_name(&dev, &label);
        let data = fs::metadata(maxos_rt::abi::paths::DATA_DIR).is_ok_and(|m| m.is_dir());
        self.pc.reload(data);
        self.rebuild_sidebar(ui, true);
        if self.cwd == THIS_PC {
            self.draw_pc(ui);
            self.pc_status(ui);
        }
        let fs_name = match fs_kind {
            maxos_abi::VolumeInfo::FS_FAT32 => "FAT32",
            maxos_abi::VolumeInfo::FS_EXFAT => "exFAT",
            maxos_abi::VolumeInfo::FS_NTFS => "NTFS",
            _ => "MaxFS",
        };
        self.info(ui, &tr_fmt("Formatted as {0}", &[fs_name]), false);
    }

    fn pc_props(&mut self, ui: &mut Ui<Msg>, k: usize) {
        let Some(c) = self.pc.cards.get(k) else {
            return;
        };
        let name = c.name.clone();
        let dev = c.dev.clone();
        let fs_name = String::from(c.fs);
        let bus = String::from(c.bus);
        let pill = c.pill.clone();
        let size = fmt::size(c.size);
        let (used_text, free_text) = if c.state == 0 && c.free != u64::MAX && c.size > 0 {
            let used = c.size.saturating_sub(c.free.min(c.size));
            (fmt::size(used), fmt::size(c.free))
        } else {
            (String::from("\u{2014}"), String::from("\u{2014}"))
        };
        let status = match c.state {
            0 => String::from(tr("Mounted")),
            1 => String::from(tr("Not mounted")),
            2 => String::from(tr("Unsupported format")),
            3 => String::from(tr("No format")),
            _ => String::from("?"),
        };
        let is_data = c.is_data;
        let locked = c.policy == 2;
        let rows: [(&str, String); 8] = [
            (tr("Device"), dev),
            (tr("Bus"), bus),
            (tr("File system"), fs_name),
            (tr("Policy"), pill),
            (tr("Status"), status),
            (tr("Capacity"), size),
            (tr("Used"), used_text),
            (tr("Free"), free_text),
        ];
        modal_card(ui, |b| {
            b.row().spacing(12).align_items(Align::Center).children(|b| {
                b.icon(if locked { Icon::Lock } else { Icon::Memory }, 28);
                b.column().spacing(2).fill().children(|b| {
                    b.label(&name).role(TextRole::Title).max_lines(2);
                    if is_data {
                        b.label(tr("System drive"))
                            .role(TextRole::Small)
                            .dim();
                    }
                });
            });
            b.separator();
            for (k, v) in &rows {
                b.row().spacing(12).children(|b| {
                    b.label(k).role(TextRole::Small).dim().width(104);
                    b.label(v).role(TextRole::Small).fill().max_lines(2);
                });
            }
            b.row().spacing(8).children(|b| {
                b.spacer();
                b.button(tr("Close"))
                    .primary()
                    .default_button()
                    .cancel_button()
                    .on_click(Msg::DialogCancel);
            });
        });
        self.show_dialog(ui, Dialog::QuickLook);
        ui.focus(WidgetId::NONE);
    }

    fn pc_menu(&mut self, ui: &mut Ui<Msg>, k: usize) {
        let Some((open, state, is_data, formattable)) = self
            .pc
            .cards
            .get(k)
            .map(|c| (c.open, c.state, c.is_data, c.formattable))
        else {
            return;
        };
        let at = ui.pointer().unwrap_or_default();
        let mut items = vec![
            MenuItem::new(tr("Open"), Msg::PcOpen(k))
                .icon(Icon::Folder)
                .enabled(open),
        ];
        if state == 1 && open {
            items.push(MenuItem::new(tr("Mount"), Msg::PcMount(k)));
        }
        if state == 0 && !is_data {
            items.push(MenuItem::new(tr("Eject"), Msg::PcEject(k)));
        }
        items.push(MenuItem::separator());
        if formattable {
            items.push(MenuItem::new(tr("Format\u{2026}"), Msg::PcFormat(k)));
        }
        items.push(
            MenuItem::new(tr("Rename\u{2026}"), Msg::PcRename(k))
                .shortcut("F2"),
        );
        items.push(MenuItem::separator());
        items.push(MenuItem::new(tr("Properties"), Msg::PcProps(k)).icon(Icon::Info));
        ui.popup_menu(at, items, None);
    }
}

/// The first bytes of a file, classified.
fn sniff(path: &str) -> Option<Sniffed> {
    let f = File::open(path).ok()?;
    let mut buf = [0u8; 1024];
    let n = f.read(&mut buf).ok()?;
    Some(kinds::sniff(&buf[..n]))
}

impl App for Files {
    type Msg = Msg;

    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        if !matches!(msg, Msg::PathSubmit)
            && ui.is_visible(self.w.path)
            && ui.focused() != Some(self.w.path)
        {
            ui.set_visible(self.w.path, false);
            ui.set_visible(self.w.crumbs, true);
            self.draw_crumbs(ui);
        }
        match msg {
            Msg::Back => {
                if let Some(p) = self.history.back(&self.cwd) {
                    let from = String::from(file_name(&self.cwd));
                    self.go(ui, p, false, vec![from]);
                }
            }
            Msg::Forward => {
                if let Some(p) = self.history.forward(&self.cwd) {
                    self.go(ui, p, false, Vec::new());
                }
            }
            Msg::Up => {
                if let Some(p) = archive::parent_path(&self.cwd) {
                    self.go(ui, p, true, Vec::new());
                } else if let Some(p) = self.parent_or_pc(&self.cwd) {
                    let from = if p == THIS_PC {
                        Vec::new()
                    } else {
                        vec![String::from(file_name(&self.cwd))]
                    };
                    self.go(ui, p, true, from);
                }
            }
            Msg::Refresh => {
                if self.cwd == THIS_PC {
                    self.show_pc(ui);
                } else {
                    let keep = self.selected_names(ui);
                    self.start_load(ui, true, keep);
                    self.volume(ui);
                    self.rebuild_sidebar(ui, true);
                }
            }
            Msg::PathSubmit => self.path_submit(ui),
            Msg::Filter => self.filter(ui),
            Msg::Place(k) => self.place(ui, self.w.favourites, k),
            Msg::Tree(e) => self.tree_event(ui, e),
            Msg::Crumbs(e) => self.crumbs_event(ui, e),
            Msg::GoPath(p) => self.go_place(ui, p, true),
            Msg::Pc(e) => self.pc_event(ui, e),
            Msg::PcOpen(k) => self.pc_open(ui, k),
            Msg::PcMount(k) => self.pc_mount(ui, k),
            Msg::PcProps(k) => self.pc_props(ui, k),
            Msg::PcEject(k) => self.pc_eject(ui, k),
            Msg::PcRename(k) => self.pc_rename(ui, k),
            Msg::PcFormat(k) => self.pc_format(ui, k),
            Msg::PcFormatFs(idx) => {
                if let Dialog::FormatDrive { fs_idx, .. } = &mut self.dialog {
                    *fs_idx = idx;
                }
            }
            Msg::PcFormatAnswer(c) => self.pc_format_answer(ui, c),
            Msg::PcFormatErase(c) => self.pc_format_erase(ui, c),
            Msg::Select => self.status(ui),
            Msg::Activate(r) => self.activate(ui, r),
            Msg::Context(r) => {
                self.status(ui);
                if r == usize::MAX {
                    let at = ui.pointer().unwrap_or_default();
                    self.folder_menu(ui, at);
                } else {
                    self.item_menu(ui);
                }
            }
            Msg::Header(c) => self.sort_by(ui, c),
            Msg::Key(k, m) => self.key(ui, k, m),
            Msg::Focus(true) => {
                if self.cwd == THIS_PC {
                    self.show_pc(ui);
                } else {
                    self.refresh_if_changed(ui);
                    self.rebuild_sidebar(ui, true);
                }
            }
            Msg::Focus(false) => {}
            Msg::Resized(s) => self.adapt(ui, s),
            Msg::Wake => {
                jobs::drain(&self.rx);
                self.poll_load(ui);
                self.poll_op(ui);
                self.poll_props(ui);
            }
            Msg::Cmd(c) => {
                if self.cwd != THIS_PC || matches!(c, Cmd::ToggleHidden | Cmd::ToggleSystem) {
                    self.command(ui, c);
                }
            }
            Msg::More => self.more_menu(ui),
            Msg::DialogEdit => {
                self.check_name(ui);
            }
            Msg::DialogOk => match &self.dialog {
                Dialog::Name { .. } => self.name_ok(ui),
                Dialog::RenameDrive { .. } => self.rename_drive_ok(ui),
                Dialog::FormatDrive { .. } => self.format_drive_ok(ui),
                _ => self.close_dialog(ui),
            },
            Msg::Dialog(m) => self.dialogs.update(ui, m),
            Msg::DeleteAnswer(k) => self.delete_answer(ui, k),
            Msg::Clock(tz, h24) => self.set_clock(ui, tz, h24),
            Msg::DialogCancel => self.close_dialog(ui),
            Msg::Conflict(c) => self.conflict_choice(ui, c),
            Msg::ApplyAll(on) => {
                if let Dialog::Conflict { all, .. } = &mut self.dialog {
                    *all = on;
                }
            }
            Msg::CancelOp => {
                if let Some(op) = &self.op {
                    op.job.cancel();
                    ui.set_text(self.w.op_text, tr("Canceling\u{2026}"));
                }
            }
            Msg::ShowOpBar(serial) => {
                if let Some(op) = &mut self.op
                    && op.serial == serial
                {
                    op.bar = true;
                    let st = op.job.state.lock();
                    let (t, f) = (Self::op_text(&st), st.fraction());
                    drop(st);
                    ui.set_text(self.w.op_text, &t);
                    ui.set_value(self.w.op_progress, f);
                    ui.set_visible(self.w.opbar, true);
                }
            }
            Msg::DismissInfo => self.hide_info(ui),
            Msg::CloseRequested => {
                if let Some(op) = &self.op {
                    // Stop cleanly (no half-written file), then quit.
                    op.job.cancel();
                    self.quit_after_op = true;
                } else {
                    self.cx.quit(0);
                }
            }
        }
    }
}

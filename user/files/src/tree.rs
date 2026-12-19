//! The sidebar folder tree (B3/V3d, dec. 178): «This PC» with its drives, then «System», each
//! unfoldable down to any folder, painted on one canvas (arrows, indentation, separators,
//! scrolling). Children are read lazily (folders only) and cached; the tree opens by itself
//! down to the folder being shown (`reveal`).

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use files_core::path::join;
use maxos_i18n::tr;
use maxos_rt::fs;
use maxos_ui::*;

use crate::computer::fit;
use crate::places::{Places, THIS_PC};

const ITEM: u8 = 0;
const SEP: u8 = 1;
const HEAD: u8 = 2;
const MAX_DEPTH: i32 = 24;
/// Folders read per directory at most (a huge folder must not freeze the window).
const MAX_SCAN: usize = 4000;

struct TRow {
    /// Unique, stable id of the row (also the key of its fold state).
    key: String,
    name: String,
    /// Where it goes when clicked (`THIS_PC`, a folder, or empty if it cannot be opened).
    path: String,
    /// Block device name when this row is a drive (`pc>...` depth 1).
    dev: String,
    icon: Icon,
    depth: i32,
    avail: bool,
    expandable: bool,
    expanded: bool,
    kind: u8,
}

fn sep() -> TRow {
    TRow {
        key: String::new(),
        name: String::new(),
        path: String::new(),
        dev: String::new(),
        icon: Icon::Folder,
        depth: 0,
        avail: true,
        expandable: false,
        expanded: false,
        kind: SEP,
    }
}

/// What the app must do after an event.
pub enum TAct {
    None,
    Redraw,
    /// Open this place (`path`, whether it can be opened).
    Go(String, bool),
    /// Right-click context menu on a drive (`dev`).
    Menu(String),
    /// A drive that is not mounted was clicked (`dev`): mount it and open it.
    Mount(String),
}

#[derive(Default)]
pub struct Tree {
    /// The drives: (name, icon, path, dev, available).
    disks: Vec<(String, Icon, String, String, bool)>,
    expanded: BTreeSet<String>,
    cache: BTreeMap<String, Vec<String>>,
    rows: Vec<TRow>,
    /// Visible row rectangles of the last draw: (rect, row, x where the arrow zone ends).
    rects: Vec<(Rect, usize, i32)>,
    /// Key of the row of the folder on screen.
    sel_key: String,
    /// Keyboard cursor (row index).
    cur: Option<usize>,
    hover: Option<usize>,
    scroll: i32,
    content_h: i32,
    view_h: i32,
    reveal_pending: bool,
    follow_cur: bool,
    init: bool,
    show_system: bool,
}

/// Is `path` equal to or inside `dir`?
fn within(path: &str, dir: &str) -> bool {
    if dir == "/" {
        path.starts_with('/')
    } else {
        path == dir || path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'))
    }
}

impl Tree {
    /// The drives (call again when they change). The first time, «This PC» starts unfolded.
    pub fn set_disks(&mut self, p: Places) {
        self.disks = p
            .0
            .into_iter()
            .map(|p| (p.name, p.icon, p.path, p.dev, p.available))
            .collect();
        if !self.init {
            self.init = true;
            self.expanded.insert(String::from("pc"));
        }
    }

    /// Forgets the folder lists read so far (they are read again when needed).
    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    pub fn show_system(&self) -> bool {
        self.show_system
    }

    pub fn set_show_system(&mut self, on: bool) {
        self.show_system = on;
    }

    pub fn content_height(&self) -> i32 {
        self.content_h.max(120)
    }

    pub fn clear_selection(&mut self) {
        self.cur = None;
        self.sel_key.clear();
    }

    /// Unfolds the tree down to `cwd` (never folds anything) and marks it as the current one.
    pub fn reveal(&mut self, cwd: &str) {
        self.reveal_pending = true;
        self.cur = None;
        if cwd == THIS_PC {
            self.sel_key = String::from("pc");
            return;
        }
        // The deepest root that contains `cwd`: a drive, «/» or «/bin».
        let mut cand: Vec<(String, String, bool)> = Vec::new();
        for (name, _, path, _, avail) in &self.disks {
            if *avail && !path.is_empty() {
                cand.push((format!("pc>{name}"), path.clone(), true));
            }
        }
        if self.show_system {
            cand.push((
                format!("sys>{}", maxos_rt::abi::paths::SYSTEM_DIR),
                String::from(maxos_rt::abi::paths::SYSTEM_DIR),
                false,
            ));
            cand.push((
                format!("sys>{}", maxos_rt::abi::paths::APPS_DIR),
                String::from(maxos_rt::abi::paths::APPS_DIR),
                false,
            ));
        }
        let mut best: Option<(String, String, bool)> = None;
        for c in cand {
            if within(cwd, &c.1) && best.as_ref().is_none_or(|b| c.1.len() > b.1.len()) {
                best = Some(c);
            }
        }
        let Some((mut key, root, is_disk)) = best else {
            self.sel_key.clear();
            return;
        };
        if is_disk {
            self.expanded.insert(String::from("pc"));
        }
        let rest = if root == "/" { &cwd[1..] } else { &cwd[root.len()..] };
        for comp in rest.split('/').filter(|s| !s.is_empty()) {
            self.expanded.insert(key.clone());
            key = format!("{key}>{comp}");
        }
        self.sel_key = key;
    }

    /// Sub-folders of `path` (names, sorted, hidden ones left out), read once.
    fn children(&mut self, path: &str) -> Vec<String> {
        if let Some(v) = self.cache.get(path) {
            return v.clone();
        }
        let mut v: Vec<String> = Vec::new();
        if let Ok(rd) = fs::read_dir(path) {
            for item in rd.take(MAX_SCAN) {
                if let Ok(d) = item
                    && d.is_dir()
                    && !d.name.starts_with('.')
                {
                    v.push(d.name);
                }
            }
        }
        v.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
        self.cache.insert(String::from(path), v.clone());
        v
    }

    /// Does `path` have at least one visible sub-folder? Cached per directory.
    fn has_kids(&mut self, path: &str) -> bool {
        !self.children(path).is_empty()
    }

    /// Adds the rows of the folders under `path`; returns how many there are.
    fn walk(&mut self, rows: &mut Vec<TRow>, path: &str, key: &str, depth: i32) -> usize {
        if depth > MAX_DEPTH {
            return 0;
        }
        let names = self.children(path);
        for name in &names {
            let p = join(path, name);
            let k = format!("{key}>{name}");
            let open = self.expanded.contains(&k);
            let idx = rows.len();
            let kids = if depth < MAX_DEPTH { self.has_kids(&p) } else { false };
            rows.push(TRow {
                key: k.clone(),
                name: name.clone(),
                path: p.clone(),
                dev: String::new(),
                icon: Icon::Folder,
                depth,
                avail: true,
                expandable: kids,
                expanded: open && kids,
                kind: ITEM,
            });
            if open && self.walk(rows, &p, &k, depth + 1) == 0 {
                rows[idx].expandable = false;
            }
        }
        names.len()
    }

    /// Rebuilds the list of visible rows.
    fn flatten(&mut self) {
        let mut rows: Vec<TRow> = Vec::new();
        rows.push(sep());
        let pc_open = self.expanded.contains("pc");
        rows.push(TRow {
            key: String::from("pc"),
            name: String::from(tr("This PC")),
            path: String::from(THIS_PC),
            dev: String::new(),
            icon: Icon::Grid,
            depth: 0,
            avail: true,
            expandable: true,
            expanded: pc_open,
            kind: ITEM,
        });
        if pc_open {
            for (name, icon, path, dev, avail) in self.disks.clone() {
                let key = format!("pc>{name}");
                let open = avail && self.expanded.contains(&key);
                let idx = rows.len();
                let kids = avail && self.has_kids(&path);
                rows.push(TRow {
                    key: key.clone(),
                    name,
                    path: path.clone(),
                    dev,
                    icon,
                    depth: 1,
                    avail,
                    expandable: kids,
                    expanded: open,
                    kind: ITEM,
                });
                if open && self.walk(&mut rows, &path, &key, 2) == 0 {
                    rows[idx].expandable = false;
                }
            }
        }
        if self.show_system {
            rows.push(sep());
            rows.push(TRow {
                key: String::new(),
                name: String::from(tr("SYSTEM")),
                path: String::new(),
                dev: String::new(),
                icon: Icon::Folder,
                depth: 0,
                avail: true,
                expandable: false,
                expanded: false,
                kind: HEAD,
            });
            for (name, icon, path) in [
                (tr("System"), Icon::Cpu, maxos_rt::abi::paths::SYSTEM_DIR),
                (tr("Programs"), Icon::Terminal, maxos_rt::abi::paths::APPS_DIR),
            ] {
                let key = format!("sys>{path}");
                let open = self.expanded.contains(&key);
                let expandable = self.has_kids(path);
                rows.push(TRow {
                    key: key.clone(),
                    name: String::from(name),
                    path: String::from(path),
                    dev: String::new(),
                    icon,
                    depth: 0,
                    avail: true,
                    expandable,
                    expanded: open && expandable,
                    kind: ITEM,
                });
                if open && self.walk(&mut rows, path, &key, 1) == 0 {
                    // keep collapsed when empty
                }
            }
        }
        self.rows = rows;
    }

    fn toggle(&mut self, key: &str) {
        if !self.expanded.remove(key) {
            self.expanded.insert(String::from(key));
        }
    }

    fn hit(&self, p: Point) -> Option<(usize, i32)> {
        self.rects
            .iter()
            .find(|(r, _, _)| r.contains(p))
            .map(|(_, i, a)| (*i, *a))
    }

    pub fn event(&mut self, e: &CanvasEvent) -> TAct {
        match e {
            CanvasEvent::Resized(_) => TAct::Redraw,
            CanvasEvent::PointerMove { pos, .. } => {
                let h = self.hit(*pos).map(|(i, _)| i);
                if h == self.hover {
                    TAct::None
                } else {
                    self.hover = h;
                    TAct::Redraw
                }
            }
            CanvasEvent::PointerLeave => {
                if self.hover.take().is_some() {
                    TAct::Redraw
                } else {
                    TAct::None
                }
            }
            CanvasEvent::Scroll { dy, .. } => {
                let max = (self.content_h - self.view_h).max(0);
                let s = (self.scroll + *dy).clamp(0, max);
                if s == self.scroll {
                    TAct::None
                } else {
                    self.scroll = s;
                    TAct::Redraw
                }
            }
            CanvasEvent::PointerDown { pos, button, .. } => {
                let Some((i, arrow_end)) = self.hit(*pos) else {
                    return TAct::None;
                };
                if matches!(button, MouseButton::Right) {
                    let dev = self.rows[i].dev.clone();
                    if !dev.is_empty() {
                        self.cur = Some(i);
                        return TAct::Menu(dev);
                    }
                    return TAct::None;
                }
                if !matches!(button, MouseButton::Left) {
                    return TAct::None;
                }
                self.cur = Some(i);
                let (expandable, key, path, avail, dev) = {
                    let r = &self.rows[i];
                    (r.expandable, r.key.clone(), r.path.clone(), r.avail, r.dev.clone())
                };
                if expandable && pos.x < arrow_end {
                    self.toggle(&key);
                    TAct::Redraw
                } else if !avail && !dev.is_empty() {
                    TAct::Mount(dev)
                } else {
                    TAct::Go(path, avail)
                }
            }
            CanvasEvent::KeyDown { key, .. } => self.key(key),
            _ => TAct::None,
        }
    }

    fn key(&mut self, key: &Key) -> TAct {
        let items: Vec<usize> = (0..self.rows.len())
            .filter(|&i| self.rows[i].kind == ITEM)
            .collect();
        if items.is_empty() {
            return TAct::None;
        }
        let start = self.cur.or_else(|| {
            items
                .iter()
                .copied()
                .find(|&i| self.rows[i].key == self.sel_key)
        });
        let pos = start.and_then(|c| items.iter().position(|&i| i == c));
        match key {
            Key::Down => {
                let n = pos.map_or(0, |p| (p + 1).min(items.len() - 1));
                self.cur = Some(items[n]);
                self.follow_cur = true;
                TAct::Redraw
            }
            Key::Up => {
                let n = pos.map_or(0, |p| p.saturating_sub(1));
                self.cur = Some(items[n]);
                self.follow_cur = true;
                TAct::Redraw
            }
            Key::Enter => match start {
                Some(i) if !self.rows[i].avail && !self.rows[i].dev.is_empty() => {
                    TAct::Mount(self.rows[i].dev.clone())
                }
                Some(i) => TAct::Go(self.rows[i].path.clone(), self.rows[i].avail),
                None => TAct::None,
            },
            Key::Right => {
                if let Some(i) = start
                    && self.rows[i].expandable
                    && !self.rows[i].expanded
                {
                    let k = self.rows[i].key.clone();
                    self.toggle(&k);
                    return TAct::Redraw;
                }
                TAct::None
            }
            Key::Left => {
                if let Some(i) = start
                    && self.rows[i].expanded
                {
                    let k = self.rows[i].key.clone();
                    self.toggle(&k);
                    return TAct::Redraw;
                }
                TAct::None
            }
            _ => TAct::None,
        }
    }

    pub fn draw(&mut self, d: &mut CanvasDraw<'_>) {
        let t = *d.theme;
        let size = d.size();
        if size.w <= 0 || size.h <= 0 {
            return;
        }
        self.flatten();
        let rows = core::mem::take(&mut self.rows);
        d.canvas
            .fill_rect_copy(Rect::new(0, 0, size.w, size.h), t.colors.chrome);
        let height = |k: u8| -> i32 {
            match k {
                SEP => t.px(13),
                HEAD => t.px(26),
                _ => t.px(28),
            }
        };
        let mut tops: Vec<i32> = Vec::with_capacity(rows.len());
        let mut total = 0;
        for r in &rows {
            tops.push(total);
            total += height(r.kind);
        }
        self.content_h = total;
        self.view_h = size.h;
        // Keep the wanted row in view.
        let target = if self.reveal_pending {
            rows.iter()
                .position(|r| r.kind == ITEM && r.key == self.sel_key)
        } else if self.follow_cur {
            self.cur
        } else {
            None
        };
        self.reveal_pending = false;
        self.follow_cur = false;
        let _ = target;
        self.scroll = 0;
        self.rects.clear();
        for (i, r) in rows.iter().enumerate() {
            let h = height(r.kind);
            let y = tops[i] - self.scroll;
            if y + h <= 0 || y >= size.h {
                continue;
            }
            match r.kind {
                SEP => {
                    d.canvas.fill_rect(
                        Rect::new(t.px(6), y + h / 2, size.w - t.px(12), t.line().max(1)),
                        t.colors.border,
                    );
                }
                HEAD => {
                    let b = TextRole::Small.baseline_in(&t, y + t.px(6), h - t.px(6));
                    d.text(TextRole::Small, Point::new(t.px(10), b), &r.name, t.colors.text_dim);
                }
                _ => self.paint_row(d, &t, r, i, y, h, size.w),
            }
        }
        self.rows = rows;
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(&mut self, d: &mut CanvasDraw<'_>, t: &Theme, r: &TRow, i: usize, y: i32, h: i32, w: i32) {
        let area = Rect::new(t.px(2), y, w - t.px(4), h);
        let sel = r.key == self.sel_key;
        let hot = self.hover == Some(i) || self.cur == Some(i);
        if sel {
            d.canvas.fill_rounded_rect(area, t.radius, t.colors.accent_soft);
        } else if hot {
            d.canvas.fill_rounded_rect(area, t.radius, t.colors.control_hover);
        }
        let ix = t.px(6) + r.depth * t.px(14);
        let aw = t.px(18);
        if r.expandable {
            let ic = if r.expanded { Icon::ChevronDown } else { Icon::ChevronRight };
            d.icons
                .draw_centered(&mut d.canvas, ic, Rect::new(ix, y, aw, h), t.px(14), t.colors.text_dim);
        }
        let icx = ix + aw;
        d.icons.draw_centered(
            &mut d.canvas,
            r.icon,
            Rect::new(icx, y, t.px(20), h),
            t.px(16),
            t.colors.text_dim,
        );
        let tx = icx + t.px(26);
        let label = fit(TextRole::Small, t, &r.name, (w - tx - t.px(6)).max(0));
        let b = TextRole::Small.baseline_in(t, y, h);
        let color = if r.avail { t.colors.text } else { t.colors.text_dim };
        d.text(TextRole::Small, Point::new(tx, b), &label, color);
        self.rects.push((area, i, ix + aw));
    }
}

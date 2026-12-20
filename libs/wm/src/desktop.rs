//! Desktop icons grid, drag-and-drop, inline rename, and right-click context menu.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use maxos_gfx::{draw_text, draw_text_elided, measure, Canvas, Color, GlyphCache, Point, Rect, Size, Surface, TextStyle};
use maxos_i18n::{tr, tr_fmt};
use maxos_ui::{Icon, IconCache, Scale};

use crate::look::Look;

const DOUBLE_CLICK_MS: u64 = 400;
const DOUBLE_CLICK_DIST: i32 = 6;

const DM_W: i32 = 200;
const DM_ROW: i32 = 34;
const DM_SEP: i32 = 9;
const DM_PAD: i32 = 6;

/// Kind of item shown on the desktop grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopItemKind {
    /// Virtual "This PC" entry.
    ThisPc,
    /// Virtual "Trash" entry.
    Trash,
    /// Directory inside `/Data/Users/Max/Desktop`.
    Folder,
    /// Regular file inside `/Data/Users/Max/Desktop`.
    File,
    /// `.link` shortcut file inside `/Data/Users/Max/Desktop`.
    Link,
}

/// Input descriptor for a desktop icon passed to [`crate::Engine::set_desktop_icons`].
#[derive(Clone, Debug)]
pub struct DesktopEntry {
    /// Stable entry id (file name or `"__this_pc__"`).
    pub id: String,
    /// Visible label under the icon.
    pub label: String,
    /// Icon glyph.
    pub icon: Icon,
    /// Command launched on double-click / Open.
    pub command: String,
    /// Path inside `/Data/Users/Max/Desktop` (`None` for virtual items).
    pub path: Option<String>,
    /// Item kind.
    pub kind: DesktopItemKind,
    /// Saved grid cell `(col, row)`, if any.
    pub cell: Option<(i32, i32)>,
    /// Optional status dot (e.g. non-empty Trash).
    pub badge: bool,
}

#[derive(Clone, Debug)]
pub struct DesktopIcon {
    pub id: String,
    pub label: String,
    pub icon: Icon,
    pub command: String,
    pub path: Option<String>,
    pub kind: DesktopItemKind,
    pub cell: Option<(i32, i32)>,
    pub badge: bool,
    pub rect: Rect,
}

#[derive(Clone, Copy, Debug)]
pub struct DesktopDrag {
    pub idx: usize,
    pub cursor: Point,
    pub drop_folder: Option<usize>,
}

#[derive(Default)]
pub struct DesktopIcons {
    pub items: Vec<DesktopIcon>,
    pub selected: Option<usize>,
    pub drag: Option<DesktopDrag>,
    pub renaming: Option<usize>,
    pub rename_buf: String,
    last_click: Option<(u64, Point, usize)>,
    work_area: Rect,
    scale: i32,
}

impl DesktopIcons {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_items(
        &mut self,
        entries: Vec<DesktopEntry>,
        work_area: Rect,
        scale: i32,
    ) -> Vec<Rect> {
        let mut dirty: Vec<Rect> = self.items.iter().map(|i| i.rect).collect();
        self.work_area = work_area;
        self.scale = scale.max(100);
        self.items = entries
            .into_iter()
            .map(|e| DesktopIcon {
                id: e.id,
                label: e.label,
                icon: e.icon,
                command: e.command,
                path: e.path,
                kind: e.kind,
                cell: e.cell,
                badge: e.badge,
                rect: Rect::EMPTY,
            })
            .collect();
        self.selected = None;
        self.last_click = None;
        self.drag = None;
        self.renaming = None;
        self.rename_buf.clear();
        self.layout();
        for it in &self.items {
            dirty.push(it.rect);
        }
        dirty
    }

    pub fn relayout(&mut self, work_area: Rect, scale: i32) {
        self.work_area = work_area;
        self.scale = scale.max(100);
        self.layout();
    }

    fn px(&self, v: i32) -> i32 {
        (v * self.scale + 50) / 100
    }

    fn grid_metrics(&self) -> (i32, i32, i32, i32, i32, i32) {
        let pad = self.px(16);
        let cell_w = self.px(88);
        let cell_h = self.px(92);
        let gap = self.px(8);
        let avail_w = (self.work_area.w - 2 * pad).max(cell_w);
        let avail_h = (self.work_area.h - 2 * pad).max(cell_h);
        let cols = ((avail_w + gap) / (cell_w + gap)).max(1);
        let rows = ((avail_h + gap) / (cell_h + gap)).max(1);
        (pad, cell_w, cell_h, gap, cols, rows)
    }

    pub fn cell_at(&self, p: Point) -> (i32, i32) {
        let (pad, cell_w, cell_h, gap, cols, rows) = self.grid_metrics();
        let step_x = (cell_w + gap).max(1);
        let step_y = (cell_h + gap).max(1);
        let col = ((p.x - (self.work_area.x + pad)) / step_x).clamp(0, cols - 1);
        let row = ((p.y - (self.work_area.y + pad)) / step_y).clamp(0, rows - 1);
        (col, row)
    }

    fn layout(&mut self) {
        let (pad, cell_w, cell_h, gap, cols, rows) = self.grid_metrics();
        let base_x = self.work_area.x + pad;
        let base_y = self.work_area.y + pad;
        let total = (cols * rows) as usize;
        let mut occupied = vec![false; total];
        let mut placed = vec![false; self.items.len()];

        for (i, it) in self.items.iter_mut().enumerate() {
            if let Some((c, r)) = it.cell
                && c >= 0
                && c < cols
                && r >= 0
                && r < rows
            {
                let slot = (c * rows + r) as usize;
                if !occupied[slot] {
                    occupied[slot] = true;
                    placed[i] = true;
                }
            }
        }

        let mut next_slot = 0usize;
        for (i, it) in self.items.iter_mut().enumerate() {
            if !placed[i] {
                while next_slot < total && occupied[next_slot] {
                    next_slot += 1;
                }
                if next_slot < total {
                    occupied[next_slot] = true;
                    let c = (next_slot as i32) / rows;
                    let r = (next_slot as i32) % rows;
                    it.cell = Some((c, r));
                } else {
                    let extra = i as i32;
                    it.cell = Some((extra / rows, extra % rows));
                }
            }
            let (c, r) = it.cell.unwrap_or((0, 0));
            it.rect = Rect::new(
                base_x + c * (cell_w + gap),
                base_y + r * (cell_h + gap),
                cell_w,
                cell_h,
            );
        }
    }

    pub fn hit(&self, p: Point) -> Option<usize> {
        self.items.iter().position(|it| it.rect.contains(p))
    }

    /// If `dragged_idx` can be dropped on the icon at `p` (a folder or Trash), returns that target's index.
    pub fn drop_target(&self, p: Point, dragged_idx: usize) -> Option<usize> {
        let src = self.items.get(dragged_idx)?;
        let target = self.hit(p)?;
        if target == dragged_idx {
            return None;
        }
        match self.items[target].kind {
            DesktopItemKind::Folder
                if matches!(src.kind, DesktopItemKind::File | DesktopItemKind::Folder) =>
            {
                Some(target)
            }
            DesktopItemKind::Trash
                if matches!(
                    src.kind,
                    DesktopItemKind::File | DesktopItemKind::Folder | DesktopItemKind::Link
                ) =>
            {
                Some(target)
            }
            _ => None,
        }
    }

    /// Moves `idx` to grid cell `(col, row)`, swapping if another icon occupies it.
    pub fn move_to_cell(&mut self, idx: usize, col: i32, row: i32) -> Vec<Rect> {
        let mut dirty = Vec::new();
        let (_, _, _, _, cols, rows) = self.grid_metrics();
        let col = col.clamp(0, cols - 1);
        let row = row.clamp(0, rows - 1);
        if idx >= self.items.len() {
            return dirty;
        }
        let old_cell = self.items[idx].cell;
        if old_cell == Some((col, row)) {
            return dirty;
        }
        dirty.push(self.items[idx].rect);
        if let Some(other) = self.items.iter().position(|it| it.cell == Some((col, row))) {
            dirty.push(self.items[other].rect);
            self.items[other].cell = old_cell;
        }
        self.items[idx].cell = Some((col, row));
        self.layout();
        dirty.push(self.items[idx].rect);
        for it in &self.items {
            if it.cell == old_cell {
                dirty.push(it.rect);
            }
        }
        dirty
    }

    pub fn positions(&self) -> Vec<(String, i32, i32)> {
        self.items
            .iter()
            .filter_map(|it| it.cell.map(|(c, r)| (it.id.clone(), c, r)))
            .collect()
    }

    pub fn drag_rect(&self, cursor: Point) -> Rect {
        let cell_w = self.px(88);
        let cell_h = self.px(92);
        Rect::new(cursor.x - cell_w / 2, cursor.y - cell_h / 2, cell_w, cell_h)
    }

    /// Selects `idx` (if `Some`) and returns any damaged rects.
    pub fn select(&mut self, idx: Option<usize>) -> Vec<Rect> {
        let mut dirty = Vec::new();
        if self.selected != idx {
            if let Some(old) = self.selected.and_then(|k| self.items.get(k)) {
                dirty.push(old.rect);
            }
            self.selected = idx;
            if let Some(new_i) = idx.and_then(|k| self.items.get(k)) {
                dirty.push(new_i.rect);
            }
        }
        dirty
    }

    /// Moves selection with arrow keys `(dx, dy)` and returns damaged rects.
    pub fn nav(&mut self, dx: i32, dy: i32) -> Vec<Rect> {
        if self.items.is_empty() {
            return Vec::new();
        }
        let Some(cur) = self.selected else {
            return self.select(Some(0));
        };
        let (cx, cy) = self.items[cur].cell.unwrap_or((0, 0));
        let mut best: Option<(i32, usize)> = None;
        for (i, it) in self.items.iter().enumerate() {
            if i == cur {
                continue;
            }
            let (ix, iy) = it.cell.unwrap_or((0, 0));
            let ok = (dx == 0 || (ix - cx) * dx > 0) && (dy == 0 || (iy - cy) * dy > 0);
            if !ok {
                continue;
            }
            let primary = if dx != 0 { (ix - cx).abs() } else { (iy - cy).abs() };
            let secondary = if dx != 0 { (iy - cy).abs() } else { (ix - cx).abs() };
            let score = primary * 100 + secondary;
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, i));
            }
        }
        if let Some((_, next)) = best {
            self.select(Some(next))
        } else {
            Vec::new()
        }
    }

    pub fn start_rename(&mut self, idx: usize) -> Option<Rect> {
        let it = self.items.get(idx)?;
        if it.path.is_none() {
            return None;
        }
        self.renaming = Some(idx);
        self.rename_buf = it.label.clone();
        self.selected = Some(idx);
        Some(it.rect)
    }

    pub fn cancel_rename(&mut self) -> Option<Rect> {
        let idx = self.renaming.take()?;
        self.rename_buf.clear();
        self.items.get(idx).map(|it| it.rect)
    }

    pub fn commit_rename(&mut self) -> (Option<Rect>, Option<(String, String)>) {
        let Some(idx) = self.renaming.take() else {
            return (None, None);
        };
        let new_name = self.rename_buf.trim();
        let req = if !new_name.is_empty()
            && let Some(it) = self.items.get(idx)
            && new_name != it.label
            && let Some(path) = &it.path
        {
            Some((path.clone(), String::from(new_name)))
        } else {
            None
        };
        self.rename_buf.clear();
        (self.items.get(idx).map(|it| it.rect), req)
    }

    /// Handles a primary mouse press on the desktop background.
    /// Returns `(damaged_rects, command_to_launch_on_double_click)`.
    pub fn press(&mut self, now: u64, p: Point) -> (Vec<Rect>, Option<String>) {
        let mut dirty = Vec::new();
        let hit = self.hit(p);
        let prev = self.selected;

        if let Some(i) = hit {
            let slop = self.px(DOUBLE_CLICK_DIST) as i64;
            let double = self.last_click.is_some_and(|(t, q, idx)| {
                idx == i
                    && now.saturating_sub(t) <= DOUBLE_CLICK_MS
                    && {
                        let dx = (p.x - q.x) as i64;
                        let dy = (p.y - q.y) as i64;
                        dx * dx + dy * dy <= slop * slop
                    }
            });
            if double {
                self.last_click = None;
                return (dirty, Some(self.items[i].command.clone()));
            }
            self.last_click = Some((now, p, i));
            self.selected = Some(i);
            if prev != Some(i) {
                if let Some(old) = prev.and_then(|k| self.items.get(k)) {
                    dirty.push(old.rect);
                }
                dirty.push(self.items[i].rect);
            }
        } else {
            self.last_click = None;
            if let Some(old) = self.selected.take().and_then(|k| self.items.get(k)) {
                dirty.push(old.rect);
            }
        }
        (dirty, None)
    }

    fn draw_icon_at(
        &self,
        c: &mut Canvas<'_>,
        it: &DesktopIcon,
        rect: Rect,
        selected: bool,
        drop_target: bool,
        renaming: bool,
        look: &Look,
        g: &mut GlyphCache,
        icons: &mut IconCache,
    ) {
        let icon_sz = look.px(32);
        let fg = Color::rgb(255, 255, 255);
        let st_fg = TextStyle::new(look.ui.fonts.ui, look.pxf(12.0), fg);
        let st_shadow = TextStyle::new(look.ui.fonts.ui, look.pxf(12.0), Color::rgba(0, 0, 0, 190));

        if drop_target {
            c.fill_rounded_rect(rect, look.ui.radius, look.ui.colors.accent_soft);
            c.stroke_rounded_rect(rect, look.ui.radius, 1.5, look.ui.colors.accent);
        } else if selected {
            c.fill_rounded_rect(rect, look.ui.radius, look.ui.colors.accent_soft);
            c.stroke_rounded_rect(rect, look.ui.radius, 1.0, look.ui.colors.accent);
        }

        let icon_r = Rect::new(rect.x, rect.y + look.px(10), rect.w, look.px(42));
        icons.draw_centered(c, it.icon, icon_r, icon_sz, fg);
        if it.badge {
            let dot_sz = look.px(8);
            let dot_r = Rect::new(
                rect.x + rect.w / 2 + look.px(10),
                rect.y + look.px(12),
                dot_sz,
                dot_sz,
            );
            c.fill_rounded_rect(dot_r, dot_sz as f32 / 2.0, look.ui.colors.accent);
        }

        let max_w = (rect.w - look.px(10)) as f32;
        let ty = rect.y + look.px(68);
        if renaming {
            let box_r = Rect::new(
                rect.x + look.px(3),
                rect.y + look.px(54),
                rect.w - look.px(6),
                look.px(22),
            );
            c.fill_rounded_rect(box_r, look.pxf(5.0), look.popup_bg);
            c.stroke_rounded_rect(box_r, look.pxf(5.0), 1.0, look.ui.colors.accent);
            let st_edit = TextStyle::new(look.ui.fonts.ui, look.pxf(12.0), look.ui.colors.text);
            let tw = measure(&st_edit, &self.rename_buf).min((box_r.w - look.px(8)) as f32);
            let tx = box_r.x + look.px(4);
            draw_text_elided(
                c,
                g,
                &st_edit,
                Point::new(tx, box_r.y + look.px(15)),
                &self.rename_buf,
                (box_r.w - look.px(8)) as f32,
            );
            let cx = (tx + tw as i32 + 1).min(box_r.right() - look.px(4));
            c.fill_rect(
                Rect::new(cx, box_r.y + look.px(4), 1, box_r.h - look.px(8)),
                look.ui.colors.accent,
            );
            return;
        }

        let tw = measure(&st_fg, &it.label).min(max_w);
        let tx = rect.x + (rect.w - tw as i32) / 2;
        if !selected && !drop_target {
            let pill_w = (tw as i32 + look.px(10)).min(rect.w - look.px(4));
            let pill_x = rect.x + (rect.w - pill_w) / 2;
            let pill = Rect::new(pill_x, ty - look.px(13), pill_w, look.px(18));
            c.fill_rounded_rect(pill, look.pxf(5.0), Color::rgba(10, 14, 22, 165));
        }
        draw_text_elided(c, g, &st_shadow, Point::new(tx, ty + 1), &it.label, max_w);
        draw_text_elided(c, g, &st_fg, Point::new(tx, ty), &it.label, max_w);
    }

    pub fn render(
        &self,
        c: &mut Canvas<'_>,
        clip: Rect,
        look: &Look,
        g: &mut GlyphCache,
        icons: &mut IconCache,
    ) {
        let drop_f = self.drag.and_then(|d| d.drop_folder);
        for (i, it) in self.items.iter().enumerate() {
            if !it.rect.intersects(&clip) {
                continue;
            }
            self.draw_icon_at(
                c,
                it,
                it.rect,
                self.selected == Some(i),
                drop_f == Some(i),
                self.renaming == Some(i),
                look,
                g,
                icons,
            );
        }
        if let Some(d) = self.drag
            && let Some(it) = self.items.get(d.idx)
        {
            let ghost = self.drag_rect(d.cursor);
            if ghost.intersects(&clip) {
                c.fill_rounded_rect(ghost, look.ui.radius, Color::rgba(20, 26, 38, 120));
                c.stroke_rounded_rect(ghost, look.ui.radius, 1.0, look.ui.colors.accent);
                self.draw_icon_at(c, it, ghost, false, false, false, look, g, icons);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DesktopMenuAction {
    Open(usize),
    Rename(usize),
    Delete(usize),
    EmptyTrash,
    NewFolder,
    Paste,
    Terminal,
    Refresh,
    Settings,
}

pub(crate) struct DesktopMenu {
    pub open: bool,
    pub rect: Rect,
    pub hover: Option<usize>,
    pub items: Vec<Option<DesktopMenuAction>>,
    pub cache: Surface<'static>,
    pub dirty: bool,
    pub s: Scale,
}

impl DesktopMenu {
    pub fn new() -> Self {
        Self {
            open: false,
            rect: Rect::EMPTY,
            hover: None,
            items: Vec::new(),
            cache: Surface::new(0, 0),
            dirty: true,
            s: Scale::ONE,
        }
    }

    fn rows(&self) -> impl Iterator<Item = (usize, Option<DesktopMenuAction>, Rect)> + '_ {
        let pad = self.s.px(DM_PAD);
        let w = self.s.px(DM_W) - 2 * pad;
        let mut y = pad;
        self.items.iter().enumerate().map(move |(i, act)| {
            let h = self.s.px(if act.is_some() { DM_ROW } else { DM_SEP });
            let r = Rect::new(pad, y, w, h);
            y += h;
            (i, *act, r)
        })
    }

    pub fn size(&self) -> Size {
        let h: i32 = self.rows().map(|(_, _, r)| r.h).sum();
        Size::new(self.s.px(DM_W), h + 2 * self.s.px(DM_PAD))
    }

    pub fn open_at(
        &mut self,
        p: Point,
        target: Option<(usize, DesktopItemKind, bool)>,
        can_paste: bool,
        work_area: Rect,
        scale: Scale,
    ) {
        self.s = scale;
        self.items.clear();
        if let Some((idx, kind, has_badge)) = target {
            self.items.push(Some(DesktopMenuAction::Open(idx)));
            match kind {
                DesktopItemKind::Trash => {
                    if has_badge {
                        self.items.push(None);
                        self.items.push(Some(DesktopMenuAction::EmptyTrash));
                    } else {
                        self.items.push(Some(DesktopMenuAction::Refresh));
                    }
                }
                DesktopItemKind::ThisPc => {
                    self.items.push(Some(DesktopMenuAction::Refresh));
                }
                DesktopItemKind::Folder | DesktopItemKind::File | DesktopItemKind::Link => {
                    self.items.push(Some(DesktopMenuAction::Rename(idx)));
                    self.items.push(None);
                    self.items.push(Some(DesktopMenuAction::Delete(idx)));
                }
            }
        } else {
            self.items.push(Some(DesktopMenuAction::NewFolder));
            if can_paste {
                self.items.push(Some(DesktopMenuAction::Paste));
            }
            self.items.push(Some(DesktopMenuAction::Terminal));
            self.items.push(None);
            self.items.push(Some(DesktopMenuAction::Refresh));
            self.items.push(Some(DesktopMenuAction::Settings));
        }

        let sz = self.size();
        let m = scale.px(4);
        let max_x = (work_area.right() - sz.w - m).max(work_area.x + m);
        let max_y = (work_area.bottom() - sz.h - m).max(work_area.y + m);
        let x = if p.x + sz.w <= work_area.right() - m {
            p.x.max(work_area.x + m)
        } else {
            (p.x - sz.w).clamp(work_area.x + m, max_x)
        };
        let y = if p.y + sz.h <= work_area.bottom() - m {
            p.y.max(work_area.y + m)
        } else {
            (p.y - sz.h).clamp(work_area.y + m, max_y)
        };
        self.rect = Rect::new(x, y, sz.w, sz.h);
        self.hover = None;
        self.open = true;
        self.dirty = true;
    }

    pub fn hit(&self, p: Point) -> Option<Option<usize>> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        Some(
            self.rows()
                .find(|(_, a, r)| a.is_some() && r.contains(l))
                .map(|(i, _, _)| i),
        )
    }

    pub fn action(&self, i: usize) -> Option<DesktopMenuAction> {
        self.items.get(i).copied().flatten()
    }
}

pub(crate) fn render_desktop_menu(
    m: &mut DesktopMenu,
    look: &Look,
    g: &mut GlyphCache,
    icons: &mut IconCache,
) {
    m.dirty = false;
    let size = m.rect.size();
    if m.cache.size() != size {
        m.cache = Surface::new(size.w, size.h);
    }
    let colors = look.ui.colors;
    let hover = m.hover;
    let rows: Vec<(usize, Option<DesktopMenuAction>, Rect)> = m.rows().collect();
    let mut c = m.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let lw = look.line;
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(14.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(14.0), lw as f32, look.popup_border);

    for (i, act, r) in rows {
        let Some(act) = act else {
            c.fill_rect(
                Rect::new(r.x + px(8), r.y + (r.h - lw + 1) / 2, r.w - px(16), lw),
                look.border,
            );
            continue;
        };
        if hover == Some(i) {
            c.fill_rounded_rect(r, pxf(9.0), look.btn_hover);
        }
        let (icon, label, danger) = match act {
            DesktopMenuAction::Open(_) => (Icon::Folder, tr("Open"), false),
            DesktopMenuAction::Rename(_) => (Icon::Edit, tr("Rename"), false),
            DesktopMenuAction::Delete(_) => (Icon::Trash, tr("Delete"), true),
            DesktopMenuAction::EmptyTrash => (Icon::Trash, tr("Empty trash"), true),
            DesktopMenuAction::NewFolder => (Icon::Plus, tr("New folder"), false),
            DesktopMenuAction::Paste => (Icon::Copy, tr("Paste"), false),
            DesktopMenuAction::Terminal => (Icon::Terminal, tr("Terminal"), false),
            DesktopMenuAction::Refresh => (Icon::Refresh, tr("Refresh"), false),
            DesktopMenuAction::Settings => (Icon::Settings, tr("Settings"), false),
        };
        let fg = if danger { colors.danger } else { colors.text };
        let ir = Rect::new(r.x + px(10), r.y, px(18), r.h);
        icons.draw_centered(
            &mut c,
            icon,
            ir,
            px(18),
            if danger { colors.danger } else { colors.text_dim },
        );
        let s = TextStyle::new(look.ui.fonts.ui, look.pxf(14.0), fg);
        let lm = s.line_metrics();
        let by = r.y + ((r.h as f32 + lm.ascent - lm.descent) / 2.0) as i32;
        draw_text(&mut c, g, &s, Point::new(r.x + px(40), by), label);
    }
}

/// Pending destructive desktop action awaiting user confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopConfirmAction {
    DeletePermanent { path: String, name: String },
    EmptyTrash,
}

pub struct DesktopConfirm {
    pub open: bool,
    pub dirty: bool,
    pub rect: Rect,
    pub cache: Surface<'static>,
    pub action: Option<DesktopConfirmAction>,
    /// `Some(false)` = Cancel, `Some(true)` = Confirm.
    pub hover: Option<bool>,
    /// `false` = Cancel (safe default), `true` = Confirm.
    pub focus_confirm: bool,
    scale: i32,
}

impl DesktopConfirm {
    pub fn new() -> Self {
        Self {
            open: false,
            dirty: false,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
            action: None,
            hover: None,
            focus_confirm: false,
            scale: 100,
        }
    }

    fn px(&self, v: i32) -> i32 {
        (v * self.scale.max(100) + 50) / 100
    }

    pub fn open_for(&mut self, action: DesktopConfirmAction, work_area: Rect, scale: Scale) {
        self.scale = (scale.percent() as i32).max(100);
        let w = self.px(390).min((work_area.w - self.px(32)).max(self.px(240)));
        let h = self.px(164);
        let x = work_area.x + (work_area.w - w) / 2;
        let y = work_area.y + (work_area.h - h) / 2;
        self.rect = Rect::new(x, y, w, h);
        self.action = Some(action);
        self.hover = None;
        self.focus_confirm = false;
        self.open = true;
        self.dirty = true;
    }

    fn buttons(&self) -> (Rect, Rect) {
        let pad = self.px(20);
        let bh = self.px(34);
        let bw = self.px(110);
        let gap = self.px(10);
        let by = self.rect.h - pad - bh;
        let confirm = Rect::new(self.rect.w - pad - bw, by, bw, bh);
        let cancel = Rect::new(confirm.x - gap - bw, by, bw, bh);
        (cancel, confirm)
    }

    /// `None` outside dialog, `Some(None)` inside dialog, `Some(Some(false))` Cancel, `Some(Some(true))` Confirm.
    pub fn hit(&self, p: Point) -> Option<Option<bool>> {
        if !self.open || !self.rect.contains(p) {
            return None;
        }
        let l = Point::new(p.x - self.rect.x, p.y - self.rect.y);
        let (cancel, confirm) = self.buttons();
        if cancel.contains(l) {
            Some(Some(false))
        } else if confirm.contains(l) {
            Some(Some(true))
        } else {
            Some(None)
        }
    }
}

pub(crate) fn render_desktop_confirm(
    dlg: &mut DesktopConfirm,
    look: &Look,
    g: &mut GlyphCache,
    icons: &mut IconCache,
) {
    dlg.dirty = false;
    let size = dlg.rect.size();
    if dlg.cache.size() != size {
        dlg.cache = Surface::new(size.w, size.h);
    }
    let Some(act) = dlg.action.clone() else {
        return;
    };
    let (cancel_r, confirm_r) = dlg.buttons();
    let hover = dlg.hover;
    let focus_confirm = dlg.focus_confirm;
    let colors = look.ui.colors;
    let (px, pxf) = (|v: i32| look.px(v), |v: f32| look.pxf(v));
    let lw = look.line;
    let mut c = dlg.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, pxf(16.0), look.popup_bg);
    c.stroke_rounded_rect(full, pxf(16.0), lw as f32, look.popup_border);

    let (title, body, confirm_label) = match &act {
        DesktopConfirmAction::DeletePermanent { name, .. } => (
            tr("Delete permanently?"),
            tr_fmt("Delete \"{0}\" permanently? This cannot be undone.", &[name.as_str()]),
            tr("Delete"),
        ),
        DesktopConfirmAction::EmptyTrash => (
            tr("Empty trash?"),
            String::from(tr("Permanently delete all items in the Trash? This cannot be undone.")),
            tr("Empty trash"),
        ),
    };

    let pad = px(20);
    let ir = Rect::new(pad, pad, px(24), px(24));
    icons.draw_centered(&mut c, Icon::Trash, ir, px(22), colors.danger);

    let ts = TextStyle::new(look.ui.fonts.ui, pxf(16.0), colors.text);
    let tlm = ts.line_metrics();
    draw_text(&mut c, g, &ts, Point::new(pad + px(34), pad + tlm.ascent as i32 + px(2)), title);

    let bs = TextStyle::new(look.ui.fonts.ui, pxf(13.5), colors.text_dim);
    let blm = bs.line_metrics();
    let max_bw = size.w - pad * 2;
    let mut y = pad + px(42) + blm.ascent as i32;
    // Simple 2-line word wrap so long filenames remain readable.
    let mut line = String::new();
    let mut lines_drawn = 0;
    for word in body.split_whitespace() {
        let cand = if line.is_empty() {
            String::from(word)
        } else {
            alloc::format!("{line} {word}")
        };
        if measure(&bs, &cand) > max_bw as f32 && !line.is_empty() && lines_drawn == 0 {
            draw_text(&mut c, g, &bs, Point::new(pad, y), &line);
            y += (blm.ascent - blm.descent + pxf(5.0)) as i32;
            line = String::from(word);
            lines_drawn += 1;
        } else {
            line = cand;
        }
    }
    if !line.is_empty() {
        draw_text_elided(&mut c, g, &bs, Point::new(pad, y), &line, max_bw as f32);
    }

    let cancel_bg = if hover == Some(false) { look.btn_hover } else { colors.surface };
    c.fill_rounded_rect(cancel_r, pxf(9.0), cancel_bg);
    if !focus_confirm {
        c.stroke_rounded_rect(cancel_r, pxf(9.0), (lw * 2).max(2) as f32, colors.accent);
    } else {
        c.stroke_rounded_rect(cancel_r, pxf(9.0), lw as f32, look.border);
    }
    let cs = TextStyle::new(look.ui.fonts.ui, pxf(13.5), colors.text);
    let clm = cs.line_metrics();
    let cw = measure(&cs, tr("Cancel")) as i32;
    draw_text(
        &mut c,
        g,
        &cs,
        Point::new(
            cancel_r.x + (cancel_r.w - cw) / 2,
            cancel_r.y + ((cancel_r.h as f32 + clm.ascent - clm.descent) / 2.0) as i32,
        ),
        tr("Cancel"),
    );

    let confirm_bg = if hover == Some(true) {
        colors.danger.lerp(Color::WHITE, 28)
    } else {
        colors.danger
    };
    c.fill_rounded_rect(confirm_r, pxf(9.0), confirm_bg);
    if focus_confirm {
        c.stroke_rounded_rect(confirm_r, pxf(9.0), (lw * 2).max(2) as f32, colors.text);
    }
    let ds = TextStyle::new(look.ui.fonts.ui, pxf(13.5), Color::WHITE);
    let dlm = ds.line_metrics();
    let dw = measure(&ds, confirm_label) as i32;
    draw_text(
        &mut c,
        g,
        &ds,
        Point::new(
            confirm_r.x + (confirm_r.w - dw) / 2,
            confirm_r.y + ((confirm_r.h as f32 + dlm.ascent - dlm.descent) / 2.0) as i32,
        ),
        confirm_label,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_dialog_defaults_to_cancel_and_hits_buttons() {
        let mut dlg = DesktopConfirm::new();
        let wa = Rect::new(0, 0, 1280, 750);
        dlg.open_for(
            DesktopConfirmAction::DeletePermanent {
                path: String::from("/Data/Users/Max/Desktop/secret.txt"),
                name: String::from("secret.txt"),
            },
            wa,
            Scale::new(100).unwrap(),
        );
        assert!(dlg.open);
        assert!(!dlg.focus_confirm, "Cancel must be the safe default");
        let (cancel, confirm) = dlg.buttons();
        let cancel_pt = Point::new(dlg.rect.x + cancel.x + 5, dlg.rect.y + cancel.y + 5);
        let confirm_pt = Point::new(dlg.rect.x + confirm.x + 5, dlg.rect.y + confirm.y + 5);
        let outside_pt = Point::new(0, 0);
        assert_eq!(dlg.hit(cancel_pt), Some(Some(false)));
        assert_eq!(dlg.hit(confirm_pt), Some(Some(true)));
        assert_eq!(dlg.hit(outside_pt), None);
    }
}

//! Desktop icons grid, drag-and-drop, inline rename, and right-click context menu.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use maxos_gfx::{draw_text, draw_text_elided, measure, Canvas, Color, GlyphCache, Point, Rect, Size, Surface, TextStyle};
use maxos_i18n::{tr, tr_fmt};
use maxos_ui::{ColorIcons, Icon, IconCache, Scale};

use crate::look::Look;

const COLOR_ICON: i32 = 48;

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
    /// Virtual user documents/home folder entry.
    UserFolder,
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
    pub selected_set: Vec<usize>,
    pub marquee: Option<(Point, Point)>,
    pub drag: Option<DesktopDrag>,
    pub renaming: Option<usize>,
    pub rename_buf: String,
    pub rename_cursor: usize,
    pub rename_sel_all: bool,
    last_click: Option<(u64, Point, usize)>,
    /// `0`: Small, `1`: Medium (default), `2`: Large.
    icon_size_mode: u8,
    work_area: Rect,
    scale: i32,
    color: RefCell<ColorIcons>,
}

fn marquee_rect(a: Point, b: Point) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let w = (a.x - b.x).abs().max(1);
    let h = (a.y - b.y).abs().max(1);
    Rect::new(x, y, w, h)
}

impl DesktopIcons {
    pub fn new() -> Self {
        Self {
            icon_size_mode: 1,
            ..Self::default()
        }
    }

    pub fn set_items(
        &mut self,
        entries: Vec<DesktopEntry>,
        work_area: Rect,
        scale: i32,
    ) -> Vec<Rect> {
        let mut dirty: Vec<Rect> = self.items.iter().map(|i| i.rect).collect();
        let prev_primary_id = self.selected.and_then(|i| self.items.get(i)).map(|it| it.id.clone());
        let prev_selected_ids: Vec<String> = self
            .selected_set
            .iter()
            .filter_map(|&i| self.items.get(i))
            .map(|it| it.id.clone())
            .collect();
        let prev_renaming_id = self.renaming.and_then(|i| self.items.get(i)).map(|it| it.id.clone());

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
        self.last_click = None;
        self.drag = None;
        self.marquee = None;
        self.layout();

        self.selected_set = prev_selected_ids
            .iter()
            .filter_map(|id| self.items.iter().position(|it| &it.id == id))
            .collect();
        self.selected = prev_primary_id
            .and_then(|id| self.items.iter().position(|it| it.id == id))
            .or_else(|| self.selected_set.first().copied());
        if let Some(p) = self.selected
            && !self.selected_set.contains(&p)
        {
            self.selected_set.push(p);
        }
        self.renaming = prev_renaming_id.and_then(|id| self.items.iter().position(|it| it.id == id));
        if self.renaming.is_none() {
            self.rename_buf.clear();
            self.rename_cursor = 0;
            self.rename_sel_all = false;
        } else {
            self.rename_cursor = self.rename_cursor.min(self.rename_buf.len());
        }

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

    pub fn set_icon_size_mode(&mut self, mode: u8) {
        let m = mode.min(2);
        if self.icon_size_mode != m {
            self.icon_size_mode = m;
            self.layout();
        }
    }

    fn icon_metrics(&self) -> (i32, i32, i32, i32, i32, i32) {
        match self.icon_size_mode {
            0 => (76, 80, 38, 28, 56, 44),
            2 => (104, 108, 60, 44, 82, 68),
            _ => (88, 92, COLOR_ICON, 32, 68, 54),
        }
    }

    fn grid_metrics(&self) -> (i32, i32, i32, i32, i32, i32) {
        let (lw, lh, _, _, _, _) = self.icon_metrics();
        let pad = self.px(16);
        let cell_w = self.px(lw);
        let cell_h = self.px(lh);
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
                    // Clamp overflow inside the visible work area so icons never disappear off-screen.
                    let extra = (i as i32) % total.max(1) as i32;
                    it.cell = Some(((extra / rows).min(cols - 1), (extra % rows).min(rows - 1)));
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

    /// Moves `idx` (or all selected icons if `idx` is part of a multi-selection)
    /// by the delta from `idx`'s current cell to `(col, row)`.
    pub fn move_selection_to_cell(&mut self, anchor_idx: usize, col: i32, row: i32) -> Vec<Rect> {
        if self.selected_set.len() <= 1 || !self.is_selected(anchor_idx) {
            return self.move_to_cell(anchor_idx, col, row);
        }
        let mut dirty = Vec::new();
        let (_, _, _, _, cols, rows) = self.grid_metrics();
        let col = col.clamp(0, cols - 1);
        let row = row.clamp(0, rows - 1);
        let Some((ac, ar)) = self.items.get(anchor_idx).and_then(|it| it.cell) else {
            return dirty;
        };
        let mut dcol = col - ac;
        let mut drow = row - ar;
        if dcol == 0 && drow == 0 {
            return dirty;
        }
        // Clamp delta so every selected icon remains inside the visible grid.
        for &k in &self.selected_set {
            if let Some((c, r)) = self.items.get(k).and_then(|it| it.cell) {
                if c + dcol < 0 {
                    dcol = -c;
                } else if c + dcol >= cols {
                    dcol = cols - 1 - c;
                }
                if r + drow < 0 {
                    drow = -r;
                } else if r + drow >= rows {
                    drow = rows - 1 - r;
                }
            }
        }
        if dcol == 0 && drow == 0 {
            return dirty;
        }
        for it in &self.items {
            dirty.push(it.rect);
        }
        let selected: Vec<usize> = self.selected_set.clone();
        let mut targets = Vec::new();
        for &k in &selected {
            if let Some((c, r)) = self.items.get(k).and_then(|it| it.cell) {
                targets.push((k, (c + dcol, r + drow)));
            }
        }
        // Free any non-selected items sitting on target cells so `layout()` relocates them cleanly.
        for (i, it) in self.items.iter_mut().enumerate() {
            if !selected.contains(&i)
                && let Some(cell) = it.cell
                && targets.iter().any(|(_, tc)| *tc == cell)
            {
                it.cell = None;
            }
        }
        for (k, tc) in targets {
            if let Some(it) = self.items.get_mut(k) {
                it.cell = Some(tc);
            }
        }
        self.layout();
        for it in &self.items {
            dirty.push(it.rect);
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

    pub fn drag_rects(&self, idx: usize, cursor: Point) -> Vec<Rect> {
        let Some(anchor) = self.items.get(idx) else {
            return Vec::new();
        };
        let anchor_ghost = self.drag_rect(cursor);
        let dx = anchor_ghost.x - anchor.rect.x;
        let dy = anchor_ghost.y - anchor.rect.y;
        if self.is_selected(idx) && self.selected_set.len() > 1 {
            self.selected_set
                .iter()
                .filter_map(|&k| self.items.get(k).map(|it| it.rect.translate(dx, dy).outset(2)))
                .collect()
        } else {
            vec![anchor_ghost.outset(2)]
        }
    }

    pub fn is_selected(&self, idx: usize) -> bool {
        self.selected == Some(idx) || self.selected_set.contains(&idx)
    }

    pub fn selected_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (i, it) in self.items.iter().enumerate() {
            if self.is_selected(i)
                && let Some(p) = &it.path
            {
                out.push(p.clone());
            }
        }
        out
    }

    pub fn selected_items_with_paths(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (i, it) in self.items.iter().enumerate() {
            if self.is_selected(i)
                && let Some(p) = &it.path
            {
                out.push((p.clone(), it.label.clone()));
            }
        }
        out
    }

    /// Selects `idx` (if `Some`) and clears any multi-selection, returning damaged rects.
    pub fn select(&mut self, idx: Option<usize>) -> Vec<Rect> {
        let mut dirty = Vec::new();
        for &old in &self.selected_set {
            if Some(old) != idx
                && let Some(it) = self.items.get(old)
            {
                dirty.push(it.rect);
            }
        }
        if let Some(old) = self.selected
            && Some(old) != idx
            && !self.selected_set.contains(&old)
            && let Some(it) = self.items.get(old)
        {
            dirty.push(it.rect);
        }
        let was_selected = idx.is_some_and(|k| self.is_selected(k));
        self.selected = idx;
        self.selected_set.clear();
        if let Some(k) = idx {
            self.selected_set.push(k);
            if !was_selected && let Some(it) = self.items.get(k) {
                dirty.push(it.rect);
            }
        }
        dirty
    }

    pub fn select_all(&mut self) -> Vec<Rect> {
        let mut dirty = Vec::new();
        for i in 0..self.items.len() {
            if !self.is_selected(i) {
                dirty.push(self.items[i].rect);
            }
        }
        self.selected_set = (0..self.items.len()).collect();
        if self.selected.is_none() && !self.items.is_empty() {
            self.selected = Some(0);
        }
        dirty
    }

    pub fn set_marquee(&mut self, start: Point, cur: Point) -> Vec<Rect> {
        let mut dirty = Vec::new();
        if let Some((a, b)) = self.marquee {
            dirty.push(marquee_rect(a, b).outset(2));
        }
        let r = marquee_rect(start, cur);
        dirty.push(r.outset(2));
        self.marquee = Some((start, cur));

        let mut new_sel = Vec::new();
        for (i, it) in self.items.iter().enumerate() {
            if it.rect.intersects(&r) {
                new_sel.push(i);
            }
        }
        for i in 0..self.items.len() {
            let was = self.is_selected(i);
            let now = new_sel.contains(&i);
            if was != now {
                dirty.push(self.items[i].rect);
            }
        }
        self.selected_set = new_sel;
        self.selected = self.selected_set.first().copied();
        dirty
    }

    pub fn clear_marquee(&mut self) -> Vec<Rect> {
        let mut dirty = Vec::new();
        if let Some((a, b)) = self.marquee.take() {
            dirty.push(marquee_rect(a, b).outset(2));
        }
        dirty
    }

    pub fn sort_by_name(&mut self) -> Vec<Rect> {
        let mut dirty: Vec<Rect> = self.items.iter().map(|i| i.rect).collect();
        self.items.sort_by(|a, b| {
            let va = matches!(
                a.kind,
                DesktopItemKind::ThisPc | DesktopItemKind::UserFolder | DesktopItemKind::Trash
            );
            let vb = matches!(
                b.kind,
                DesktopItemKind::ThisPc | DesktopItemKind::UserFolder | DesktopItemKind::Trash
            );
            (!va, a.label.to_lowercase()).cmp(&(!vb, b.label.to_lowercase()))
        });
        for it in &mut self.items {
            it.cell = None;
        }
        self.selected = None;
        self.selected_set.clear();
        self.layout();
        for it in &self.items {
            dirty.push(it.rect);
        }
        dirty
    }

    pub fn sort_by_kind(&mut self) -> Vec<Rect> {
        let mut dirty: Vec<Rect> = self.items.iter().map(|i| i.rect).collect();
        let rank = |k: DesktopItemKind| match k {
            DesktopItemKind::ThisPc => 0u8,
            DesktopItemKind::UserFolder => 1,
            DesktopItemKind::Trash => 2,
            DesktopItemKind::Folder => 3,
            DesktopItemKind::Link => 4,
            DesktopItemKind::File => 5,
        };
        self.items.sort_by(|a, b| {
            (rank(a.kind), a.label.to_lowercase()).cmp(&(rank(b.kind), b.label.to_lowercase()))
        });
        for it in &mut self.items {
            it.cell = None;
        }
        self.selected = None;
        self.selected_set.clear();
        self.layout();
        for it in &self.items {
            dirty.push(it.rect);
        }
        dirty
    }

    pub fn align_to_grid(&mut self) -> Vec<Rect> {
        let mut dirty: Vec<Rect> = self.items.iter().map(|i| i.rect).collect();
        self.layout();
        for it in &self.items {
            dirty.push(it.rect);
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

    pub fn rename_box_rect(&self, idx: usize) -> Option<Rect> {
        let it = self.items.get(idx)?;
        let (_, _, _, _, _, b_y) = self.icon_metrics();
        Some(Rect::new(
            it.rect.x + self.px(3),
            it.rect.y + self.px(b_y),
            it.rect.w - self.px(6),
            self.px(22),
        ))
    }

    pub fn start_rename(&mut self, idx: usize) -> Option<Rect> {
        let it = self.items.get(idx)?;
        if it.path.is_none() {
            return None;
        }
        self.renaming = Some(idx);
        self.rename_buf = it.label.clone();
        self.rename_cursor = self.rename_buf.len();
        self.rename_sel_all = !self.rename_buf.is_empty();
        self.selected = Some(idx);
        self.selected_set.clear();
        self.selected_set.push(idx);
        Some(it.rect)
    }

    pub fn cancel_rename(&mut self) -> Option<Rect> {
        let idx = self.renaming.take()?;
        self.rename_buf.clear();
        self.rename_cursor = 0;
        self.rename_sel_all = false;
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
        self.rename_cursor = 0;
        self.rename_sel_all = false;
        (self.items.get(idx).map(|it| it.rect), req)
    }

    fn clamp_cursor(&self) -> usize {
        let mut c = self.rename_cursor.min(self.rename_buf.len());
        while c > 0 && !self.rename_buf.is_char_boundary(c) {
            c -= 1;
        }
        c
    }

    pub fn rename_insert(&mut self, ch: char) {
        if self.rename_sel_all {
            self.rename_buf.clear();
            self.rename_cursor = 0;
            self.rename_sel_all = false;
        }
        if self.rename_buf.chars().count() >= 64 {
            return;
        }
        let c = self.clamp_cursor();
        self.rename_buf.insert(c, ch);
        self.rename_cursor = c + ch.len_utf8();
    }

    pub fn rename_backspace(&mut self) {
        if self.rename_sel_all {
            self.rename_buf.clear();
            self.rename_cursor = 0;
            self.rename_sel_all = false;
            return;
        }
        let c = self.clamp_cursor();
        if c == 0 {
            return;
        }
        let mut prev = c - 1;
        while prev > 0 && !self.rename_buf.is_char_boundary(prev) {
            prev -= 1;
        }
        self.rename_buf.remove(prev);
        self.rename_cursor = prev;
    }

    pub fn rename_delete(&mut self) {
        if self.rename_sel_all {
            self.rename_buf.clear();
            self.rename_cursor = 0;
            self.rename_sel_all = false;
            return;
        }
        let c = self.clamp_cursor();
        if c < self.rename_buf.len() {
            self.rename_buf.remove(c);
            self.rename_cursor = c;
        }
    }

    pub fn rename_move_left(&mut self) {
        self.rename_sel_all = false;
        let mut c = self.clamp_cursor();
        if c > 0 {
            c -= 1;
            while c > 0 && !self.rename_buf.is_char_boundary(c) {
                c -= 1;
            }
        }
        self.rename_cursor = c;
    }

    pub fn rename_move_right(&mut self) {
        self.rename_sel_all = false;
        let c = self.clamp_cursor();
        if c < self.rename_buf.len() {
            let mut next = c + 1;
            while next < self.rename_buf.len() && !self.rename_buf.is_char_boundary(next) {
                next += 1;
            }
            self.rename_cursor = next;
        }
    }

    pub fn rename_home(&mut self) {
        self.rename_sel_all = false;
        self.rename_cursor = 0;
    }

    pub fn rename_end(&mut self) {
        self.rename_sel_all = false;
        self.rename_cursor = self.rename_buf.len();
    }

    pub fn rename_select_all(&mut self) {
        self.rename_sel_all = !self.rename_buf.is_empty();
        self.rename_cursor = self.rename_buf.len();
    }

    /// Handles a primary mouse press on the desktop background.
    /// Returns `(damaged_rects, command_to_launch_on_double_click)`.
    pub fn press_with_mods(
        &mut self,
        now: u64,
        p: Point,
        ctrl: bool,
        shift: bool,
    ) -> (Vec<Rect>, Option<String>) {
        let mut dirty = Vec::new();
        let hit = self.hit(p);

        if let Some(i) = hit {
            let slop = self.px(DOUBLE_CLICK_DIST) as i64;
            let double = !ctrl
                && !shift
                && self.last_click.is_some_and(|(t, q, idx)| {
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
            if ctrl {
                if let Some(pos) = self.selected_set.iter().position(|&k| k == i) {
                    self.selected_set.remove(pos);
                    if self.selected == Some(i) {
                        self.selected = self.selected_set.last().copied();
                    }
                } else {
                    self.selected_set.push(i);
                    self.selected = Some(i);
                }
                dirty.push(self.items[i].rect);
            } else if shift && let Some(anchor) = self.selected {
                let (ac, ar) = self.items[anchor].cell.unwrap_or((0, 0));
                let (tc, tr) = self.items[i].cell.unwrap_or((0, 0));
                let (c0, c1) = (ac.min(tc), ac.max(tc));
                let (r0, r1) = (ar.min(tr), ar.max(tr));
                for (k, it) in self.items.iter().enumerate() {
                    let was = self.is_selected(k);
                    let in_box = it
                        .cell
                        .is_some_and(|(c, r)| c >= c0 && c <= c1 && r >= r0 && r <= r1);
                    if was != in_box {
                        dirty.push(it.rect);
                    }
                }
                self.selected_set = self
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, it)| {
                        it.cell
                            .is_some_and(|(c, r)| c >= c0 && c <= c1 && r >= r0 && r <= r1)
                    })
                    .map(|(k, _)| k)
                    .collect();
                if !self.selected_set.contains(&i) {
                    self.selected_set.push(i);
                }
            } else if !(self.is_selected(i) && self.selected_set.len() > 1) {
                dirty.extend(self.select(Some(i)));
            }
            return (dirty, None);
        }

        self.last_click = None;
        dirty.extend(self.select(None));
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
        let (_, _, c_icon, m_icon, l_y, b_y) = self.icon_metrics();
        let icon_sz = look.px(m_icon);
        let fg = Color::rgb(255, 255, 255);
        let label_fg = if (selected || drop_target) && !look.dark {
            look.ui.colors.text
        } else {
            fg
        };
        let st_fg = TextStyle::new(look.ui.fonts.ui, look.pxf(12.0), label_fg);
        let st_shadow = TextStyle::new(look.ui.fonts.ui, look.pxf(12.0), Color::rgba(0, 0, 0, 190));

        if drop_target {
            c.fill_rounded_rect(rect, look.ui.radius, look.ui.colors.accent_soft);
            c.stroke_rounded_rect(rect, look.ui.radius, 1.5, look.ui.colors.accent);
        } else if selected {
            c.fill_rounded_rect(rect, look.ui.radius, look.ui.colors.accent_soft);
            c.stroke_rounded_rect(rect, look.ui.radius, 1.0, look.ui.colors.accent);
        }

        let csz = look.px(c_icon);
        let color_r = Rect::new(rect.x, rect.y + look.px(5), rect.w, csz);
        let full_trash = it.badge && it.kind == DesktopItemKind::Trash;
        let colored = self.color.borrow_mut().draw_centered(c, it.icon, full_trash, color_r, csz);
        if !colored {
            let icon_r = Rect::new(rect.x, rect.y + look.px(10), rect.w, look.px(c_icon - 6));
            icons.draw_centered(c, it.icon, icon_r, icon_sz, fg);
        }
        if it.badge {
            let dot_sz = look.px(8);
            let (dx, dy) = if colored { (look.px(16), look.px(6)) } else { (look.px(10), look.px(12)) };
            let dot_r = Rect::new(rect.x + rect.w / 2 + dx, rect.y + dy, dot_sz, dot_sz);
            c.fill_rounded_rect(dot_r, dot_sz as f32 / 2.0, look.ui.colors.accent);
        }

        let max_w = (rect.w - look.px(10)) as f32;
        let ty = rect.y + look.px(l_y);
        if renaming {
            let box_r = Rect::new(
                rect.x + look.px(3),
                rect.y + look.px(b_y),
                rect.w - look.px(6),
                look.px(22),
            );
            c.fill_rounded_rect(box_r, look.pxf(5.0), look.popup_bg);
            c.stroke_rounded_rect(box_r, look.pxf(5.0), 1.0, look.ui.colors.accent);
            let st_edit = TextStyle::new(look.ui.fonts.ui, look.pxf(12.0), look.ui.colors.text);
            let cur = self.clamp_cursor();
            let cw = measure(&st_edit, &self.rename_buf[..cur]);
            let total_w = measure(&st_edit, &self.rename_buf);
            let avail = (box_r.w - look.px(8)).max(1) as f32;
            let scroll = (cw - avail + 2.0).max(0.0);
            let tx = box_r.x + look.px(4) - scroll as i32;
            let inner = box_r.inset(look.px(3), look.px(2));
            let saved = c.clip();
            c.intersect_clip(inner);
            if self.rename_sel_all && !self.rename_buf.is_empty() {
                let sel_r = Rect::new(
                    tx,
                    box_r.y + look.px(3),
                    (total_w as i32 + 1).max(1),
                    box_r.h - look.px(6),
                );
                c.fill_rect(sel_r, look.ui.colors.accent_soft);
            }
            draw_text(
                c,
                g,
                &st_edit,
                Point::new(tx, box_r.y + look.px(15)),
                &self.rename_buf,
            );
            let cx = (tx + cw as i32 + 1).clamp(inner.x, inner.right() - 1);
            c.fill_rect(
                Rect::new(cx, box_r.y + look.px(4), 1, box_r.h - look.px(8)),
                look.ui.colors.accent,
            );
            c.set_clip(saved);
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
        if label_fg == fg {
            draw_text_elided(c, g, &st_shadow, Point::new(tx, ty + 1), &it.label, max_w);
        }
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
                self.is_selected(i),
                drop_f == Some(i),
                self.renaming == Some(i),
                look,
                g,
                icons,
            );
        }
        if let Some((a, b)) = self.marquee {
            let mr = marquee_rect(a, b);
            if mr.intersects(&clip) {
                c.fill_rect(mr, look.ui.colors.accent_soft);
                c.stroke_rounded_rect(mr, 2.0, 1.0, look.ui.colors.accent);
            }
        }
        if let Some(d) = self.drag
            && let Some(anchor) = self.items.get(d.idx)
        {
            let anchor_ghost = self.drag_rect(d.cursor);
            let dx = anchor_ghost.x - anchor.rect.x;
            let dy = anchor_ghost.y - anchor.rect.y;
            let indices: Vec<usize> = if self.is_selected(d.idx) && self.selected_set.len() > 1 {
                self.selected_set.clone()
            } else {
                vec![d.idx]
            };
            for k in indices {
                if let Some(it) = self.items.get(k) {
                    let ghost = it.rect.translate(dx, dy);
                    if ghost.intersects(&clip) {
                        c.fill_rounded_rect(ghost, look.ui.radius, Color::rgba(20, 26, 38, 120));
                        c.stroke_rounded_rect(ghost, look.ui.radius, 1.0, look.ui.colors.accent);
                        self.draw_icon_at(c, it, ghost, false, false, false, look, g, icons);
                    }
                }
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
    SortByName,
    SortByKind,
    AlignToGrid,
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
                DesktopItemKind::ThisPc | DesktopItemKind::UserFolder => {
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
            self.items.push(None);
            self.items.push(Some(DesktopMenuAction::SortByName));
            self.items.push(Some(DesktopMenuAction::SortByKind));
            self.items.push(Some(DesktopMenuAction::AlignToGrid));
            self.items.push(None);
            self.items.push(Some(DesktopMenuAction::Terminal));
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
            DesktopMenuAction::SortByName => (Icon::FileText, tr("Sort by name"), false),
            DesktopMenuAction::SortByKind => (Icon::Grid, tr("Sort by type"), false),
            DesktopMenuAction::AlignToGrid => (Icon::Grid, tr("Align to grid"), false),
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
    DeletePermanent { paths: Vec<String>, label: String },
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
        let bh = self.px(32);
        let bw = self.px(110);
        let gap = self.px(8);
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
    let card_r = look.ui.radius_large;
    let btn_r = look.ui.radius;
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, card_r, colors.surface);
    c.stroke_rounded_rect(full, card_r, lw as f32, look.popup_border);

    let (title, body, confirm_label) = match &act {
        DesktopConfirmAction::DeletePermanent { paths, label } => {
            let body = if paths.len() <= 1 {
                tr_fmt("Delete \"{0}\" permanently? This cannot be undone.", &[label.as_str()])
            } else {
                tr_fmt("Delete {0} items permanently? This cannot be undone.", &[alloc::format!("{}", paths.len()).as_str()])
            };
            (tr("Delete permanently?"), body, tr("Delete"))
        }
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

    let cancel_bg = if hover == Some(false) { colors.control_hover } else { colors.control };
    c.fill_rounded_rect(cancel_r, btn_r, cancel_bg);
    c.stroke_rounded_rect(cancel_r, btn_r, lw as f32, colors.border);
    if !focus_confirm {
        let ring = cancel_r.outset(lw + px(1));
        c.stroke_rounded_rect(ring, btn_r + (lw + px(1)) as f32, px(2) as f32, colors.accent);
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
        colors.danger_hover
    } else {
        colors.danger
    };
    c.fill_rounded_rect(confirm_r, btn_r, confirm_bg);
    if focus_confirm {
        let ring = confirm_r.outset(lw + px(1));
        c.stroke_rounded_rect(ring, btn_r + (lw + px(1)) as f32, px(2) as f32, colors.accent);
    }
    let ds = TextStyle::new(look.ui.fonts.ui, pxf(13.5), colors.on_danger);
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
                paths: alloc::vec![String::from("/Data/Users/Max/Desktop/secret.txt")],
                label: String::from("secret.txt"),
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

    fn make_entry(id: &str, kind: DesktopItemKind) -> DesktopEntry {
        DesktopEntry {
            id: String::from(id),
            label: String::from(id),
            icon: Icon::FileText,
            command: String::from("/Apps/editor"),
            path: if matches!(kind, DesktopItemKind::ThisPc | DesktopItemKind::Trash) {
                None
            } else {
                Some(alloc::format!("/Data/Users/Max/Desktop/{id}"))
            },
            kind,
            cell: None,
            badge: false,
        }
    }

    #[test]
    fn set_items_preserves_selection_and_rename() {
        let mut d = DesktopIcons::new();
        let wa = Rect::new(0, 0, 1280, 750);
        d.set_items(
            vec![
                make_entry("a.txt", DesktopItemKind::File),
                make_entry("b.txt", DesktopItemKind::File),
                make_entry("c.txt", DesktopItemKind::File),
            ],
            wa,
            100,
        );
        d.select(Some(1));
        d.start_rename(1);
        d.rename_buf = String::from("b_new.txt");

        // Reload with an extra item before b.txt: selection & rename must follow "b.txt" to index 2.
        d.set_items(
            vec![
                make_entry("0.txt", DesktopItemKind::File),
                make_entry("a.txt", DesktopItemKind::File),
                make_entry("b.txt", DesktopItemKind::File),
                make_entry("c.txt", DesktopItemKind::File),
            ],
            wa,
            100,
        );
        assert_eq!(d.selected, Some(2));
        assert!(d.is_selected(2));
        assert_eq!(d.renaming, Some(2));
        assert_eq!(d.rename_buf, "b_new.txt");
    }

    #[test]
    fn multi_select_ctrl_and_marquee_and_sort() {
        let mut d = DesktopIcons::new();
        let wa = Rect::new(0, 0, 1280, 750);
        d.set_items(
            vec![
                make_entry("zeta.txt", DesktopItemKind::File),
                make_entry("docs", DesktopItemKind::Folder),
                make_entry("alpha.txt", DesktopItemKind::File),
            ],
            wa,
            100,
        );
        let r0 = d.items[0].rect;
        let r2 = d.items[2].rect;
        let p0 = Point::new(r0.x + r0.w / 2, r0.y + r0.h / 2);
        let p2 = Point::new(r2.x + r2.w / 2, r2.y + r2.h / 2);
        d.press_with_mods(10, p0, false, false);
        d.press_with_mods(20, p2, true, false);
        assert!(d.is_selected(0));
        assert!(!d.is_selected(1));
        assert!(d.is_selected(2));

        // Marquee covering all three items.
        let r0 = d.items[0].rect;
        let r2 = d.items[2].rect;
        d.set_marquee(Point::new(r0.x - 2, r0.y - 2), Point::new(r2.right() + 2, r2.bottom() + 2));
        assert_eq!(d.selected_set.len(), 3);
        d.clear_marquee();
        assert!(d.marquee.is_none());

        // Sort by kind puts Folder before File.
        d.sort_by_kind();
        assert_eq!(d.items[0].id, "docs");
        assert_eq!(d.items[1].id, "alpha.txt");
        assert_eq!(d.items[2].id, "zeta.txt");

        // Multi-drag moves all selected items by the same delta.
        d.select(Some(0));
        d.selected_set = vec![0, 1];
        let c0 = d.items[0].cell.unwrap();
        let c1 = d.items[1].cell.unwrap();
        d.move_selection_to_cell(0, c0.0 + 2, c0.1 + 1);
        assert_eq!(d.items[0].cell, Some((c0.0 + 2, c0.1 + 1)));
        assert_eq!(d.items[1].cell, Some((c1.0 + 2, c1.1 + 1)));
    }

    #[test]
    fn color_icon_does_not_overlap_label_at_any_scale() {
        for pct in [100u16, 125, 150, 175, 200] {
            let s = Scale::new(pct).unwrap();
            let cell_h = s.px(92);
            let icon_bottom = s.px(5) + s.px(COLOR_ICON);
            let pill_top = s.px(68) - s.px(13);
            let pill_bottom = pill_top + s.px(18);
            let rename_top = s.px(54);
            assert!(icon_bottom < pill_top, "scale {pct}: icon_bottom {icon_bottom} >= pill_top {pill_top}");
            assert!(icon_bottom < rename_top, "scale {pct}: icon_bottom {icon_bottom} >= rename_top {rename_top}");
            assert!(pill_bottom <= cell_h, "scale {pct}: pill_bottom {pill_bottom} > cell_h {cell_h}");
        }
    }

    #[test]
    fn desktop_inline_rename_editing_and_cursor() {
        let mut d = DesktopIcons::new();
        let wa = Rect::new(0, 0, 1280, 750);
        d.set_items(
            vec![DesktopEntry {
                id: String::from("nota.txt"),
                label: String::from("nota.txt"),
                icon: Icon::FileText,
                command: String::from("/Apps/editor /Data/nota.txt"),
                path: Some(String::from("/Data/Users/Max/Desktop/nota.txt")),
                kind: DesktopItemKind::File,
                cell: None,
                badge: false,
            }],
            wa,
            100,
        );
        assert!(d.start_rename(0).is_some());
        assert!(d.rename_sel_all);
        assert!(d.rename_box_rect(0).is_some());

        // Typing with select-all replaces the initial text.
        d.rename_insert('a');
        d.rename_insert('b');
        assert_eq!(d.rename_buf, "ab");
        assert!(!d.rename_sel_all);

        // Cursor movement + mid-string insert + delete + backspace + home/end.
        d.rename_move_left();
        d.rename_insert('X');
        assert_eq!(d.rename_buf, "aXb");
        d.rename_home();
        d.rename_delete();
        assert_eq!(d.rename_buf, "Xb");
        d.rename_end();
        d.rename_backspace();
        assert_eq!(d.rename_buf, "X");

        // Ctrl+A selects all, then typing replaces.
        d.rename_select_all();
        assert!(d.rename_sel_all);
        d.rename_insert('Z');
        assert_eq!(d.rename_buf, "Z");

        let (_, req) = d.commit_rename();
        assert_eq!(
            req,
            Some((
                String::from("/Data/Users/Max/Desktop/nota.txt"),
                String::from("Z"),
            ))
        );
    }
}

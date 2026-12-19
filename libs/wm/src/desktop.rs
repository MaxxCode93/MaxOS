//! Desktop icons grid and right-click context menu on the wallpaper (behind windows).

use alloc::string::String;
use alloc::vec::Vec;

use maxos_gfx::{draw_text, draw_text_elided, measure, Canvas, Color, GlyphCache, Point, Rect, Size, Surface, TextStyle};
use maxos_i18n::tr;
use maxos_ui::{Icon, IconCache, Scale};

use crate::look::Look;

const DOUBLE_CLICK_MS: u64 = 400;
const DOUBLE_CLICK_DIST: i32 = 6;

const DM_W: i32 = 200;
const DM_ROW: i32 = 34;
const DM_SEP: i32 = 9;
const DM_PAD: i32 = 6;

#[derive(Clone, Debug)]
pub struct DesktopIcon {
    pub label: String,
    pub icon: Icon,
    pub command: String,
    pub path: Option<String>,
    pub rect: Rect,
}

#[derive(Default)]
pub struct DesktopIcons {
    pub items: Vec<DesktopIcon>,
    pub selected: Option<usize>,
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
        entries: Vec<(String, Icon, String, Option<String>)>,
        work_area: Rect,
        scale: i32,
    ) -> Vec<Rect> {
        let mut dirty: Vec<Rect> = self.items.iter().map(|i| i.rect).collect();
        self.work_area = work_area;
        self.scale = scale.max(100);
        self.items = entries
            .into_iter()
            .map(|(label, icon, command, path)| DesktopIcon {
                label,
                icon,
                command,
                path,
                rect: Rect::EMPTY,
            })
            .collect();
        self.selected = None;
        self.last_click = None;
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

    fn layout(&mut self) {
        let pad = self.px(16);
        let cell_w = self.px(88);
        let cell_h = self.px(92);
        let gap = self.px(8);
        let max_y = (self.work_area.bottom() - pad).max(self.work_area.y + cell_h);

        let mut x = self.work_area.x + pad;
        let mut y = self.work_area.y + pad;
        for it in &mut self.items {
            if y + cell_h > max_y && y > self.work_area.y + pad {
                y = self.work_area.y + pad;
                x += cell_w + gap;
            }
            it.rect = Rect::new(x, y, cell_w, cell_h);
            y += cell_h + gap;
        }
    }

    pub fn hit(&self, p: Point) -> Option<usize> {
        self.items.iter().position(|it| it.rect.contains(p))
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

    pub fn render(
        &self,
        c: &mut Canvas<'_>,
        clip: Rect,
        look: &Look,
        g: &mut GlyphCache,
        icons: &mut IconCache,
    ) {
        let icon_sz = look.px(32);
        let st_shadow = TextStyle::new(look.ui.fonts.ui, look.pxf(12.0), Color::rgba(0, 0, 0, 140));
        let fg = Color::rgb(250, 252, 255);
        let st_fg = TextStyle::new(look.ui.fonts.ui, look.pxf(12.0), fg);

        for (i, it) in self.items.iter().enumerate() {
            if !it.rect.intersects(&clip) {
                continue;
            }
            if self.selected == Some(i) {
                c.fill_rounded_rect(it.rect, look.ui.radius, look.ui.colors.accent_soft);
                c.stroke_rounded_rect(it.rect, look.ui.radius, 1.0, look.ui.colors.accent);
            }
            let icon_r = Rect::new(
                it.rect.x,
                it.rect.y + look.px(10),
                it.rect.w,
                look.px(42),
            );
            icons.draw_centered(c, it.icon, icon_r, icon_sz, fg);

            let max_w = (it.rect.w - look.px(8)) as f32;
            let tw = measure(&st_fg, &it.label).min(max_w);
            let tx = it.rect.x + (it.rect.w - tw as i32) / 2;
            let ty = it.rect.y + look.px(68);
            draw_text_elided(c, g, &st_shadow, Point::new(tx, ty + 1), &it.label, max_w);
            draw_text_elided(c, g, &st_fg, Point::new(tx, ty), &it.label, max_w);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DesktopMenuAction {
    Open(usize),
    Delete(usize),
    NewFolder,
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
        target: Option<usize>,
        deletable: bool,
        work_area: Rect,
        scale: Scale,
    ) {
        self.s = scale;
        self.items.clear();
        if let Some(idx) = target {
            self.items.push(Some(DesktopMenuAction::Open(idx)));
            if deletable {
                self.items.push(None);
                self.items.push(Some(DesktopMenuAction::Delete(idx)));
            } else {
                self.items.push(Some(DesktopMenuAction::Refresh));
            }
        } else {
            self.items.push(Some(DesktopMenuAction::NewFolder));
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
            DesktopMenuAction::Delete(_) => (Icon::Trash, tr("Delete"), true),
            DesktopMenuAction::NewFolder => (Icon::Plus, tr("New folder"), false),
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

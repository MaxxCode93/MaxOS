//! Desktop icons grid rendered on the wallpaper (behind windows).

use alloc::string::String;
use alloc::vec::Vec;

use maxos_gfx::{draw_text_elided, measure, Canvas, Color, GlyphCache, Point, Rect, TextStyle};
use maxos_ui::{Icon, IconCache};

use crate::look::Look;

const DOUBLE_CLICK_MS: u64 = 400;
const DOUBLE_CLICK_DIST: i32 = 6;

#[derive(Clone, Debug)]
pub struct DesktopIcon {
    pub label: String,
    pub icon: Icon,
    pub command: String,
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
        entries: Vec<(String, Icon, String)>,
        work_area: Rect,
        scale: i32,
    ) -> Vec<Rect> {
        let mut dirty: Vec<Rect> = self.items.iter().map(|i| i.rect).collect();
        self.work_area = work_area;
        self.scale = scale.max(100);
        self.items = entries
            .into_iter()
            .map(|(label, icon, command)| DesktopIcon {
                label,
                icon,
                command,
                rect: Rect::new(0, 0, 0, 0),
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

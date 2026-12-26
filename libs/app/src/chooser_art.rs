//! Looks of the file chooser: lists with colour icons, drive cards and the preview pane.

use alloc::string::String;
use alloc::vec::Vec;

use maxos_ui::*;

use super::Drive;

/// Kind of a drive, for its icon.
pub const DATA: u8 = 0;
pub const INTERNAL: u8 = 1;
pub const REMOVABLE: u8 = 2;

/// The colour icon of an entry.
pub fn file_icon(name: &str, dir: bool) -> Icon {
    if dir {
        return Icon::Folder;
    }
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    let is = |list: &[&str]| list.iter().any(|x| x.eq_ignore_ascii_case(ext));
    if is(&["gguf"]) {
        Icon::Cpu
    } else if is(&["png", "jpg", "jpeg", "bmp", "gif", "qoi"]) {
        Icon::Image
    } else if is(&["txt", "md", "conf", "rs", "toml"]) {
        Icon::FileText
    } else {
        Icon::File
    }
}

/// The folder listing: (name, is a folder, size, date).
pub struct Files(pub Vec<(String, bool, String, String)>);

impl ListModel for Files {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn row<'a>(&'a self, index: usize, row: &mut Row<'a>) {
        let (name, dir, size, date) = &self.0[index];
        row.color_icon(file_icon(name, *dir), Tone::Accent);
        row.cell(name).cell(size).cell(date);
    }
}

/// The sidebar.
pub struct Side(pub Vec<(String, Icon)>);

impl ListModel for Side {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn row<'a>(&'a self, index: usize, row: &mut Row<'a>) {
        let (name, icon) = &self.0[index];
        row.color_icon(*icon, Tone::Accent);
        row.cell(name);
    }
}

/// `s` cut with an ellipsis so it is at most `max` pixels wide.
fn fit(role: TextRole, t: &Theme, s: &str, max: i32) -> String {
    if role.measure(t, s) as i32 <= max {
        return String::from(s);
    }
    let mut out = String::from(s);
    while !out.is_empty() {
        out.pop();
        let cand = alloc::format!("{out}\u{2026}");
        if role.measure(t, &cand) as i32 <= max {
            return cand;
        }
    }
    String::new()
}

fn text(d: &mut CanvasDraw<'_>, t: &Theme, role: TextRole, x: i32, y: i32, max: i32, s: &str, dim: bool) {
    let h = role.line_height(t);
    let base = role.baseline_in(t, y, h);
    let s = fit(role, t, s, max);
    let color = if dim { t.colors.text_dim } else { t.colors.text };
    d.text(role, Point::new(x, base), &s, color);
}

fn frame(d: &mut CanvasDraw<'_>, t: &Theme, r: Rect, selected: bool) {
    let l = if selected { 2 * t.line() } else { t.line() };
    let rad = t.radius_large;
    let border = if selected { t.colors.accent } else { t.colors.border };
    let fill = if selected { t.colors.accent_soft } else { t.colors.surface };
    d.canvas.fill_rounded_rect(r, rad, border);
    d.canvas.fill_rounded_rect(r.inset(l, l), (rad - l as f32).max(0.0), fill);
}

/// Rectangle of the 48-unit art grid scaled into a square of side `s` at (`x`, `y`).
fn part(x: i32, y: i32, s: i32, a: i32, b: i32, w: i32, h: i32) -> Rect {
    Rect::new(x + a * s / 48, y + b * s / 48, (w * s / 48).max(1), (h * s / 48).max(1))
}

fn drive_art(d: &mut CanvasDraw<'_>, t: &Theme, kind: u8, x: i32, y: i32, s: i32) {
    let tone = match kind {
        DATA => Tone::Accent,
        REMOVABLE => Tone::Warning,
        _ => Tone::Dim,
    }
    .color(t);
    let dark = t.colors.bg;
    let r = |u: i32| (u * s / 48) as f32;
    if kind == REMOVABLE {
        // A USB stick.
        d.canvas.fill_rounded_rect(part(x, y, s, 16, 3, 16, 14), r(2), t.colors.text_dim);
        d.canvas.fill_rect(part(x, y, s, 19, 7, 3, 4), dark);
        d.canvas.fill_rect(part(x, y, s, 26, 7, 3, 4), dark);
        d.canvas.fill_rounded_rect(part(x, y, s, 11, 15, 26, 30), r(5), tone);
        d.canvas.fill_rounded_rect(part(x, y, s, 18, 30, 12, 4), r(2), dark);
        return;
    }
    // A disk: lid, body and lights.
    d.canvas.fill_rounded_rect(part(x, y, s, 8, 9, 32, 20), r(4), tone.fade(120));
    d.canvas.fill_rounded_rect(part(x, y, s, 4, 23, 40, 18), r(5), tone);
    d.canvas.fill_rounded_rect(part(x, y, s, 10, 31, 17, 3), r(1), dark);
    d.canvas.fill_rounded_rect(part(x, y, s, 33, 29, 6, 6), r(3), dark);
    if kind == DATA {
        d.canvas.fill_rounded_rect(part(x, y, s, 16, 14, 16, 4), r(2), dark);
    }
}

fn folder_art(d: &mut CanvasDraw<'_>, t: &Theme, x: i32, y: i32, s: i32) {
    let c = t.colors.accent;
    let r = |u: i32| (u * s / 48) as f32;
    d.canvas.fill_rounded_rect(part(x, y, s, 4, 7, 20, 14), r(4), c.fade(150));
    d.canvas.fill_rounded_rect(part(x, y, s, 4, 12, 40, 30), r(5), c);
    d.canvas.fill_rect(part(x, y, s, 4, 19, 40, 2), t.colors.surface);
}

fn section(d: &mut CanvasDraw<'_>, t: &Theme, y: i32, width: i32, title: &str) -> i32 {
    let m = t.px(16);
    text(d, t, TextRole::Small, m, y, width - 2 * m, title, true);
    let tw = TextRole::Small.measure(t, title) as i32;
    let h = TextRole::Small.line_height(t);
    let line = Rect::new(m + tw + t.px(10), y + h / 2, (width - 2 * m - tw - t.px(10)).max(0), t.line());
    d.canvas.fill_rect(line, t.colors.border);
    y + h + t.px(8)
}

/// Paints «This PC»: drive cards, then the user's folders. Returns each tile and its index
/// (drives first, then folders).
pub fn this_pc(
    d: &mut CanvasDraw<'_>,
    drives: &[Drive],
    folders: &[&str],
    user: &str,
    selected: Option<usize>,
) -> Vec<(Rect, usize)> {
    let t = *d.theme;
    let size = d.size();
    let mut rects = Vec::new();
    if size.w <= 0 || size.h <= 0 {
        return rects;
    }
    d.canvas.fill_rect(Rect::new(0, 0, size.w, size.h), t.colors.bg);
    let (m, gap) = (t.px(16), t.px(10));
    let cols = if size.w >= t.px(440) { 2 } else { 1 };
    let cw = (size.w - 2 * m - gap * (cols - 1)) / cols;
    let ch = t.px(78);
    let mut y = t.px(12);
    for removable in [false, true] {
        let group: Vec<usize> = (0..drives.len())
            .filter(|&i| (drives[i].kind == REMOVABLE) == removable)
            .collect();
        if group.is_empty() {
            continue;
        }
        let n = alloc::format!("{}", group.len());
        let title = if removable {
            maxos_i18n::tr_fmt("Removable drives ({0})", &[n.as_str()])
        } else {
            maxos_i18n::tr_fmt("Internal drives ({0})", &[n.as_str()])
        };
        y = section(d, &t, y, size.w, &title);
        for (k, &i) in group.iter().enumerate() {
            let k = k as i32;
            let drive = &drives[i];
            let r = Rect::new(m + (k % cols) * (cw + gap), y + (k / cols) * (ch + gap), cw, ch);
            frame(d, &t, r, selected == Some(i));
            let s = t.px(48);
            drive_art(d, &t, drive.kind, r.x + t.px(10), r.y + (r.h - s) / 2, s);
            let x = r.x + s + t.px(20);
            let w = (r.right() - x - t.px(12)).max(0);
            text(d, &t, TextRole::Body, x, r.y + t.px(9), w, &drive.name, false);
            let bar = Rect::new(x, r.y + t.px(36), w, t.px(8));
            d.canvas.fill_rounded_rect(bar, (bar.h / 2) as f32, t.colors.border);
            if drive.size > 0 && drive.free <= drive.size {
                let used = drive.size - drive.free;
                let mut fw = (used as u128 * w as u128 / drive.size as u128) as i32;
                if used > 0 {
                    fw = fw.max(bar.h);
                }
                let low = drive.free.saturating_mul(10) < drive.size;
                let tone = if low { Tone::Warning } else { Tone::Accent };
                if fw > 0 {
                    let full = Rect::new(x, bar.y, fw.min(w), bar.h);
                    d.canvas.fill_rounded_rect(full, (bar.h / 2) as f32, tone.color(&t));
                }
            }
            text(d, &t, TextRole::Small, x, r.y + t.px(52), w, &drive.detail, true);
            rects.push((r, i));
        }
        y += (group.len() as i32 + cols - 1) / cols * (ch + gap) + t.px(4);
    }
    y = section(d, &t, y, size.w, user);
    let n = folders.len().max(1) as i32;
    let fw = (size.w - 2 * m - gap * (n - 1)) / n;
    for (k, name) in folders.iter().enumerate() {
        let i = drives.len() + k;
        let r = Rect::new(m + k as i32 * (fw + gap), y, fw, t.px(80));
        frame(d, &t, r, selected == Some(i));
        let s = t.px(40);
        folder_art(d, &t, r.x + (r.w - s) / 2, r.y + t.px(10), s);
        let tw = (TextRole::Small.measure(&t, name) as i32).min(r.w - t.px(8));
        text(d, &t, TextRole::Small, r.x + (r.w - tw) / 2, r.y + t.px(55), tw, name, false);
        rects.push((r, i));
    }
    rects
}

/// Paints the preview pane of the selected file.
pub fn preview(d: &mut CanvasDraw<'_>, name: &str, size_text: &str, date: &str) {
    let t = *d.theme;
    let size = d.size();
    if size.w <= 0 || size.h <= 0 {
        return;
    }
    d.canvas.fill_rect(Rect::new(0, 0, size.w, size.h), t.colors.surface);
    let s = t.px(88);
    let (x, y) = ((size.w - s) / 2, t.px(20));
    let r = |u: i32| (u * s / 48) as f32;
    d.canvas.fill_rounded_rect(part(x, y, s, 9, 3, 31, 42), r(4), t.colors.text);
    d.canvas.fill_rounded_rect(part(x, y, s, 29, 3, 11, 11), r(2), t.colors.text_dim);
    let tone = match file_icon(name, false) {
        Icon::Cpu => Tone::Warning,
        Icon::Image => Tone::Success,
        _ => Tone::Accent,
    }
    .color(&t);
    d.canvas.fill_rounded_rect(part(x, y, s, 14, 21, 21, 17), r(3), tone);
    let m = t.px(10);
    let w = size.w - 2 * m;
    let mut y = y + s + t.px(14);
    text(d, &t, TextRole::Body, m, y, w, name, false);
    y += TextRole::Body.line_height(&t) + t.px(10);
    let ext = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_uppercase());
    for line in [ext.as_str(), size_text, date] {
        d.canvas.fill_rect(Rect::new(m, y, w, t.line()), t.colors.border);
        y += t.px(6);
        text(d, &t, TextRole::Small, m, y, w, line, true);
        y += TextRole::Small.line_height(&t) + t.px(6);
    }
}

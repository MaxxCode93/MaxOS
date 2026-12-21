//! The date & time picker of the Date & time page, in the style of a desktop clock flyout:
//! an analog clock whose hands can be dragged, and a month calendar whose days can be
//! clicked. Both are canvases; this module draws them and maps pointer positions to values.
//! The app keeps the state (the pending date and time, the month shown, the hover).

use alloc::format;

use maxos_gfx::{Point, PointF, Rect, Transform};
use maxos_i18n::tr;
use maxos_ui::{CanvasDraw, Scale, TextRole};

use crate::clock;

/// Logical height of the calendar canvas (header + weekday row + 6 weeks).
pub const CAL_H: i32 = 264;
/// Logical side of the clock canvas.
pub const CLOCK_SIDE: i32 = 176;

const HEAD_H: i32 = 40;
const WD_H: i32 = 26;
const BTN: i32 = 30;
const TODAY_W: i32 = 64;

/// What is under the pointer on the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalHit {
    Prev,
    Next,
    Today,
    /// A day (year, month, day): days of the neighbouring months shown in the grid count too.
    Day(u32, u32, u32),
}

/// Which hand a drag on the clock moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    Hour,
    Minute,
}

pub fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 30,
    }
}

/// `(year, month)` moved by `delta` months, kept within 1970..=2099.
pub fn add_months(year: u32, month: u32, delta: i32) -> (u32, u32) {
    let idx = (year as i32 * 12 + month as i32 - 1 + delta).clamp(1970 * 12, 2099 * 12 + 11);
    ((idx / 12) as u32, (idx % 12 + 1) as u32)
}

/// Weekday of the first of the month, 0 = Monday .. 6 = Sunday (Zeller's congruence).
fn first_weekday(year: u32, month: u32) -> u32 {
    let (y, m) = if month < 3 { (year - 1, month + 12) } else { (year, month) };
    let k = y % 100;
    let j = y / 100;
    // h: 0 = Saturday, 1 = Sunday, 2 = Monday, ...
    let h = (1 + (13 * (m + 1)) / 5 + k + k / 4 + j / 4 + 5 * j) % 7;
    (h + 5) % 7
}

/// The date shown in grid slot `slot` (0..42) of the month `(year, month)`.
fn slot_date(year: u32, month: u32, slot: u32) -> (u32, u32, u32) {
    let first = first_weekday(year, month);
    let dim = days_in_month(year, month);
    if slot < first {
        let (py, pm) = add_months(year, month, -1);
        let pdim = days_in_month(py, pm);
        (py, pm, pdim - (first - slot) + 1)
    } else if slot - first < dim {
        (year, month, slot - first + 1)
    } else {
        let (ny, nm) = add_months(year, month, 1);
        (ny, nm, slot - first - dim + 1)
    }
}

/// Pixel geometry of the calendar for a canvas size.
struct CalLayout {
    prev: Rect,
    next: Rect,
    today: Rect,
    wd_y: i32,
    grid_x: i32,
    grid_y: i32,
    cell_w: i32,
    cell_h: i32,
}

fn cal_layout(w: i32, h: i32, k: Scale) -> CalLayout {
    let px = |v: i32| k.px(v);
    let by = (px(HEAD_H) - px(BTN)) / 2;
    let next = Rect::new(w - px(BTN), by, px(BTN), px(BTN));
    let prev = Rect::new(next.x - px(4) - px(BTN), by, px(BTN), px(BTN));
    let today = Rect::new(prev.x - px(8) - px(TODAY_W), by, px(TODAY_W), px(BTN));
    let wd_y = px(HEAD_H);
    let grid_y = wd_y + px(WD_H);
    let cell_w = (w / 7).max(1);
    let cell_h = ((h - grid_y) / 6).max(1);
    let grid_x = (w - cell_w * 7) / 2;
    CalLayout { prev, next, today, wd_y, grid_x, grid_y, cell_w, cell_h }
}

/// What is at `p` (canvas pixels) on a calendar of `size` showing `(year, month)`.
pub fn cal_hit(w: i32, h: i32, k: Scale, year: u32, month: u32, p: Point) -> Option<CalHit> {
    let l = cal_layout(w, h, k);
    if l.prev.contains(p) {
        return Some(CalHit::Prev);
    }
    if l.next.contains(p) {
        return Some(CalHit::Next);
    }
    if l.today.contains(p) {
        return Some(CalHit::Today);
    }
    if p.y < l.grid_y || p.x < l.grid_x {
        return None;
    }
    let col = (p.x - l.grid_x) / l.cell_w;
    let row = (p.y - l.grid_y) / l.cell_h;
    if !(0..7).contains(&col) || !(0..6).contains(&row) {
        return None;
    }
    let (y, m, d) = slot_date(year, month, (row * 7 + col) as u32);
    Some(CalHit::Day(y, m, d))
}

/// Everything the calendar shows.
pub struct CalView {
    pub year: u32,
    pub month: u32,
    /// The pending date (accent ring).
    pub selected: (u32, u32, u32),
    /// Today's local date (accent fill), when the machine has a clock.
    pub today: Option<(u32, u32, u32)>,
    pub hover: Option<CalHit>,
    pub focused: bool,
}

fn centered(d: &mut CanvasDraw<'_>, role: TextRole, r: Rect, text: &str, c: maxos_gfx::Color) {
    let w = role.measure(d.theme, text) as i32;
    let base = role.baseline_in(d.theme, r.y, r.h);
    d.text(role, Point::new(r.x + (r.w - w) / 2, base), text, c);
}

pub fn draw_calendar(d: &mut CanvasDraw<'_>, v: &CalView) {
    let s = d.size();
    if s.w <= 0 || s.h <= 0 {
        return;
    }
    let t = d.theme;
    let col = t.colors;
    let k = t.scale;
    let l = cal_layout(s.w, s.h, k);
    let pxf = |f: f32| k.pxf(f);
    d.canvas.clear(maxos_gfx::Color::TRANSPARENT);

    // Header: "December 2026" + Today, ‹, ›.
    let title = format!("{} {}", clock::month_name(v.month), v.year);
    let hb = TextRole::Heading.baseline_in(t, 0, k.px(HEAD_H));
    d.text(TextRole::Heading, Point::new(k.px(4), hb), &title, col.text);
    for (hit, r, label) in [
        (CalHit::Today, l.today, tr("Today")),
        (CalHit::Prev, l.prev, "\u{2039}"),
        (CalHit::Next, l.next, "\u{203a}"),
    ] {
        let hot = v.hover == Some(hit);
        if hot {
            d.canvas.fill_rounded_rect(r, pxf(8.0), col.control_hover);
        }
        if hit == CalHit::Today {
            d.canvas.stroke_rounded_rect(r, pxf(8.0), t.line() as f32, col.border);
        }
        let role = if hit == CalHit::Today { TextRole::Small } else { TextRole::Heading };
        centered(d, role, r, label, if hot { col.accent } else { col.text_dim });
    }

    // Weekday initials, Monday first.
    let wds = [tr("Mon"), tr("Tue"), tr("Wed"), tr("Thu"), tr("Fri"), tr("Sat"), tr("Sun")];
    for (i, w) in wds.iter().enumerate() {
        let r = Rect::new(l.grid_x + i as i32 * l.cell_w, l.wd_y, l.cell_w, k.px(WD_H));
        centered(d, TextRole::Small, r, w, col.text_dim);
    }
    d.canvas.fill_rect(
        Rect::new(l.grid_x, l.grid_y - t.line(), l.cell_w * 7, t.line()),
        col.border,
    );

    // Six weeks.
    for slot in 0..42u32 {
        let (row, c) = ((slot / 7) as i32, (slot % 7) as i32);
        let cell = Rect::new(l.grid_x + c * l.cell_w, l.grid_y + row * l.cell_h, l.cell_w, l.cell_h);
        let date = slot_date(v.year, v.month, slot);
        let inside = date.1 == v.month;
        let side = (l.cell_w.min(l.cell_h) - k.px(4)).max(4);
        let dot = Rect::new(
            cell.x + (cell.w - side) / 2,
            cell.y + (cell.h - side) / 2,
            side,
            side,
        );
        let radius = side as f32 / 2.0;
        let is_today = v.today == Some(date);
        let is_sel = v.selected == date;
        let hot = v.hover == Some(CalHit::Day(date.0, date.1, date.2));
        if is_today {
            d.canvas.fill_rounded_rect(dot, radius, col.accent);
        } else if hot {
            d.canvas.fill_rounded_rect(dot, radius, col.control_hover);
        }
        if is_sel {
            let ring = Rect::new(dot.x - k.px(1), dot.y - k.px(1), dot.w + k.px(2), dot.h + k.px(2));
            let c = if is_today { col.text } else { col.accent };
            d.canvas.stroke_rounded_rect(ring, radius + pxf(1.0), pxf(2.0), c);
        }
        let fg = if is_today {
            col.on_accent
        } else if is_sel {
            col.accent
        } else if inside {
            col.text
        } else {
            col.text_disabled
        };
        centered(d, TextRole::Body, cell, &format!("{}", date.2), fg);
    }
    if v.focused {
        let r = Rect::new(0, 0, s.w, s.h);
        d.canvas.stroke_rounded_rect(r, pxf(8.0), pxf(2.0), col.accent.fade(110));
    }
}

/// Unit vector of a clock position (`turn` 0..1 clockwise from 12 o'clock).
fn dir(turn: f32) -> PointF {
    Transform::rotate(turn * core::f32::consts::TAU).apply(PointF::new(0.0, -1.0))
}

/// Bounding rectangle (in canvas pixels) of the clickable AM/PM pill when 12-hour mode is active.
pub fn clock_ampm_rect(w: i32, h: i32, k: Scale) -> Rect {
    let side = w.min(h) as f32;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let r = side / 2.0 - k.pxf(2.0);
    Rect::new(cx as i32 - k.px(20), (cy + r * 0.28) as i32, k.px(40), k.px(18))
}

/// Draws an analog clock showing `h:m:s`. `edited` colours the hands that will be applied.
pub fn draw_clock(d: &mut CanvasDraw<'_>, h: u32, m: u32, s: u32, edited: bool, h24: bool) {
    let size = d.size();
    if size.w <= 0 || size.h <= 0 {
        return;
    }
    let t = d.theme;
    let col = t.colors;
    let k = t.scale;
    d.canvas.clear(maxos_gfx::Color::TRANSPARENT);
    let side = size.w.min(size.h) as f32;
    let (cx, cy) = (size.w as f32 / 2.0, size.h as f32 / 2.0);
    let r = side / 2.0 - k.pxf(2.0);
    d.canvas.fill_circle(cx, cy, r, col.input);
    d.canvas.stroke_circle(cx, cy, r, k.pxf(1.5), col.border_strong);
    d.canvas.fill_circle(cx, cy, r * 0.93, col.accent_soft.fade(70));

    // Ticks: 60 minutes, longer and bolder on the hours.
    for i in 0..60 {
        let u = dir(i as f32 / 60.0);
        let hour = i % 5 == 0;
        let (a, b) = if hour { (r * 0.80, r * 0.92) } else { (r * 0.87, r * 0.92) };
        let w = if hour { k.pxf(2.2) } else { k.pxf(1.0) };
        let c = if hour { col.text } else { col.text_dim.fade(150) };
        d.canvas.draw_line(
            PointF::new(cx + u.x * a, cy + u.y * a),
            PointF::new(cx + u.x * b, cy + u.y * b),
            w,
            c,
        );
    }
    for (n, label) in [(0, "12"), (3, "3"), (6, "6"), (9, "9")] {
        let u = dir(n as f32 / 12.0);
        let (x, y) = (cx + u.x * r * 0.66, cy + u.y * r * 0.66);
        let box_ = Rect::new(x as i32 - k.px(14), y as i32 - k.px(10), k.px(28), k.px(20));
        centered(d, TextRole::Small, box_, label, col.text_dim);
    }
    if !h24 {
        let ap = if h < 12 { "AM" } else { "PM" };
        let box_ = clock_ampm_rect(size.w, size.h, k);
        d.canvas.fill_rounded_rect(box_, k.pxf(6.0), col.control_hover);
        d.canvas.stroke_rounded_rect(box_, k.pxf(6.0), t.line() as f32, col.border);
        centered(d, TextRole::Small, box_, ap, if edited { col.accent } else { col.text });
    }

    let hand_c = if edited { col.accent } else { col.text };
    let hu = dir(((h % 12) as f32 + m as f32 / 60.0) / 12.0);
    let mu = dir((m as f32 + s as f32 / 60.0) / 60.0);
    let su = dir(s as f32 / 60.0);
    let c = PointF::new(cx, cy);
    d.canvas.draw_line(c, PointF::new(cx + hu.x * r * 0.50, cy + hu.y * r * 0.50), k.pxf(5.0), hand_c);
    d.canvas.draw_line(c, PointF::new(cx + mu.x * r * 0.74, cy + mu.y * r * 0.74), k.pxf(3.2), hand_c);
    let sc = if edited { col.text_dim } else { col.accent };
    d.canvas.draw_line(
        PointF::new(cx - su.x * r * 0.14, cy - su.y * r * 0.14),
        PointF::new(cx + su.x * r * 0.84, cy + su.y * r * 0.84),
        k.pxf(1.4),
        sc,
    );
    d.canvas.fill_circle(cx, cy, k.pxf(4.5), sc);
    d.canvas.fill_circle(cx, cy, k.pxf(1.8), col.input);
}

/// The hand a press at `p` grabs: the inner part of the face moves the hour hand, the outer
/// ring the minute hand. `None` outside the face.
pub fn clock_grab(w: i32, h: i32, p: Point) -> Option<Hand> {
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let r = w.min(h) as f32 / 2.0;
    let (dx, dy) = (p.x as f32 - cx, p.y as f32 - cy);
    let d2 = dx * dx + dy * dy;
    if d2 > r * r * 1.1 {
        None
    } else if d2 < (r * 0.55) * (r * 0.55) {
        Some(Hand::Hour)
    } else {
        Some(Hand::Minute)
    }
}

/// The clock position (0..60, in minutes of the dial) nearest to the direction of `p`.
pub fn clock_position(w: i32, h: i32, p: Point) -> Option<u32> {
    let (dx, dy) = (p.x as f32 - w as f32 / 2.0, p.y as f32 - h as f32 / 2.0);
    if dx * dx + dy * dy < 4.0 {
        return None;
    }
    let mut best = (0u32, f32::MIN);
    for i in 0..60u32 {
        let u = dir(i as f32 / 60.0);
        let dot = u.x * dx + u.y * dy;
        if dot > best.1 {
            best = (i, dot);
        }
    }
    Some(best.0)
}

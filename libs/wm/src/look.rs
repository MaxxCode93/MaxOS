//! The desktop's look: colours and metrics of window frames, panel and overlays (derived
//! from the maxos-ui "Lagoon" theme), the procedural wallpaper, and small geometry helpers.

use maxos_gfx::{Canvas, Color, GradientStop, LinearGradient, Path, Point, Rect, Size, Surface};
use maxos_ui::{Fonts, Scale, Theme};

/// Colours and metrics of everything the compositor draws itself.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    /// The maxos-ui theme at the desktop's scale.
    pub ui: Theme,
    pub dark: bool,
    /// The UI scale every metric here is computed for.
    pub s: Scale,
    /// Title bar height.
    pub title_h: i32,
    /// Window corner radius (normal state).
    pub radius: i32,
    /// Hairline width (window border, separators).
    pub line: i32,
    /// How far a window shadow can reach beyond its frame (for damage).
    pub reach: i32,
    /// Hairline around windows (idle and focused).
    pub border: Color,
    pub border_focus: Color,
    pub title_bg: Color,
    pub title_bg_idle: Color,
    pub title_fg: Color,
    pub title_fg_idle: Color,
    /// Line between title bar and content.
    pub title_sep: Color,
    /// Background shown where a window has no client pixels (resize with a slow client).
    pub content_bg: Color,
    pub shadow_focus: Color,
    pub shadow_idle: Color,
    pub btn_hover: Color,
    pub btn_press: Color,
    pub panel_bg: Color,
    pub panel_border: Color,
    pub panel_shadow: Color,
    pub popup_bg: Color,
    pub popup_border: Color,
    pub popup_shadow: Color,
}

pub(crate) const TITLE_H: i32 = 38;
pub(crate) const RADIUS: i32 = 12;
/// Shadow blur of the focused window / other windows, and their vertical offsets.
pub(crate) const SHADOW_BLUR_FOCUS: i32 = 30;
pub(crate) const SHADOW_OFF_FOCUS: i32 = 12;
pub(crate) const SHADOW_BLUR_IDLE: i32 = 18;
pub(crate) const SHADOW_OFF_IDLE: i32 = 6;
/// How far any window shadow can reach beyond the frame (for damage), plus slack.
pub(crate) const SHADOW_REACH: i32 = SHADOW_BLUR_FOCUS + SHADOW_OFF_FOCUS + 2;
/// Panel: floating bar at the bottom.
pub(crate) const PANEL_H: i32 = 48;
pub(crate) const PANEL_H_COMPACT: i32 = 40;
pub(crate) const PANEL_MARGIN: i32 = 8;
pub(crate) const PANEL_RADIUS: i32 = 14;
/// Screen space reserved at the bottom for the panel.
pub(crate) const PANEL_RESERVE: i32 = PANEL_H + 2 * PANEL_MARGIN;

impl Look {
    #[allow(dead_code)]
    pub fn new(fonts: Fonts, dark: bool, s: Scale) -> Look {
        Self::new_with(fonts, dark, s, 0)
    }

    pub fn new_with(fonts: Fonts, dark: bool, s: Scale, accent: u8) -> Look {
        let ui = if dark { Theme::dark(fonts) } else { Theme::light(fonts) }
            .with_accent(accent)
            .scaled(s);
        let c = &ui.colors;
        let (title_h, radius, line, reach) = (s.px(TITLE_H), s.px(RADIUS), s.line(), s.px(SHADOW_REACH));
        if dark {
            Look {
                ui,
                dark,
                s,
                title_h,
                radius,
                line,
                reach,
                border: c.border,
                border_focus: c.border_strong,
                title_bg: c.surface,
                title_bg_idle: c.chrome,
                title_fg: c.text,
                title_fg_idle: c.text_dim,
                title_sep: c.border,
                content_bg: c.bg,
                shadow_focus: Color::rgba(0, 0, 0, 165),
                shadow_idle: Color::rgba(0, 0, 0, 110),
                btn_hover: c.hover,
                btn_press: c.pressed,
                panel_bg: Color::rgba(15, 21, 26, 224),
                panel_border: Color::rgba(120, 215, 205, 42),
                panel_shadow: Color::rgba(0, 0, 0, 125),
                popup_bg: c.surface,
                popup_border: c.border_strong,
                popup_shadow: Color::rgba(0, 0, 0, 165),
            }
        } else {
            Look {
                ui,
                dark,
                s,
                title_h,
                radius,
                line,
                reach,
                border: c.border,
                border_focus: c.border_strong,
                title_bg: c.surface,
                title_bg_idle: c.chrome,
                title_fg: c.text,
                title_fg_idle: c.text_dim,
                title_sep: c.border,
                content_bg: c.bg,
                shadow_focus: Color::rgba(8, 36, 40, 110),
                shadow_idle: Color::rgba(8, 36, 40, 62),
                btn_hover: c.hover,
                btn_press: c.pressed,
                panel_bg: Color::rgba(246, 251, 251, 218),
                panel_border: Color::rgba(20, 90, 92, 34),
                panel_shadow: Color::rgba(8, 36, 40, 64),
                popup_bg: c.surface,
                popup_border: c.border_strong,
                popup_shadow: Color::rgba(8, 36, 40, 92),
            }
        }
    }

    /// Logical units to pixels at the desktop's scale.
    #[inline]
    pub fn px(&self, v: i32) -> i32 {
        self.s.px(v)
    }

    /// Fractional logical lengths to pixels.
    #[inline]
    pub fn pxf(&self, v: f32) -> f32 {
        self.s.pxf(v)
    }

    /// Screen space reserved at the bottom for the panel.
    #[allow(dead_code)]
    pub fn panel_reserve(&self) -> i32 {
        self.px(PANEL_RESERVE)
    }

    /// Screen space reserved at the bottom for the panel in standard or compact mode.
    pub fn panel_reserve_for(&self, compact: bool) -> i32 {
        let h = if compact { PANEL_H_COMPACT } else { PANEL_H };
        self.px(h + 2 * PANEL_MARGIN)
    }
}

// ---------------------------------------------------------------------------------------------
// Geometry helpers

/// Cubic ease-out of `t` in `[0, 1]`.
pub(crate) fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let u = 1.0 - t;
    1.0 - u * u * u
}

/// Progress (0..=1) of an animation started at `start` lasting `dur` ms, at `now`.
pub(crate) fn progress(start: u64, dur: u32, now: u64) -> f32 {
    if dur == 0 || now >= start + dur as u64 {
        return 1.0;
    }
    now.saturating_sub(start) as f32 / dur as f32
}

pub(crate) fn lerp_i(a: i32, b: i32, t: f32) -> i32 {
    let v = a as f32 + (b as f32 - a as f32) * t;
    if v >= 0.0 { (v + 0.5) as i32 } else { (v - 0.5) as i32 }
}

pub(crate) fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::new(lerp_i(a.x, b.x, t), lerp_i(a.y, b.y, t), lerp_i(a.w, b.w, t), lerp_i(a.h, b.h, t))
}

/// `r` scaled by `s` about its centre.
pub(crate) fn scale_rect(r: Rect, s: f32) -> Rect {
    let w = (r.w as f32 * s + 0.5) as i32;
    let h = (r.h as f32 * s + 0.5) as i32;
    Rect::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w, h)
}

/// `a − b` as at most four rectangles (top, bottom, left, right bands).
pub(crate) fn subtract(a: Rect, b: Rect, out: &mut [Rect; 4]) -> usize {
    let i = a.intersect(&b);
    if i.is_empty() {
        out[0] = a;
        return 1;
    }
    let mut n = 0;
    let mut push = |r: Rect| {
        if !r.is_empty() {
            out[n] = r;
            n += 1;
        }
    };
    push(Rect::from_ltrb(a.x, a.y, a.right(), i.y));
    push(Rect::from_ltrb(a.x, i.bottom(), a.right(), a.bottom()));
    push(Rect::from_ltrb(a.x, i.y, i.x, i.bottom()));
    push(Rect::from_ltrb(i.right(), i.y, a.right(), i.bottom()));
    n
}

pub(crate) fn center_in(size: Size, area: Rect) -> Rect {
    Rect::new(area.x + (area.w - size.w) / 2, area.y + (area.h - size.h) / 2, size.w, size.h)
}

pub(crate) fn dist2(a: Point, b: Point) -> i64 {
    let dx = a.x as i64 - b.x as i64;
    let dy = a.y as i64 - b.y as i64;
    dx * dx + dy * dy
}

// ---------------------------------------------------------------------------------------------
// Wallpaper

/// Adds an elliptical soft glow (`color` at the centre fading to nothing at the rim).
/// Works on whole rows of the wallpaper: the per-pixel float expressions are exactly those of
/// a pixel-by-pixel loop, with `dx²` hoisted per column.
fn glow(s: &mut Surface<'_>, cx: f32, cy: f32, rx: f32, ry: f32, color: Color) {
    let (size, stride) = (s.size(), s.stride());
    let x0 = ((cx - rx).max(0.0)) as i32;
    let x1 = ((cx + rx) as i32 + 1).min(size.w);
    let y0 = ((cy - ry).max(0.0)) as i32;
    let y1 = ((cy + ry) as i32 + 1).min(size.h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let dx2: alloc::vec::Vec<f32> = (x0..x1)
        .map(|x| {
            let dx = (x as f32 + 0.5 - cx) / rx;
            dx * dx
        })
        .collect();
    for y in y0..y1 {
        let dy = (y as f32 + 0.5 - cy) / ry;
        let dy2 = dy * dy;
        let o = y as usize * stride;
        let row = &mut s.pixels_mut()[o + x0 as usize..o + x1 as usize];
        for (d, &dx2) in row.iter_mut().zip(&dx2) {
            // Outside the ellipse (v <= 0) the bell is 0 and blending 0 leaves the pixel as
            // it is, so clamping instead of branching changes nothing (and vectorizes).
            let v = (1.0 - (dx2 + dy2)).max(0.0);
            // Smooth bell: v² · (3 − 2v) keeps the rim invisible.
            let a = v * v * (3.0 - 2.0 * v);
            *d = maxos_gfx::blend_over(*d, color.fade((a * 255.0) as u8).0);
        }
    }
}

/// A band between two gentle waves across the screen.
fn wave(c: &mut Canvas<'_>, size: Size, y: f32, amp: f32, phase: f32, thickness: f32, color: Color) {
    let w = size.w as f32;
    let mut p = Path::new();
    let k = w / 4.0;
    let at = |i: f32, off: f32| y + off + amp * wobble(i + phase);
    p.move_to(-10.0, at(0.0, 0.0));
    for i in 0..4 {
        let (a, b) = (i as f32, i as f32 + 1.0);
        p.cubic_to(a * k + k * 0.5, at(a + 0.33, 0.0), a * k + k * 0.5, at(b - 0.33, 0.0), b * k + 10.0 * (i == 3) as i32 as f32, at(b, 0.0));
    }
    for i in (0..4).rev() {
        let (a, b) = (i as f32, i as f32 + 1.0);
        p.line_to(b * k, at(b, thickness));
        p.cubic_to(a * k + k * 0.5, at(b - 0.4, thickness), a * k + k * 0.5, at(a + 0.4, thickness), a * k - 10.0 * (i == 0) as i32 as f32, at(a, thickness));
    }
    p.close();
    c.fill_path(&p, color);
}

/// A smooth pseudo-random wobble in `[-1, 1]` (no trig available in `core`).
fn wobble(t: f32) -> f32 {
    // Piecewise cubic through fixed control values: looks like a slow swell.
    const V: [f32; 8] = [0.0, 0.8, -0.3, 0.6, -0.9, 0.2, 0.9, -0.5];
    let i = (t.max(0.0)) as usize;
    let f = t.max(0.0) - i as f32;
    let a = V[i % 8];
    let b = V[(i + 1) % 8];
    let s = f * f * (3.0 - 2.0 * f);
    a + (b - a) * s
}

/// Opaque `p` with `inc` (0 or 1 per colour channel) added, saturating at 255. Branch-free:
/// a channel at 255 (exact zero-byte test on `p ^ 0xFFFFFF`) drops its increment, the others
/// cannot carry.
#[inline(always)]
fn dither_px(p: u32, inc: u32) -> u32 {
    let t = p & 0x00FF_FFFF;
    let x = t ^ 0x00FF_FFFF;
    let full = !(((x & 0x007F_7F7F) + 0x007F_7F7F) | x | 0x007F_7F7F) & 0x0080_8080;
    0xFF00_0000 | (t + (inc & !(full >> 7)))
}

/// Draws a subtle MaxOS "M" + turquoise node watermark echoing the boot splash mark.
fn draw_maxos_mark(s: &mut Surface<'_>, size: Size, dark: bool) {
    let (w, h) = (size.w as f32, size.h as f32);
    let side = w.min(h) * 0.34;
    if side < 16.0 {
        return;
    }
    let ox = w * 0.54 - side * 0.5;
    let oy = h * 0.45 - side * 0.5;
    let pt = |gx: f32, gy: f32| (ox + gx * (side / 256.0), oy + gy * (side / 256.0));
    let (nx, ny) = pt(128.0, 160.0);

    let node_glow = if dark {
        Color::rgba(60, 242, 208, 42)
    } else {
        Color::rgba(20, 168, 152, 36)
    };
    glow(s, nx, ny, side * 0.42, side * 0.42, node_glow);

    let mut c = s.canvas();
    let mut p = Path::new();
    let (x0, y0) = pt(52.0, 212.0);
    let (x1, y1) = pt(52.0, 84.0);
    let (x2, y2) = pt(128.0, 160.0);
    let (x3, y3) = pt(204.0, 44.0);
    let (x4, y4) = pt(204.0, 212.0);
    p.move_to(x0, y0);
    p.line_to(x1, y1);
    p.line_to(x2, y2);
    p.line_to(x3, y3);
    p.line_to(x4, y4);

    let stroke_w = (side * (22.0 / 256.0)).max(2.0);
    let mark_color = if dark {
        Color::rgba(210, 238, 236, 20)
    } else {
        Color::rgba(16, 78, 82, 22)
    };
    c.stroke_path(&p, stroke_w, mark_color);

    let ring_r = side * (36.0 / 256.0);
    let core_r = side * (16.0 / 256.0);
    let ring_color = if dark {
        Color::rgba(60, 242, 208, 48)
    } else {
        Color::rgba(20, 158, 144, 52)
    };
    let core_color = if dark {
        Color::rgba(60, 242, 208, 130)
    } else {
        Color::rgba(20, 168, 152, 115)
    };
    c.stroke_circle(nx, ny, ring_r, (side * 0.012).max(1.2), ring_color);
    c.fill_circle(nx, ny, core_r, core_color);
}

/// Renders the default MaxOS wallpaper.
#[allow(dead_code)]
pub(crate) fn wallpaper(size: Size, dark: bool) -> Surface<'static> {
    wallpaper_style(size, dark, 0)
}

/// Renders one of the 4 MaxOS wallpaper presets (`0`: MaxOS, `1`: Waves, `2`: Aurora,
/// `3`: Minimal) with ordered dithering against 8-bit banding.
pub(crate) fn wallpaper_style(size: Size, dark: bool, style: u8) -> Surface<'static> {
    let mut s = Surface::new(size.w, size.h);
    let (w, h) = (size.w as f32, size.h as f32);
    let full = Rect::new(0, 0, size.w, size.h);
    if dark {
        let stops = match style {
            2 => [
                GradientStop::new(0.0, Color::hex(0x09131C)),
                GradientStop::new(0.5, Color::hex(0x10182B)),
                GradientStop::new(1.0, Color::hex(0x091118)),
            ],
            3 => [
                GradientStop::new(0.0, Color::hex(0x0C1116)),
                GradientStop::new(0.55, Color::hex(0x0F161C)),
                GradientStop::new(1.0, Color::hex(0x0B1014)),
            ],
            _ => [
                GradientStop::new(0.0, Color::hex(0x0B0F14)),
                GradientStop::new(0.55, Color::hex(0x0E1A22)),
                GradientStop::new(1.0, Color::hex(0x081218)),
            ],
        };
        s.canvas().fill_gradient(full, &LinearGradient::vertical(full, &stops));
        if style != 3 {
            glow(&mut s, w * 0.16, h * 0.86, w * 0.52, h * 0.52, Color::rgba(40, 180, 162, 76));
            glow(&mut s, w * 0.86, h * 0.14, w * 0.48, h * 0.56, Color::rgba(124, 92, 255, if style == 2 { 88 } else { 58 }));
        }
        if style == 0 {
            draw_maxos_mark(&mut s, size, true);
        }
        if style == 0 || style == 1 {
            let mut c = s.canvas();
            wave(&mut c, size, h * 0.66, h * 0.032, 0.0, h * 0.5, Color::rgba(60, 242, 208, 14));
            wave(&mut c, size, h * 0.76, h * 0.028, 2.3, h * 0.4, Color::rgba(60, 242, 208, 18));
            wave(&mut c, size, h * 0.86, h * 0.024, 4.1, h * 0.3, Color::rgba(4, 12, 18, 95));
        }
    } else {
        let stops = match style {
            2 => [
                GradientStop::new(0.0, Color::hex(0xE8F1F8)),
                GradientStop::new(0.55, Color::hex(0xDCEAF2)),
                GradientStop::new(1.0, Color::hex(0xD2E2EE)),
            ],
            3 => [
                GradientStop::new(0.0, Color::hex(0xEFF5F6)),
                GradientStop::new(0.55, Color::hex(0xE8F0F1)),
                GradientStop::new(1.0, Color::hex(0xE1ECEE)),
            ],
            _ => [
                GradientStop::new(0.0, Color::hex(0xECF4F5)),
                GradientStop::new(0.6, Color::hex(0xDFEEEE)),
                GradientStop::new(1.0, Color::hex(0xCFE4E2)),
            ],
        };
        s.canvas().fill_gradient(full, &LinearGradient::vertical(full, &stops));
        if style != 3 {
            glow(&mut s, w * 0.84, h * 0.08, w * 0.5, h * 0.55, Color::rgba(255, 255, 255, 200));
            glow(&mut s, w * 0.12, h * 0.94, w * 0.55, h * 0.5, Color::rgba(46, 187, 170, 96));
            glow(&mut s, w * 0.94, h * 0.94, w * 0.45, h * 0.45, Color::rgba(247, 232, 208, 140));
        }
        if style == 0 {
            draw_maxos_mark(&mut s, size, false);
        }
        if style == 0 || style == 1 {
            let mut c = s.canvas();
            wave(&mut c, size, h * 0.64, h * 0.032, 0.0, h * 0.5, Color::rgba(255, 255, 255, 65));
            wave(&mut c, size, h * 0.74, h * 0.028, 2.3, h * 0.4, Color::rgba(20, 140, 128, 28));
            wave(&mut c, size, h * 0.85, h * 0.024, 4.1, h * 0.3, Color::rgba(10, 110, 100, 32));
        }
    }
    // Ordered dither (±1 level) hides 8-bit gradient banding on large calm areas.
    const BAYER: [i32; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let stride = s.stride();
    for (y, row) in s.pixels_mut().chunks_mut(stride.max(1)).enumerate() {
        // Per column of the 4×4 pattern: what each channel gains, (d + 4) / 8 for d = -8..7
        // (0 or 1), saturating at 255.
        let inc: [u32; 4] = core::array::from_fn(|i| ((BAYER[(y & 3) * 4 + i] - 8 + 4) / 8) as u32 * 0x01_0101);
        let (chunks, rest) = row.as_chunks_mut::<4>();
        for c in chunks {
            for (p, &i) in c.iter_mut().zip(&inc) {
                *p = dither_px(*p, i);
            }
        }
        for (p, &i) in rest.iter_mut().zip(&inc) {
            *p = dither_px(*p, i);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtract_covers_difference() {
        let a = Rect::new(0, 0, 100, 80);
        let b = Rect::new(20, 10, 30, 200);
        let mut out = [Rect::EMPTY; 4];
        let n = subtract(a, b, &mut out);
        let area: u64 = out[..n].iter().map(|r| r.area()).sum();
        assert_eq!(area, a.area() - a.intersect(&b).area());
        for r in &out[..n] {
            assert!(a.contains_rect(r) && !r.intersects(&b));
        }
        assert_eq!(subtract(a, Rect::new(500, 0, 1, 1), &mut out), 1);
        assert_eq!(subtract(a, a, &mut out), 0);
    }

    #[test]
    fn dither_px_is_a_saturating_add() {
        for v in [0u32, 1, 2, 127, 128, 254, 255] {
            for a in [0u8, 1] {
                for (r, g, b, al) in [(v, 255 - v, v / 2, 0), (255, v, 255, 255), (v, v, v, 7)] {
                    let p = al << 24 | r << 16 | g << 8 | b;
                    let want = u32::from_le_bytes([(b as u8).saturating_add(a), (g as u8).saturating_add(a), (r as u8).saturating_add(a), 0xFF]);
                    assert_eq!(dither_px(p, a as u32 * 0x01_0101), want, "{p:08x} +{a}");
                }
            }
        }
    }

    #[test]
    fn wallpaper_is_opaque_and_deterministic() {
        let a = wallpaper(Size::new(64, 40), false);
        let b = wallpaper(Size::new(64, 40), false);
        assert_eq!(a.pixels(), b.pixels());
        assert!(a.pixels().iter().all(|p| p >> 24 == 255));
        let d = wallpaper(Size::new(64, 40), true);
        assert!(d.pixels().iter().all(|p| p >> 24 == 255));
    }
}

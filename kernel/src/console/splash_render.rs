//! Boot splash renderer (B1, S1): the MaxOS mark, a pulsing node and a progress bar.
//!
//! Pure integer drawing on an XRGB8888 pixel buffer: no SSE, no floats, no allocation, no
//! globals. It knows nothing about the kernel, so it is tested on the host:
//! `rustc --edition 2021 --test kernel/src/console/splash_render.rs -o /tmp/splash_test && /tmp/splash_test`
//!
//! Design: `docs/branding/maxos-splash-mock.svg` and `MaxOS_PROYECTO.md` sec. 6b. The mark lives on
//! a 256x256 grid; every grid coordinate below is multiplied by 256 ("g8") for sub-pixel maths.

// ---- palette (0x00RRGGBB) -------------------------------------------------------------------
pub const BG: u32 = 0x000B_0F14;
pub const MINT: u32 = 0x003C_F2D0;
pub const TRACK: u32 = 0x001A_2230;
const VIOLET: (i64, i64, i64) = (0x7C, 0x5C, 0xFF);
const MAGENTA: (i64, i64, i64) = (0xFF, 0x3D, 0xA5);

// ---- geometry on the 256 grid ---------------------------------------------------------------
/// The "M": left stem, valley (the node), taller right peak, right stem.
const POINTS: [(i64, i64); 5] = [(52, 212), (52, 84), (128, 160), (204, 44), (204, 212)];
const STROKE_R: i64 = 13; // half of the 26-wide stroke
const NODE: (i64, i64) = (128, 160);
const CUT_R: i64 = 31; // background-coloured cut-out around the node
const CORE_R: i64 = 21;
const RING_FROM: i64 = 34; // pulse ring radius at phase 0 ...
const RING_TO: i64 = 56; // ... and at phase 255
const RING_HALF: i64 = 3; // half of the ring's 3-wide line, in g8/2 (1.5 grid units)
const RING_ALPHA: i64 = 90; // of 256, at phase 0
const GRAD_TOP: i64 = 31; // gradient spans the stroke's vertical extent
const GRAD_BOTTOM: i64 = 225;

/// Pixel buffer. `stride` is in pixels (not bytes) and may exceed `width`.
pub struct Surface<'a> {
    pub px: &'a mut [u32],
    pub width: usize,
    pub height: usize,
    pub stride: usize,
}

impl Surface<'_> {
    /// Writes a pixel; anything outside the surface or the slice is ignored (never panics).
    fn put(&mut self, x: usize, y: usize, c: u32) {
        if x < self.width && y < self.height {
            if let Some(p) = self.px.get_mut(y * self.stride + x) {
                *p = c;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Square box holding the 256x256 grid of the mark.
    pub mark: Rect,
    /// Progress bar track.
    pub bar: Rect,
}

/// Screen fractions (1920x1080 reference): mark side `0.35 h`, centred at `y = 0.40 h`; bar
/// `0.25 w` wide, `max(4, h/180)` tall, at `y = 0.77 h`.
pub fn layout(width: usize, height: usize) -> Layout {
    let side = (height * 35 / 100).min(width).max(1);
    let mark = Rect {
        x: (width - side) / 2,
        y: (height * 40 / 100).saturating_sub(side / 2),
        w: side,
        h: side,
    };
    let bw = (width / 4).max(1);
    let bh = (height / 180).max(4);
    let bar = Rect {
        x: (width - bw) / 2,
        y: (height * 77 / 100).min(height.saturating_sub(bh)),
        w: bw,
        h: bh,
    };
    Layout { mark, bar }
}

/// Region the pulse animation touches (node plus the largest ring); redrawing only this per
/// frame is much cheaper than the whole mark.
pub fn pulse_rect(width: usize, height: usize) -> Rect {
    let l = layout(width, height).mark;
    let half = (RING_TO + 2) as usize * l.w / 256 + 2;
    let cx = l.x + NODE.0 as usize * l.w / 256;
    let cy = l.y + NODE.1 as usize * l.w / 256;
    let x = cx.saturating_sub(half).max(l.x);
    let y = cy.saturating_sub(half).max(l.y);
    let r = (cx + half).min(l.x + l.w);
    let b = (cy + half).min(l.y + l.h);
    Rect { x, y, w: r.saturating_sub(x), h: b.saturating_sub(y) }
}

// ---- integer helpers --------------------------------------------------------------------------

/// Floor of the square root.
pub fn isqrt(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    // Dec. 155: start at a power of two >= sqrt(n), so Newton needs a few divisions, not dozens.
    let mut x = 1u64 << ((65 - n.leading_zeros()) / 2);
    let mut y = (x + n / x) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Squared distance from (px,py) to the segment a-b (all in g8).
fn seg_d2(px: i64, py: i64, a: (i64, i64), b: (i64, i64)) -> i64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = (px - a.0) * dx + (py - a.1) * dy;
    let (qx, qy) = if len2 == 0 || t <= 0 {
        a
    } else if t >= len2 {
        b
    } else {
        (a.0 + dx * t / len2, a.1 + dy * t / len2)
    };
    let (ex, ey) = (px - qx, py - qy);
    ex * ex + ey * ey
}

/// Anti-aliasing coverage 0..=256 of a shape of radius `r` at distance `d`, for a pixel `pw` wide.
fn cov(r: i64, d: i64, pw: i64) -> i64 {
    ((r - d) * 256 / pw + 128).clamp(0, 256)
}

/// `dst` towards `src` by `a`/256 per channel.
fn mix(dst: u32, src: u32, a: i64) -> u32 {
    if a <= 0 {
        return dst;
    }
    if a >= 256 {
        return src;
    }
    let ch = |s: u32| {
        let (d, c) = (((dst >> s) & 0xff) as i64, ((src >> s) & 0xff) as i64);
        (((d * (256 - a) + c * a + 128) >> 8) as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

fn lerp_color(t: i64) -> u32 {
    let t = t.clamp(0, 255);
    let c = |v: i64, m: i64| (v + (m - v) * t / 255) as u32;
    (c(VIOLET.0, MAGENTA.0) << 16) | (c(VIOLET.1, MAGENTA.1) << 8) | c(VIOLET.2, MAGENTA.2)
}

/// One pixel of the mark at grid position (gx, gy) (g8), `pw` = pixel size in g8.
fn mark_pixel(gx: i64, gy: i64, pw: i64, phase: i64) -> u32 {
    let mut c = BG;
    // Strokes: union of round-capped capsules = nearest segment.
    let mut best = i64::MAX;
    for i in 0..4 {
        let a = (POINTS[i].0 * 256, POINTS[i].1 * 256);
        let b = (POINTS[i + 1].0 * 256, POINTS[i + 1].1 * 256);
        best = best.min(seg_d2(gx, gy, a, b));
    }
    let r = STROKE_R * 256;
    if best <= (r + pw) * (r + pw) {
        let a = cov(r, isqrt(best as u64) as i64, pw);
        if a > 0 {
            let t = (gy - GRAD_TOP * 256) * 255 / ((GRAD_BOTTOM - GRAD_TOP) * 256);
            c = mix(c, lerp_color(t), a);
        }
    }
    // Node: cut-out, core, pulse ring.
    let (dx, dy) = (gx - NODE.0 * 256, gy - NODE.1 * 256);
    let dn = isqrt((dx * dx + dy * dy) as u64) as i64;
    c = mix(c, BG, cov(CUT_R * 256, dn, pw));
    c = mix(c, MINT, cov(CORE_R * 256, dn, pw));
    let ring_a = RING_ALPHA * (255 - phase) / 255;
    if ring_a > 0 {
        let ring_r = (RING_FROM * 256) + (RING_TO - RING_FROM) * 256 * phase / 255;
        let a = cov(RING_HALF * 128, (dn - ring_r).abs(), pw) * ring_a / 256;
        c = mix(c, MINT, a);
    }
    c
}

// ---- drawing ----------------------------------------------------------------------------------

/// Fills the whole surface with the background.
pub fn clear(s: &mut Surface) {
    for y in 0..s.height {
        for x in 0..s.width {
            s.put(x, y, BG);
        }
    }
}

/// Draws the part of the mark inside `area`. `phase` 0..=255 is the pulse (0 = ring close to the
/// node and visible, 255 = ring wide and faded out).
pub fn draw_mark_in(s: &mut Surface, area: Rect, phase: u32) {
    let m = layout(s.width, s.height).mark;
    let side = m.w as i64;
    let pw = 65536 / side.max(1);
    let phase = phase.min(255) as i64;
    let x1 = (area.x + area.w).min(m.x + m.w).min(s.width);
    let y1 = (area.y + area.h).min(m.y + m.h).min(s.height);
    for y in area.y.max(m.y)..y1 {
        let gy = (2 * (y - m.y) as i64 + 1) * 32768 / side;
        for x in area.x.max(m.x)..x1 {
            let gx = (2 * (x - m.x) as i64 + 1) * 32768 / side;
            s.put(x, y, mark_pixel(gx, gy, pw, phase));
        }
    }
}

/// The whole mark.
pub fn draw_mark(s: &mut Surface, phase: u32) {
    let m = layout(s.width, s.height).mark;
    draw_mark_in(s, m, phase);
}

/// Only the node and its ring (one animation frame).
pub fn draw_pulse(s: &mut Surface, phase: u32) {
    let r = pulse_rect(s.width, s.height);
    let m = layout(s.width, s.height).mark;
    let side = m.w as i64;
    let pw = 65536 / side.max(1);
    let phase = phase.min(255) as i64;
    // Dec. 155: only the annulus the ring travels changes between frames.
    let (lo, hi) = ((RING_FROM - 3) * 256, (RING_TO + 3) * 256);
    for y in r.y..(r.y + r.h).min(s.height) {
        let gy = (2 * (y - m.y) as i64 + 1) * 32768 / side;
        for x in r.x..(r.x + r.w).min(s.width) {
            let gx = (2 * (x - m.x) as i64 + 1) * 32768 / side;
            let (dx, dy) = (gx - NODE.0 * 256, gy - NODE.1 * 256);
            let d2 = dx * dx + dy * dy;
            if d2 >= lo * lo && d2 <= hi * hi {
                s.put(x, y, mark_pixel(gx, gy, pw, phase));
            }
        }
    }
}

/// Coverage 0..=256 of a capsule (the rounded bar) at pixel (x, y), by 4x4 sub-sampling.
fn capsule_cov(x: usize, y: usize, b: Rect) -> i64 {
    let r8 = b.h as i64 * 4;
    let cy8 = b.y as i64 * 8 + r8;
    let xl = b.x as i64 * 8 + r8;
    let xr = (b.x + b.w) as i64 * 8 - r8;
    let mut hits = 0;
    for j in 0..4 {
        for i in 0..4 {
            let sx = x as i64 * 8 + 2 * i + 1;
            let sy = y as i64 * 8 + 2 * j + 1;
            let dx = if sx < xl { xl - sx } else if sx > xr { sx - xr } else { 0 };
            let dy = sy - cy8;
            if dx * dx + dy * dy <= r8 * r8 {
                hits += 1;
            }
        }
    }
    hits * 16
}

/// The progress bar, `per_mille` 0..=1000 filled.
pub fn draw_bar(s: &mut Surface, per_mille: u32) {
    let b = layout(s.width, s.height).bar;
    let fill = b.w * per_mille.min(1000) as usize / 1000;
    for y in b.y..(b.y + b.h).min(s.height) {
        for x in b.x..(b.x + b.w).min(s.width) {
            let a = capsule_cov(x, y, b);
            let rel = x - b.x;
            let c = if rel < fill {
                lerp_color(rel as i64 * 255 / (b.w as i64 - 1).max(1))
            } else {
                TRACK
            };
            s.put(x, y, mix(BG, c, a));
        }
    }
}

/// Background, mark and bar in one go (the first frame).
pub fn draw_all(s: &mut Surface, phase: u32, per_mille: u32) {
    clear(s);
    draw_mark(s, phase);
    draw_bar(s, per_mille);
}

// ---- tests (host only) -------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    const W: usize = 1920;
    const H: usize = 1080;

    fn frame(w: usize, h: usize, phase: u32, pm: u32) -> Vec<u32> {
        let mut px = vec![0xDEAD_BEEF; w * h];
        let mut s = Surface { px: &mut px, width: w, height: h, stride: w };
        draw_all(&mut s, phase, pm);
        px
    }

    /// Pixel at a point of the mark's 256 grid.
    fn at_grid(px: &[u32], gx: usize, gy: usize) -> u32 {
        let m = layout(W, H).mark;
        px[(m.y + gy * m.w / 256) * W + m.x + gx * m.w / 256]
    }

    #[test]
    fn isqrt_is_the_floor_sqrt() {
        for n in 0..70_000u64 {
            let r = isqrt(n);
            assert!(r * r <= n && (r + 1) * (r + 1) > n, "n={n} r={r}");
        }
        assert_eq!(isqrt(4_294_967_296), 65_536);
        assert_eq!(isqrt(u64::from(u32::MAX) * u64::from(u32::MAX)), u64::from(u32::MAX));
    }

    #[test]
    fn layout_matches_the_design_at_1080p() {
        let l = layout(W, H);
        assert_eq!(l.mark.w, 378);
        assert_eq!(l.mark.x, (1920 - 378) / 2);
        assert_eq!(l.bar, Rect { x: 720, y: 831, w: 480, h: 6 });
    }

    #[test]
    fn everything_stays_inside_the_surface_for_common_modes() {
        for (w, h) in [(640, 480), (800, 600), (1024, 768), (1366, 768), (1920, 1080), (3840, 2160), (64, 48), (8, 8)] {
            let l = layout(w, h);
            assert!(l.mark.x + l.mark.w <= w && l.mark.y + l.mark.h <= h, "mark {w}x{h}");
            assert!(l.bar.x + l.bar.w <= w && l.bar.y + l.bar.h <= h, "bar {w}x{h}");
            let p = pulse_rect(w, h);
            assert!(p.x + p.w <= w && p.y + p.h <= h, "pulse {w}x{h}");
            let f = frame(w, h, 100, 500); // must not panic
            assert_eq!(f.len(), w * h);
        }
    }

    #[test]
    fn padding_between_rows_is_never_written() {
        let (w, h, stride) = (320, 200, 352);
        let mut px = vec![0xCAFE_F00D; stride * h];
        let mut s = Surface { px: &mut px, width: w, height: h, stride };
        draw_all(&mut s, 40, 300);
        for y in 0..h {
            for x in w..stride {
                assert_eq!(px[y * stride + x], 0xCAFE_F00D, "padding touched at {x},{y}");
            }
        }
    }

    #[test]
    fn a_short_buffer_does_not_panic() {
        let mut px = vec![0u32; 1000];
        let mut s = Surface { px: &mut px, width: W, height: H, stride: W };
        draw_all(&mut s, 0, 1000);
    }

    #[test]
    fn corners_are_background_and_the_mark_is_drawn() {
        let f = frame(W, H, 0, 0);
        for (x, y) in [(0, 0), (W - 1, 0), (0, H - 1), (W - 1, H - 1), (W / 2, H - 5)] {
            assert_eq!(f[y * W + x], BG, "pixel {x},{y}");
        }
        assert_ne!(at_grid(&f, 52, 150), BG, "left stem");
        assert_ne!(at_grid(&f, 204, 150), BG, "right stem");
        assert_ne!(at_grid(&f, 160, 102), BG, "right diagonal");
        assert_eq!(at_grid(&f, 5, 5), BG, "outside the strokes");
        assert_eq!(at_grid(&f, 128, 30), BG, "above the valley");
    }

    #[test]
    fn the_right_peak_is_taller_than_the_left_one() {
        let f = frame(W, H, 0, 0);
        // Between y=44 and y=84 only the right stem exists.
        assert_ne!(at_grid(&f, 204, 60), BG);
        assert_eq!(at_grid(&f, 52, 60), BG);
    }

    #[test]
    fn node_is_mint_inside_a_background_cutout() {
        let f = frame(W, H, 0, 0);
        assert_eq!(at_grid(&f, 128, 160), MINT);
        // 26 grid units from the node: past the core (21), inside the cut-out (31), where a stroke
        // would otherwise be.
        assert_eq!(at_grid(&f, 128 + 26, 160), BG);
        assert_eq!(at_grid(&f, 128 - 26, 160), BG);
    }

    #[test]
    fn gradient_goes_from_violet_to_magenta_top_to_bottom() {
        let f = frame(W, H, 0, 0);
        let (top, bottom) = (at_grid(&f, 204, 60), at_grid(&f, 204, 205));
        let red = |c: u32| (c >> 16) & 0xff;
        let blue = |c: u32| c & 0xff;
        assert!(red(top) < red(bottom), "{top:06x} {bottom:06x}");
        assert!(blue(top) > blue(bottom), "{top:06x} {bottom:06x}");
        assert!(red(top) < 0xA0 && red(bottom) > 0xE0);
    }

    #[test]
    fn pulse_only_changes_pixels_inside_its_rect() {
        let (a, b) = (frame(W, H, 0, 0), frame(W, H, 255, 0));
        let p = pulse_rect(W, H);
        let mut changed = 0;
        for y in 0..H {
            for x in 0..W {
                if a[y * W + x] != b[y * W + x] {
                    changed += 1;
                    assert!(
                        x >= p.x && x < p.x + p.w && y >= p.y && y < p.y + p.h,
                        "pixel {x},{y} changed outside {p:?}"
                    );
                }
            }
        }
        assert!(changed > 100, "the pulse should be visible ({changed} pixels)");
    }

    #[test]
    fn redrawing_the_pulse_equals_a_full_redraw() {
        let mut a = frame(W, H, 0, 400);
        {
            let mut s = Surface { px: &mut a, width: W, height: H, stride: W };
            draw_pulse(&mut s, 180);
        }
        assert_eq!(a, frame(W, H, 180, 400));
    }

    #[test]
    fn the_ring_fades_out_at_the_end_of_the_cycle() {
        let (a, b) = (frame(W, H, 255, 0), frame(W, H, 254, 0));
        let diff = a.iter().zip(&b).filter(|(x, y)| x != y).count();
        assert!(diff < 2000, "{diff}"); // almost invisible, continuous with the next cycle
        // At the end the ring has alpha 0: the frame equals one drawn without any ring pixels at r=56.
        let ring_px = at_grid(&a, 128 + 56, 160);
        assert_eq!(ring_px, BG);
    }

    #[test]
    fn bar_fill_follows_progress() {
        let b = layout(W, H).bar;
        let mid = b.y + b.h / 2;
        // Count fill-coloured pixels in the straight part of the bar (the rounded tips are
        // anti-aliased blends, neither track nor fill).
        let (from, to) = (b.x + b.h, b.x + b.w - b.h);
        let count = |pm: u32| {
            let f = frame(W, H, 0, pm);
            (from..to).filter(|&x| f[mid * W + x] != TRACK).count()
        };
        assert_eq!(count(0), 0, "empty bar is only track");
        let (c250, c500, c1000) = (count(250), count(500), count(1000));
        assert!(c250 < c500 && c500 < c1000, "{c250} {c500} {c1000}");
        assert!((c500 as i64 - (240 - b.h as i64)).abs() <= 4, "half of 480 px, got {c500}");
        assert_eq!(c1000, to - from, "full bar");
        // Left of the fill edge is gradient, right of it is the track.
        let f = frame(W, H, 0, 500);
        assert_ne!(f[mid * W + b.x + 100], TRACK);
        assert_eq!(f[mid * W + b.x + 400], TRACK);
    }

    #[test]
    fn bar_ends_are_rounded() {
        let b = layout(W, H).bar;
        let f = frame(W, H, 0, 0);
        assert_eq!(f[b.y * W + b.x], BG, "top-left corner cut off");
        assert_ne!(f[(b.y + b.h / 2) * W + b.x + b.h], BG, "body present");
    }

    #[test]
    fn progress_values_above_1000_are_clamped() {
        assert_eq!(frame(640, 480, 0, 5000), frame(640, 480, 0, 1000));
    }

    #[test]
    fn rendering_is_deterministic() {
        assert_eq!(frame(800, 600, 77, 123), frame(800, 600, 77, 123));
    }

    /// `SPLASH_DUMP=/tmp/splash.ppm cargo/rustc test dump -- --ignored` writes the 1080p frame.
    #[test]
    #[ignore]
    fn dump_ppm() {
        let Ok(path) = std::env::var("SPLASH_DUMP") else { return };
        let f = frame(W, H, 20, 620);
        let mut out = std::format!("P6\n{W} {H}\n255\n").into_bytes();
        for p in f {
            out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
        }
        std::fs::write(path, out).unwrap();
    }
}

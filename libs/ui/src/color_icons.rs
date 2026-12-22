//! Colour desktop icons (step C1).
//!
//! The monochrome line icons of `maxos_ui::Icon` are masks: one channel, tinted when drawn.
//! These are the opposite: small layered vector illustrations (flat fills plus one shared
//! "sheen" overlay that gives them volume) rasterized **once per (icon, size)** into a
//! premultiplied ARGB [`Surface`] and blitted afterwards, so drawing one costs a single blit.
//!
//! Art lives on a 64-unit grid and scales with the requested pixel size, so it follows the UI
//! scale exactly like the line icons do. Icons without colour art make [`ColorIcons::draw_centered`]
//! return `false` and the caller falls back to the white line icon.

use alloc::vec::Vec;
use core::f32::consts::FRAC_PI_4;

use maxos_gfx::{blend_over, mul_alpha, BlitMode, Canvas, Color, Mask, Path, Point, Rasterizer, Rect, Surface, Transform};

use crate::icons::Icon;

/// Side of the art grid.
const GRID: f32 = 64.0;
/// Cached surfaces kept before the cache is flushed (a scale change leaves old sizes behind).
const MAX_ENTRIES: usize = 48;

/// How a filled layer is painted.
#[derive(Clone, Copy)]
enum Paint {
    /// One flat colour.
    Solid(Color),
    /// Volume overlay: white fading out over the top half, black fading in over the bottom
    /// half. Painted over a flat fill it reads as a soft top-to-bottom gradient.
    Sheen,
}

/// One drawing operation, in grid units.
enum Layer {
    /// Fill a path (non-zero rule).
    Fill(Path, Paint),
    /// Soft black shadow: path, blur in grid units, alpha.
    Shadow(Path, f32, u8),
    /// Round-capped stroke: path, width in grid units, colour.
    Stroke(Path, f32, Color),
}

// ---------------------------------------------------------------------------------------------
// Small path helpers

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let mut p = Path::new();
    p.rounded_rect(x, y, w, h, r);
    p
}

fn circle(cx: f32, cy: f32, r: f32) -> Path {
    let mut p = Path::new();
    p.circle(cx, cy, r);
    p
}

fn line_path(pts: &[(f32, f32)]) -> Path {
    let mut p = Path::new();
    for (i, &(x, y)) in pts.iter().enumerate() {
        if i == 0 {
            p.move_to(x, y);
        } else {
            p.line_to(x, y);
        }
    }
    p
}

/// `path` rotated by `radians` (clockwise on screen) around `(cx, cy)`.
fn rotated(path: &Path, radians: f32, cx: f32, cy: f32) -> Path {
    let xf = Transform::translate(-cx, -cy).then(&Transform::rotate(radians)).then(&Transform::translate(cx, cy));
    let mut out = Path::new();
    out.append(path, &xf);
    out
}

fn fill(out: &mut Vec<Layer>, p: Path, c: Color) {
    out.push(Layer::Fill(p, Paint::Solid(c)));
}

fn sheen(out: &mut Vec<Layer>, p: Path) {
    out.push(Layer::Fill(p, Paint::Sheen));
}

/// The soft ground shadow every icon sits on.
fn ground(out: &mut Vec<Layer>, rx: f32) {
    let mut p = Path::new();
    p.ellipse(32.0, 59.0, rx, 3.5);
    out.push(Layer::Shadow(p, 3.0, 110));
}

// ---------------------------------------------------------------------------------------------
// The art

/// Returns `true` if `icon` has a colour illustration.
pub fn has_color_icon(icon: Icon) -> bool {
    matches!(
        icon,
        Icon::Folder
            | Icon::User
            | Icon::Computer
            | Icon::Trash
            | Icon::File
            | Icon::FileText
            | Icon::Image
            | Icon::Terminal
            | Icon::Settings
            | Icon::Calculator
            | Icon::Cpu
            | Icon::Info
            | Icon::Star
            | Icon::Edit
            | Icon::Grid
            | Icon::Globe
    )
}

/// Appends the layers of `icon` (bottom to top). `full` selects the Trash with papers in it.
fn build(icon: Icon, full: bool, out: &mut Vec<Layer>) {
    match icon {
        Icon::Folder => {
            ground(out, 25.0);
            let mut back = Path::new();
            back.move_to(6.0, 19.0)
                .line_to(6.0, 14.0)
                .quad_to(6.0, 9.0, 11.0, 9.0)
                .line_to(24.0, 9.0)
                .line_to(29.0, 15.0)
                .line_to(53.0, 15.0)
                .quad_to(58.0, 15.0, 58.0, 20.0)
                .line_to(58.0, 49.0)
                .quad_to(58.0, 54.0, 53.0, 54.0)
                .line_to(11.0, 54.0)
                .quad_to(6.0, 54.0, 6.0, 49.0)
                .close();
            fill(out, back, Color::hex(0xC98A1B));
            fill(out, rr(4.0, 24.0, 56.0, 32.0, 5.0), Color::hex(0xF6C453));
            sheen(out, rr(4.0, 24.0, 56.0, 32.0, 5.0));
            fill(out, rr(9.0, 26.0, 46.0, 1.6, 0.8), Color::rgba(255, 255, 255, 140));
        }
        Icon::User => {
            ground(out, 25.0);
            let mut back = Path::new();
            back.move_to(6.0, 19.0)
                .line_to(6.0, 14.0)
                .quad_to(6.0, 9.0, 11.0, 9.0)
                .line_to(24.0, 9.0)
                .line_to(29.0, 15.0)
                .line_to(53.0, 15.0)
                .quad_to(58.0, 15.0, 58.0, 20.0)
                .line_to(58.0, 49.0)
                .quad_to(58.0, 54.0, 53.0, 54.0)
                .line_to(11.0, 54.0)
                .quad_to(6.0, 54.0, 6.0, 49.0)
                .close();
            fill(out, back, Color::hex(0x1E5A99));
            fill(out, rr(4.0, 24.0, 56.0, 32.0, 5.0), Color::hex(0x3B8EEA));
            sheen(out, rr(4.0, 24.0, 56.0, 32.0, 5.0));
            fill(out, rr(9.0, 26.0, 46.0, 1.6, 0.8), Color::rgba(255, 255, 255, 140));
            // Distinct user silhouette on the front flap (Windows-style personal folder).
            fill(out, circle(32.0, 35.0, 4.8), Color::rgba(255, 255, 255, 235));
            let mut shoulders = Path::new();
            shoulders
                .move_to(22.5, 50.0)
                .quad_to(22.5, 42.2, 32.0, 42.2)
                .quad_to(41.5, 42.2, 41.5, 50.0)
                .close();
            fill(out, shoulders, Color::rgba(255, 255, 255, 235));
        }
        Icon::Computer => {
            ground(out, 24.0);
            fill(out, rr(6.0, 8.0, 52.0, 36.0, 4.0), Color::hex(0x2B3140));
            fill(out, rr(10.0, 12.0, 44.0, 28.0, 2.0), Color::hex(0x3B8EEA));
            let mut wave = Path::new();
            wave.move_to(10.0, 34.0)
                .quad_to(26.0, 22.0, 54.0, 30.0)
                .line_to(54.0, 38.0)
                .quad_to(54.0, 40.0, 52.0, 40.0)
                .line_to(12.0, 40.0)
                .quad_to(10.0, 40.0, 10.0, 38.0)
                .close();
            fill(out, wave, Color::hex(0x1E6FD0));
            sheen(out, rr(10.0, 12.0, 44.0, 28.0, 2.0));
            let mut neck = Path::new();
            neck.rect(28.0, 44.0, 8.0, 7.0);
            fill(out, neck, Color::hex(0x8A93A3));
            fill(out, rr(18.0, 51.0, 28.0, 5.0, 2.5), Color::hex(0xA7AFBD));
        }
        Icon::Trash => {
            ground(out, 20.0);
            if full {
                let mut a = Path::new();
                a.rect(20.0, 4.0, 14.0, 17.0);
                fill(out, rotated(&a, -0.1745, 27.0, 12.0), Color::hex(0xFFFFFF));
                let mut b = Path::new();
                b.rect(32.0, 3.0, 14.0, 17.0);
                fill(out, rotated(&b, 0.2094, 39.0, 11.0), Color::hex(0xDFE7F5));
            }
            fill(out, rr(12.0, 12.0, 40.0, 5.0, 2.5), Color::hex(0x9AA3B2));
            fill(out, rr(25.0, 8.0, 14.0, 5.0, 2.0), Color::hex(0x7D8695));
            let mut body = Path::new();
            body.move_to(15.0, 19.0)
                .line_to(49.0, 19.0)
                .line_to(46.0, 52.0)
                .quad_to(45.6, 56.0, 41.5, 56.0)
                .line_to(22.5, 56.0)
                .quad_to(18.4, 56.0, 18.0, 52.0)
                .close();
            fill(out, body.clone(), Color::hex(0xB8C0CC));
            sheen(out, body);
            for x in [25.0f32, 31.0, 37.0] {
                fill(out, rr(x, 26.0, 2.5, 24.0, 1.2), Color::rgba(125, 134, 149, 178));
            }
        }
        Icon::File | Icon::FileText => {
            ground(out, 22.0);
            let mut page = Path::new();
            page.move_to(14.0, 6.0)
                .line_to(38.0, 6.0)
                .line_to(52.0, 20.0)
                .line_to(52.0, 54.0)
                .quad_to(52.0, 58.0, 48.0, 58.0)
                .line_to(18.0, 58.0)
                .quad_to(14.0, 58.0, 14.0, 54.0)
                .close();
            fill(out, page.clone(), Color::hex(0xF4F6FA));
            sheen(out, page);
            let mut fold = Path::new();
            fold.move_to(38.0, 6.0).line_to(38.0, 16.0).quad_to(38.0, 20.0, 42.0, 20.0).line_to(52.0, 20.0).close();
            fill(out, fold, Color::hex(0xC9D1E0));
            let ink = Color::hex(0x8A96AD);
            fill(out, rr(20.0, 28.0, 26.0, 2.5, 1.2), ink);
            fill(out, rr(20.0, 35.0, 26.0, 2.5, 1.2), ink);
            if icon == Icon::FileText {
                fill(out, rr(20.0, 42.0, 18.0, 2.5, 1.2), ink);
            }
        }
        Icon::Image => {
            ground(out, 24.0);
            fill(out, rr(8.0, 10.0, 48.0, 42.0, 5.0), Color::hex(0xFFFFFF));
            fill(out, rr(11.0, 13.0, 42.0, 36.0, 3.0), Color::hex(0x7CC4F5));
            fill(out, circle(44.0, 23.0, 5.0), Color::hex(0xFFD25A));
            let mut far = Path::new();
            far.move_to(11.0, 46.0)
                .line_to(24.0, 30.0)
                .line_to(35.0, 41.0)
                .line_to(43.0, 34.0)
                .line_to(53.0, 44.0)
                .line_to(53.0, 46.0)
                .quad_to(53.0, 49.0, 50.0, 49.0)
                .line_to(14.0, 49.0)
                .quad_to(11.0, 49.0, 11.0, 46.0)
                .close();
            fill(out, far, Color::hex(0x4CAF6A));
            let mut near = Path::new();
            near.move_to(11.0, 46.0)
                .line_to(20.0, 38.0)
                .line_to(30.0, 49.0)
                .line_to(14.0, 49.0)
                .quad_to(11.0, 49.0, 11.0, 46.0)
                .close();
            fill(out, near, Color::hex(0x2F8F55));
            sheen(out, rr(11.0, 13.0, 42.0, 36.0, 3.0));
        }
        Icon::Terminal => {
            ground(out, 24.0);
            fill(out, rr(6.0, 10.0, 52.0, 42.0, 6.0), Color::hex(0x1D2330));
            let mut bar = Path::new();
            bar.move_to(6.0, 19.0).line_to(6.0, 16.0).quad_to(6.0, 10.0, 12.0, 10.0).line_to(52.0, 10.0).quad_to(58.0, 10.0, 58.0, 16.0).line_to(58.0, 19.0).close();
            fill(out, bar, Color::hex(0x2F3748));
            fill(out, circle(12.0, 14.5, 1.7), Color::hex(0xFF5F57));
            fill(out, circle(17.5, 14.5, 1.7), Color::hex(0xFEBC2E));
            fill(out, circle(23.0, 14.5, 1.7), Color::hex(0x28C840));
            sheen(out, rr(6.0, 10.0, 52.0, 42.0, 6.0));
            let green = Color::hex(0x3DDC84);
            out.push(Layer::Stroke(line_path(&[(14.0, 28.0), (21.0, 33.0), (14.0, 38.0)]), 3.0, green));
            out.push(Layer::Stroke(line_path(&[(26.0, 40.0), (38.0, 40.0)]), 3.0, green));
        }
        Icon::Settings => {
            ground(out, 22.0);
            for k in 0..8 {
                let tooth = rr(28.0, 7.0, 8.0, 12.0, 2.0);
                fill(out, rotated(&tooth, k as f32 * FRAC_PI_4, 32.0, 32.0), Color::hex(0xAAB4C6));
            }
            fill(out, circle(32.0, 32.0, 18.0), Color::hex(0x8E99AC));
            sheen(out, circle(32.0, 32.0, 18.0));
            fill(out, circle(32.0, 32.0, 8.0), Color::hex(0x3A4354));
            fill(out, circle(32.0, 32.0, 4.5), Color::hex(0x5B6577));
        }
        Icon::Calculator => {
            ground(out, 20.0);
            fill(out, rr(12.0, 6.0, 40.0, 52.0, 6.0), Color::hex(0x2B3140));
            sheen(out, rr(12.0, 6.0, 40.0, 52.0, 6.0));
            fill(out, rr(17.0, 11.0, 30.0, 13.0, 3.0), Color::hex(0x3B8EEA));
            sheen(out, rr(17.0, 11.0, 30.0, 13.0, 3.0));
            for row in 0..3 {
                for col in 0..3 {
                    let x = 17.0 + col as f32 * 10.5;
                    let y = 28.0 + row as f32 * 9.0;
                    let c = if row == 2 && col == 2 {
                        Color::hex(0xF6C453)
                    } else if col == 2 {
                        Color::hex(0x6D788D)
                    } else {
                        Color::hex(0xC9D1E0)
                    };
                    fill(out, rr(x, y, 8.5, 7.0, 2.0), c);
                }
            }
        }
        Icon::Cpu => {
            ground(out, 23.0);
            let pin = Color::hex(0xE5A93C);
            for k in 0..4 {
                let off = 19.0 + k as f32 * 7.5;
                fill(out, rr(off, 6.0, 3.0, 6.0, 1.0), pin);
                fill(out, rr(off, 52.0, 3.0, 6.0, 1.0), pin);
                fill(out, rr(6.0, off, 6.0, 3.0, 1.0), pin);
                fill(out, rr(52.0, off, 6.0, 3.0, 1.0), pin);
            }
            fill(out, rr(12.0, 12.0, 40.0, 40.0, 5.0), Color::hex(0x1F3A3D));
            sheen(out, rr(12.0, 12.0, 40.0, 40.0, 5.0));
            fill(out, rr(18.0, 18.0, 28.0, 28.0, 3.0), Color::hex(0x8E99AC));
            sheen(out, rr(18.0, 18.0, 28.0, 28.0, 3.0));
            out.push(Layer::Stroke(
                line_path(&[(21.0, 33.0), (27.0, 33.0), (30.0, 25.0), (34.0, 40.0), (37.0, 33.0), (43.0, 33.0)]),
                2.5,
                Color::hex(0x3CF2D0),
            ));
        }
        Icon::Info => {
            ground(out, 22.0);
            fill(out, circle(32.0, 32.0, 24.0), Color::hex(0x2C7BE5));
            sheen(out, circle(32.0, 32.0, 24.0));
            fill(out, circle(32.0, 20.0, 3.2), Color::hex(0xFFFFFF));
            fill(out, rr(29.0, 27.0, 6.0, 19.0, 3.0), Color::hex(0xFFFFFF));
        }
        Icon::Star => {
            ground(out, 23.0);
            fill(out, rr(8.0, 8.0, 48.0, 48.0, 12.0), Color::hex(0x6C5CE7));
            sheen(out, rr(8.0, 8.0, 48.0, 48.0, 12.0));
            let mut spark = Path::new();
            spark
                .move_to(32.0, 14.0)
                .quad_to(34.0, 30.0, 50.0, 32.0)
                .quad_to(34.0, 34.0, 32.0, 50.0)
                .quad_to(30.0, 34.0, 14.0, 32.0)
                .quad_to(30.0, 30.0, 32.0, 14.0)
                .close();
            fill(out, spark, Color::hex(0x3CF2D0));
            fill(out, circle(32.0, 32.0, 4.0), Color::hex(0xFFFFFF));
        }
        Icon::Edit => {
            ground(out, 22.0);
            let mut page = Path::new();
            page.move_to(12.0, 8.0)
                .line_to(36.0, 8.0)
                .line_to(48.0, 20.0)
                .line_to(48.0, 52.0)
                .quad_to(48.0, 56.0, 44.0, 56.0)
                .line_to(16.0, 56.0)
                .quad_to(12.0, 56.0, 12.0, 52.0)
                .close();
            fill(out, page.clone(), Color::hex(0xF4F6FA));
            sheen(out, page);
            let ink = Color::hex(0x8A96AD);
            fill(out, rr(18.0, 26.0, 22.0, 2.5, 1.2), ink);
            fill(out, rr(18.0, 33.0, 18.0, 2.5, 1.2), ink);
            fill(out, rr(18.0, 40.0, 14.0, 2.5, 1.2), ink);
            let pencil = rotated(&rr(35.0, 20.0, 9.0, 28.0, 2.0), 0.65, 39.5, 34.0);
            fill(out, pencil, Color::hex(0xF6C453));
            let eraser = rotated(&rr(35.0, 16.0, 9.0, 6.0, 2.0), 0.65, 39.5, 34.0);
            fill(out, eraser, Color::hex(0xFF6B81));
        }
        Icon::Grid => {
            ground(out, 22.0);
            fill(out, rr(10.0, 10.0, 20.0, 20.0, 5.0), Color::hex(0x3CF2D0));
            sheen(out, rr(10.0, 10.0, 20.0, 20.0, 5.0));
            fill(out, rr(34.0, 10.0, 20.0, 20.0, 5.0), Color::hex(0x3B8EEA));
            sheen(out, rr(34.0, 10.0, 20.0, 20.0, 5.0));
            fill(out, rr(10.0, 34.0, 20.0, 20.0, 5.0), Color::hex(0xF6C453));
            sheen(out, rr(10.0, 34.0, 20.0, 20.0, 5.0));
            fill(out, rr(34.0, 34.0, 20.0, 20.0, 5.0), Color::hex(0x7C5CFF));
            sheen(out, rr(34.0, 34.0, 20.0, 20.0, 5.0));
        }
        Icon::Globe => {
            ground(out, 21.0);
            // Deep ocean sphere with 3D sheen
            fill(out, circle(32.0, 31.0, 23.5), Color::hex(0x1E6AE1));
            sheen(out, circle(32.0, 31.0, 23.5));
            // Meridian & latitude lines
            let mut meridian = Path::new();
            meridian.ellipse(32.0, 31.0, 10.5, 22.8);
            out.push(Layer::Stroke(meridian, 2.2, Color::hex(0x88E7F6)));
            out.push(Layer::Stroke(
                line_path(&[(9.5, 31.0), (54.5, 31.0)]),
                2.2,
                Color::hex(0x88E7F6),
            ));
            out.push(Layer::Stroke(
                line_path(&[(13.5, 20.0), (50.5, 20.0)]),
                1.8,
                Color::hex(0x64D4EC),
            ));
            out.push(Layer::Stroke(
                line_path(&[(13.5, 42.0), (50.5, 42.0)]),
                1.8,
                Color::hex(0x64D4EC),
            ));
            // Tilted MaxOS mint orbital ring + glowing node
            let mut orbit = Path::new();
            orbit.ellipse(32.0, 31.0, 26.5, 9.5);
            let ring = rotated(&orbit, -0.46, 32.0, 31.0);
            out.push(Layer::Stroke(ring, 2.8, Color::hex(0x32DFC0)));
            fill(out, circle(51.5, 19.5, 4.4), Color::hex(0x32DFC0));
            sheen(out, circle(51.5, 19.5, 4.4));
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------
// Rendering

/// Paints `mask` (top-left at `at`) onto `surf` with `paint`, source-over.
fn paint_mask(surf: &mut Surface<'_>, mask: &Mask, at: Point, paint: Paint) {
    let (w, h) = (mask.width(), mask.height());
    if w <= 0 || h <= 0 {
        return;
    }
    let (sw, sh, stride) = (surf.width(), surf.height(), surf.stride());
    let data = mask.data();
    let px = surf.pixels_mut();
    for my in 0..h {
        let y = at.y + my;
        if y < 0 || y >= sh {
            continue;
        }
        let src = match paint {
            Paint::Solid(c) => c,
            Paint::Sheen => {
                let t = if h > 1 { my as f32 / (h - 1) as f32 } else { 0.0 };
                if t < 0.5 {
                    Color::rgba(255, 255, 255, ((1.0 - t * 2.0) * 102.0) as u8)
                } else {
                    Color::rgba(0, 0, 0, ((t * 2.0 - 1.0) * 56.0) as u8)
                }
            }
        };
        for mx in 0..w {
            let x = at.x + mx;
            if x < 0 || x >= sw {
                continue;
            }
            let cov = data[(my * w + mx) as usize] as u32;
            if cov == 0 {
                continue;
            }
            let s = mul_alpha(src.0, cov);
            let i = y as usize * stride + x as usize;
            px[i] = blend_over(px[i], s);
        }
    }
}

/// `mask` centred in a copy padded by `pad` on every side, then blurred by `extent`.
fn padded_blur(mask: &Mask, pad: i32, extent: i32) -> Mask {
    let (w, h) = (mask.width() as usize, mask.height() as usize);
    let pad_u = pad.max(0) as usize;
    let mut out = Mask::new((w + 2 * pad_u) as i32, (h + 2 * pad_u) as i32);
    let ow = out.width() as usize;
    {
        let data = out.data_mut();
        for y in 0..h {
            let row = &mask.data()[y * w..(y + 1) * w];
            let o = (y + pad_u) * ow + pad_u;
            data[o..o + w].copy_from_slice(row);
        }
    }
    out.blur(extent);
    out
}

/// Renders `icon` at `size × size` pixels.
fn render(icon: Icon, size: i32, full: bool, raster: &mut Rasterizer) -> Surface<'static> {
    let mut surf = Surface::new(size, size);
    let mut layers = Vec::new();
    build(icon, full, &mut layers);
    let s = size as f32 / GRID;
    let xf = Transform::scale(s, s);
    for layer in &layers {
        match layer {
            Layer::Fill(path, paint) => {
                if let Some((mask, at)) = raster.fill_to_mask(path, &xf) {
                    paint_mask(&mut surf, &mask, at, *paint);
                }
            }
            Layer::Shadow(path, blur, alpha) => {
                if size < 28 {
                    continue;
                }
                if let Some((mask, at)) = raster.fill_to_mask(path, &xf) {
                    let extent = ((*blur * s + 0.5) as i32).max(1);
                    let soft = padded_blur(&mask, extent, extent);
                    let origin = Point::new(at.x - extent, at.y - extent);
                    paint_mask(&mut surf, &soft, origin, Paint::Solid(Color::rgba(0, 0, 0, *alpha)));
                }
            }
            Layer::Stroke(path, width, color) => {
                let mut c = surf.canvas();
                raster.stroke_path(&mut c, path, &xf, (*width * s).max(1.0), *color);
            }
        }
    }
    surf
}

/// Rendered colour icons keyed by (icon, pixel size, trash-full).
#[derive(Default)]
pub struct ColorIcons {
    entries: Vec<(Icon, u16, bool, Surface<'static>)>,
    raster: Rasterizer,
}

impl ColorIcons {
    /// Draws the colour version of `icon` centred in `r`, `size` px square. Returns `false`
    /// (drawing nothing) if the icon has no colour art. `full` only matters for the Trash.
    pub fn draw_centered(&mut self, c: &mut Canvas<'_>, icon: Icon, full: bool, r: Rect, size: i32) -> bool {
        if !has_color_icon(icon) {
            return false;
        }
        let size = size.clamp(8, 256);
        let full = full && icon == Icon::Trash;
        let key = size as u16;
        let idx = match self.entries.iter().position(|(i, s, f, _)| *i == icon && *s == key && *f == full) {
            Some(i) => i,
            None => {
                if self.entries.len() >= MAX_ENTRIES {
                    self.entries.clear();
                }
                let surf = render(icon, size, full, &mut self.raster);
                self.entries.push((icon, key, full, surf));
                self.entries.len() - 1
            }
        };
        let surf = &self.entries[idx].3;
        let at = Point::new(r.x + (r.w - size) / 2, r.y + (r.h - size) / 2);
        c.blit(&surf.view(), surf.bounds(), at, BlitMode::Over);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_color_icon_has_ink_and_stays_premultiplied() {
        let mut r = Rasterizer::new();
        for &icon in Icon::ALL {
            if !has_color_icon(icon) {
                continue;
            }
            for size in [24, 48, 96] {
                let s = render(icon, size, false, &mut r);
                let ink: u32 = s.pixels().iter().map(|&p| p >> 24).sum();
                assert!(ink > 255 * 40, "{icon:?} at {size} has almost no ink");
                for &p in s.pixels() {
                    let a = p >> 24;
                    assert!((p >> 16) & 255 <= a && (p >> 8) & 255 <= a && p & 255 <= a, "{icon:?} at {size}: not premultiplied");
                }
            }
        }
    }

    #[test]
    fn only_the_listed_icons_have_colour_art() {
        assert!(has_color_icon(Icon::Folder) && has_color_icon(Icon::Computer) && has_color_icon(Icon::Trash));
        assert!(has_color_icon(Icon::Calculator) && has_color_icon(Icon::Cpu) && has_color_icon(Icon::Info));
        assert!(!has_color_icon(Icon::Close) && !has_color_icon(Icon::Plus));
    }

    #[test]
    fn full_trash_differs_from_empty() {
        let mut r = Rasterizer::new();
        let empty = render(Icon::Trash, 48, false, &mut r);
        let full = render(Icon::Trash, 48, true, &mut r);
        assert_ne!(empty.pixels(), full.pixels());
    }

    #[test]
    fn cache_reuses_surfaces_and_falls_back() {
        let mut ic = ColorIcons::default();
        let mut s = Surface::new(64, 64);
        let mut c = s.canvas();
        let area = Rect::new(0, 0, 64, 64);
        assert!(ic.draw_centered(&mut c, Icon::Folder, false, area, 48));
        assert!(ic.draw_centered(&mut c, Icon::Folder, false, area, 48));
        assert_eq!(ic.entries.len(), 1);
        assert!(ic.draw_centered(&mut c, Icon::Trash, true, area, 48));
        assert_eq!(ic.entries.len(), 2);
        assert!(!ic.draw_centered(&mut c, Icon::Close, false, area, 48));
        assert_eq!(ic.entries.len(), 2);
    }

    #[test]
    fn odd_sizes_do_not_panic() {
        let mut r = Rasterizer::new();
        for size in [1, 2, 7, 8, 33, 255] {
            for &icon in Icon::ALL {
                if has_color_icon(icon) {
                    let _ = render(icon, size, true, &mut r);
                }
            }
        }
    }
}

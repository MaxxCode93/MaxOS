//! Dibujo de las piezas del mockup «Obsidiana y aurora» (Dec. 218). Las medidas son las
//! del mockup, en unidades lógicas.

use alloc::string::String;
use alloc::vec::Vec;

use aichat::text::{Face, Ink, Layout};
use maxos_gfx::{Color, Font, Path, Point, Rasterizer, Rect, TextStyle, Transform};
use maxos_ui::{CanvasDraw, Theme};

#[derive(Clone, Copy)]
pub enum Glyph {
    None,
    Plus,
    Send,
    Stop,
    Code,
    Bug,
    Book,
    Talk,
    Spark,
}

#[derive(Clone, Copy)]
pub enum Look {
    /// Acento relleno, texto en negrita.
    Primary,
    /// Superficie con borde.
    Outline,
}

#[derive(Clone, Copy)]
pub struct Press {
    pub hover: bool,
    pub down: bool,
    pub enabled: bool,
}

/// El azul «laguna» de los mockups, que no está en la paleta del sistema.
pub fn laguna(t: &Theme) -> Color {
    Color::hex(if t.dark { 0x5AB8F5 } else { 0x1D6495 })
}

fn width(f: &'static Font<'static>, size: f32, s: &str) -> i32 {
    maxos_gfx::measure(&TextStyle::new(f, size, Color::BLACK), s) as i32 + 1
}

/// Texto centrado en vertical en la franja `y..y+h`, recortado con «…» a `max`.
#[allow(clippy::too_many_arguments)]
fn text(
    d: &mut CanvasDraw<'_>,
    f: &'static Font<'static>,
    size: f32,
    color: Color,
    x: i32,
    y: i32,
    h: i32,
    s: &str,
    max: i32,
) {
    let cap = f.cap_height() as f32 * f.scale(size);
    let base = y + ((h as f32 + cap) * 0.5 + 0.5) as i32;
    let st = TextStyle::new(f, size, color);
    maxos_gfx::draw_text_elided(
        &mut d.canvas,
        d.glyphs,
        &st,
        Point::new(x, base),
        s,
        max.max(0) as f32,
    );
}

/// Caja con borde de 1 px.
fn boxed(d: &mut CanvasDraw<'_>, r: Rect, radius: i32, fill: Color, border: Color) {
    let (rad, l) = (d.pxf(radius as f32), d.px(1));
    d.canvas.fill_rounded_rect(r, rad, border);
    d.canvas
        .fill_rounded_rect(r.inset(l, l), (rad - l as f32).max(0.0), fill);
}

/// Icono de línea sobre la rejilla de 24, con los trazados del mockup.
fn glyph(d: &mut CanvasDraw<'_>, g: Glyph, x: i32, y: i32, size: i32, color: Color) {
    let mut p = Path::new();
    match g {
        Glyph::None => return,
        Glyph::Spark => {
            p.move_to(12.0, 3.0)
                .line_to(14.2, 9.8)
                .line_to(21.0, 12.0)
                .line_to(14.2, 14.2)
                .line_to(12.0, 21.0)
                .line_to(9.8, 14.2)
                .line_to(3.0, 12.0)
                .line_to(9.8, 9.8)
                .close();
        }
        Glyph::Plus => {
            p.move_to(12.0, 5.0).line_to(12.0, 19.0);
            p.move_to(5.0, 12.0).line_to(19.0, 12.0);
        }
        Glyph::Send => {
            p.move_to(12.0, 19.0).line_to(12.0, 5.0);
            p.move_to(6.0, 11.0).line_to(12.0, 5.0).line_to(18.0, 11.0);
        }
        Glyph::Stop => {
            p.move_to(7.0, 7.0)
                .line_to(17.0, 7.0)
                .line_to(17.0, 17.0)
                .line_to(7.0, 17.0)
                .close();
        }
        Glyph::Code => {
            p.move_to(8.0, 7.0).line_to(3.0, 12.0).line_to(8.0, 17.0);
            p.move_to(16.0, 7.0).line_to(21.0, 12.0).line_to(16.0, 17.0);
        }
        Glyph::Bug => {
            p.move_to(8.0, 9.0)
                .line_to(16.0, 9.0)
                .line_to(16.0, 15.0)
                .cubic_to(16.0, 17.2, 14.2, 19.0, 12.0, 19.0)
                .cubic_to(9.8, 19.0, 8.0, 17.2, 8.0, 15.0)
                .close();
            p.move_to(9.0, 6.0).line_to(10.0, 8.0);
            p.move_to(15.0, 6.0).line_to(14.0, 8.0);
            p.move_to(4.0, 13.0).line_to(8.0, 13.0);
            p.move_to(16.0, 13.0).line_to(20.0, 13.0);
        }
        Glyph::Book => {
            p.move_to(5.0, 4.0)
                .line_to(18.0, 4.0)
                .line_to(18.0, 20.0)
                .line_to(7.0, 20.0)
                .cubic_to(5.9, 20.0, 5.0, 19.1, 5.0, 18.0)
                .close();
            p.move_to(5.0, 17.0).line_to(18.0, 17.0);
        }
        Glyph::Talk => {
            p.move_to(4.0, 5.0)
                .line_to(20.0, 5.0)
                .line_to(20.0, 16.0)
                .line_to(9.0, 16.0)
                .line_to(4.0, 20.0)
                .close();
        }
    }
    let s = size as f32 / 24.0;
    let xf = Transform::scale(s, s).then(&Transform::translate(x as f32, y as f32));
    Rasterizer::new().stroke_path(&mut d.canvas, &p, &xf, 1.7 * s, color);
}

/// Botón de 44 px con icono opcional y texto, centrado.
pub fn button(
    d: &mut CanvasDraw<'_>,
    bold: &'static Font<'static>,
    under: Color,
    look: Look,
    icon: Glyph,
    label: &str,
    st: Press,
) {
    let c = d.theme.colors;
    let size = d.size();
    let r = Rect::new(0, 0, size.w, size.h);
    d.canvas.clear(under);
    let (mut fill, mut border, mut fg, font) = match look {
        Look::Primary => (c.accent, c.accent, c.on_accent, bold),
        Look::Outline => (c.surface, c.border, c.text, d.theme.fonts.ui),
    };
    if st.enabled && (st.hover || st.down) {
        fill = match look {
            Look::Primary if st.down => c.accent_pressed,
            Look::Primary => c.accent_hover,
            Look::Outline if st.down => c.control_hover,
            Look::Outline => c.control,
        };
        if matches!(look, Look::Primary) {
            border = fill;
        }
    }
    if !st.enabled {
        fill = under.lerp(fill, 115);
        border = under.lerp(border, 115);
        fg = under.lerp(fg, 115);
    }
    boxed(d, r, 8, fill, border);
    let fs = d.theme.font_size;
    let isz = if matches!(icon, Glyph::None) { 0 } else { d.px(16) };
    let gap = if isz == 0 || label.is_empty() { 0 } else { d.px(8) };
    let tw = if label.is_empty() {
        0
    } else {
        width(font, fs, label)
    };
    let x = ((size.w - isz - gap - tw) / 2).max(0);
    glyph(d, icon, x, (size.h - isz) / 2, isz, fg);
    text(d, font, fs, fg, x + isz + gap, 0, size.h, label, size.w - x);
}

/// Rótulo de la lista de conversaciones.
pub fn recent_label(d: &mut CanvasDraw<'_>) {
    let c = d.theme.colors;
    let size = d.size();
    let ui = d.theme.fonts.ui;
    d.canvas.clear(c.chrome);
    let small = d.theme.small_size;
    let (pad, top, h) = (d.px(10), d.px(8), d.px(20));
    text(d, ui, small, c.text_dim, pad, top, h, "Recientes", size.w);
}

/// Una fila de «Recientes»; la abierta lleva fondo suave y barra de acento.
pub fn recent_row(d: &mut CanvasDraw<'_>, title: &str, current: bool, st: Press) {
    let c = d.theme.colors;
    let size = d.size();
    let ui = d.theme.fonts.ui;
    d.canvas.clear(c.chrome);
    let r = Rect::new(0, 0, size.w, size.h);
    let rad = d.pxf(8.0);
    if current {
        d.canvas.fill_rounded_rect(r, rad, c.accent);
        let bar = d.px(3);
        d.canvas.fill_rounded_rect(
            Rect::new(bar, 0, size.w - bar, size.h),
            (rad - bar as f32).max(0.0),
            c.accent_soft,
        );
    } else if st.enabled && st.down {
        d.canvas.fill_rounded_rect(r, rad, c.control_hover);
    } else if st.enabled && st.hover {
        d.canvas.fill_rounded_rect(r, rad, c.control);
    }
    let color = if st.enabled || current {
        c.text
    } else {
        c.text_disabled
    };
    let body = d.theme.font_size;
    let (x, pad) = (d.px(15), d.px(10));
    text(d, ui, body, color, x, 0, size.h, title, size.w - x - pad);
}

/// Pie de la barra lateral: tarjeta con el modelo y la barra de contexto. `total == 0`
/// significa que aún no hay medida; entonces se muestra `hint`.
pub fn footer(
    d: &mut CanvasDraw<'_>,
    bold: &'static Font<'static>,
    model: &str,
    hint: &str,
    used: usize,
    total: usize,
) {
    let c = d.theme.colors;
    let size = d.size();
    let ui = d.theme.fonts.ui;
    d.canvas.clear(c.chrome);
    let (body, small) = (d.theme.font_size, d.theme.small_size);
    let (m, top, card_h) = (d.px(10), d.px(4), d.px(118));
    boxed(
        d,
        Rect::new(m, top, size.w - 2 * m, card_h),
        12,
        c.surface,
        c.border,
    );
    let x = d.px(22);
    let w = (size.w - 2 * x).max(1);
    let (y, h) = (d.px(14), d.px(21));
    text(d, bold, body, c.text, x, y, h, model, w);

    let shown = used.min(total);
    let pct = (shown * 100).checked_div(total).unwrap_or(0);
    let color = if pct >= 90 {
        c.danger
    } else if pct >= 75 {
        c.warning
    } else {
        c.accent
    };
    let (y, h) = (d.px(42), d.px(19));
    text(d, ui, small, c.text_dim, x, y, h, "Contexto", w);
    if total > 0 {
        let label = alloc::format!("{pct} %");
        let lw = width(bold, small, &label);
        text(d, bold, small, color, size.w - x - lw, y, h, &label, lw);
    }

    let (by, bh) = (d.px(68), d.px(8));
    let rad = d.pxf(4.0);
    d.canvas
        .fill_rounded_rect(Rect::new(x, by, w, bh), rad, c.border);
    if shown > 0 {
        let fill = ((w as usize * shown / total) as i32).max(bh);
        d.canvas
            .fill_rounded_rect(Rect::new(x, by, fill, bh), rad, color);
    }

    let detail = if total == 0 {
        String::from(hint)
    } else {
        alloc::format!("{shown} de {total} tokens")
    };
    let (y, h) = (d.px(88), d.px(19));
    text(d, ui, small, c.text_dim, x, y, h, &detail, w);

    let l = d.px(1);
    d.canvas
        .fill_rect(Rect::new(size.w - l, 0, l, size.h), c.border);
}

/// Cabecera del chat: insignia, título con subtítulo y, a la derecha, la píldora de estado.
pub fn header(
    d: &mut CanvasDraw<'_>,
    bold: &'static Font<'static>,
    title: &str,
    sub: &str,
    status: &str,
    color: Color,
) {
    let c = d.theme.colors;
    let size = d.size();
    let ui = d.theme.fonts.ui;
    d.canvas.clear(c.surface);
    let (head, small) = (d.theme.heading_size, d.theme.small_size);

    let badge = d.px(40);
    let by = (size.h - badge) / 2;
    let rad = d.pxf(8.0);
    d.canvas
        .fill_rounded_rect(Rect::new(0, by, badge, badge), rad, c.accent_soft);
    let icon = d.px(20);
    let off = (badge - icon) / 2;
    glyph(d, Glyph::Spark, off, by + off, icon, c.accent);

    let sw = width(ui, small, status).min(size.w / 2);
    let (dot, pad, ph) = (d.px(13), d.px(12), d.px(28));
    let pw = sw + dot + 2 * pad;
    let px = size.w - pw;
    let py = (size.h - ph) / 2;
    let round = d.pxf(14.0);
    d.canvas
        .fill_rounded_rect(Rect::new(px, py, pw, ph), round, c.control);
    let r = d.pxf(3.5);
    d.canvas
        .fill_circle((px + pad) as f32 + r, size.h as f32 * 0.5, r, color);
    text(d, ui, small, color, px + pad + dot, 0, size.h, status, sw);

    let x = d.px(52);
    let max = px - x - d.px(12);
    let (ty, th) = (d.px(2), d.px(22));
    text(d, bold, head, c.text, x, ty, th, title, max);
    let (sy, sh) = (d.px(24), d.px(19));
    text(d, ui, small, c.text_dim, x, sy, sh, sub, max);
}

/// «¿Qué construimos hoy?».
pub fn hero(d: &mut CanvasDraw<'_>, sub: &str) {
    let c = d.theme.colors;
    let size = d.size();
    let (ui, light) = (d.theme.fonts.ui, d.theme.fonts.light);
    d.canvas.clear(c.bg);
    let (big, body) = (d.pxf(36.0), d.theme.font_size);
    let v7 = d.px(43);
    text(d, light, big, c.text, 0, 0, v7, "¿Qué construimos hoy?", size.w);
    let v8 = d.px(43);
    let v9 = d.px(21);
    text(d, ui, body, c.text_dim, 0, v8, v9, sub, size.w);
}

/// Tarjeta de sugerencia.
pub fn card(
    d: &mut CanvasDraw<'_>,
    bold: &'static Font<'static>,
    icon: Glyph,
    color: Color,
    title: &str,
    sub: &str,
    st: Press,
) {
    let c = d.theme.colors;
    let size = d.size();
    let ui = d.theme.fonts.ui;
    d.canvas.clear(c.bg);
    let fill = if st.down {
        c.control_hover
    } else if st.hover {
        c.control
    } else {
        c.surface
    };
    boxed(d, Rect::new(0, 0, size.w, size.h), 12, fill, c.border);
    let body = d.theme.font_size;
    let isz = d.px(26);
    let gx = d.px(17);
    glyph(d, icon, gx, (size.h - isz) / 2, isz, color);
    let x = d.px(57);
    let max = size.w - x - d.px(12);
    let v10 = d.px(17);
    let v11 = d.px(21);
    text(d, bold, body, c.text, x, v10, v11, title, max);
    let v12 = d.px(38);
    let v13 = d.px(21);
    text(d, ui, body, c.text_dim, x, v12, v13, sub, max);
}

/// Vista de carga: porcentaje grande, nombre, barra en degradado y detalle.
pub fn loading(d: &mut CanvasDraw<'_>, pct: u8, name: &str, detail: &str) {
    let c = d.theme.colors;
    let size = d.size();
    let (ui, light) = (d.theme.fonts.ui, d.theme.fonts.light);
    d.canvas.clear(c.bg);
    let x = d.px(32);
    let w = (size.w - 2 * x).max(1);
    let (huge, head, body) = (d.pxf(64.0), d.theme.heading_size, d.theme.font_size);
    let big = alloc::format!("{pct} %");
    let v14 = d.px(64);
    text(d, light, huge, c.text, x, 0, v14, &big, w);
    let v15 = d.px(78);
    let v16 = d.px(23);
    text(d, ui, head, c.text, x, v15, v16, name, w);
    let (y, h) = (d.px(115), d.px(8));
    let rad = d.pxf(4.0);
    d.canvas
        .fill_rounded_rect(Rect::new(x, y, w, h), rad, c.border);
    let fill = (w * i32::from(pct.min(100)) / 100).max(0);
    let from = laguna(d.theme);
    for i in 0..fill {
        let mix = (i * 255 / fill.max(1)) as u8;
        d.canvas
            .fill_rect(Rect::new(x + i, y, 1, h), from.lerp(c.accent, mix));
    }
    let v17 = d.px(137);
    let v18 = d.px(21);
    text(d, ui, body, c.text_dim, x, v17, v18, detail, w);
}

// --- Conversación (Dec. 219) ------------------------------------------------------------------

/// Alto de línea del texto (14 px x 1,5) y del código (13 px x 1,8).
const LINE: i32 = 21;
const CODE_LINE: i32 = 23;

fn face(t: &Theme, bold: &'static Font<'static>, f: Face) -> (&'static Font<'static>, f32) {
    match f {
        Face::Normal => (t.fonts.ui, t.font_size),
        Face::Bold => (bold, t.font_size),
        Face::Mono => (t.fonts.mono, t.mono_size),
    }
}

pub fn layout(
    t: &Theme,
    bold: &'static Font<'static>,
    src: &str,
    max: i32,
    markdown: bool,
) -> Layout {
    aichat::text::wrap(src, max.max(1) as f32, markdown, |s, f| {
        let (font, size) = face(t, bold, f);
        maxos_gfx::measure(&TextStyle::new(font, size, Color::BLACK), s)
    })
}

pub fn prose_height(t: &Theme, l: &Layout) -> i32 {
    l.lines as i32 * t.px(LINE)
}

pub fn bubble_height(t: &Theme, l: &Layout) -> i32 {
    prose_height(t, l) + t.px(20)
}

fn runs(d: &mut CanvasDraw<'_>, bold: &'static Font<'static>, l: &Layout, x: i32, y: i32) {
    let color = d.theme.colors.text;
    let lh = d.px(LINE);
    let max = d.size().w;
    for r in &l.runs {
        let (font, size) = face(d.theme, bold, r.face);
        let top = y + r.line as i32 * lh;
        text(d, font, size, color, x + r.x as i32, top, lh, &r.text, max);
    }
}

fn cursor(d: &mut CanvasDraw<'_>, x: i32, y: i32) {
    let color = d.theme.colors.accent;
    let r = Rect::new(x, y, d.px(8), d.px(15));
    d.canvas.fill_rect(r, color);
}

/// Texto de la IA; `live` añade el cursor al final.
pub fn prose(d: &mut CanvasDraw<'_>, bold: &'static Font<'static>, l: &Layout, live: bool) {
    let under = d.theme.colors.bg;
    d.canvas.clear(under);
    runs(d, bold, l, 0, 0);
    if live {
        let (lh, up) = (d.px(LINE), d.px(3));
        let x = (l.end_x as i32).min(d.size().w - d.px(8));
        cursor(d, x, (l.lines as i32 - 1) * lh + up);
    }
}

/// Burbuja del usuario, a la derecha, con la esquina inferior derecha casi recta.
pub fn bubble(d: &mut CanvasDraw<'_>, bold: &'static Font<'static>, l: &Layout) {
    let c = d.theme.colors;
    let size = d.size();
    d.canvas.clear(c.bg);
    let pad = d.px(16);
    let w = (l.width as i32 + 1 + 2 * pad).min(size.w);
    let h = prose_height(d.theme, l) + d.px(20);
    let x = size.w - w;
    let (big, small, corner) = (d.pxf(12.0), d.pxf(2.0), d.px(14));
    d.canvas
        .fill_rounded_rect(Rect::new(x, 0, w, h), big, c.accent_soft);
    d.canvas.fill_rounded_rect(
        Rect::new(size.w - corner, h - corner, corner, corner),
        small,
        c.accent_soft,
    );
    let top = d.px(10);
    runs(d, bold, l, x + pad, top);
}

/// Parte el código según las columnas que caben en `max` píxeles.
pub fn code_layout(t: &Theme, src: &str, lang: &str, max: i32) -> Vec<Vec<(String, Ink)>> {
    let st = TextStyle::new(t.fonts.mono, t.mono_size, Color::BLACK);
    let one = maxos_gfx::measure(&st, "0000000000") / 10.0;
    aichat::text::code_lines(src, lang, (max as f32 / one.max(1.0)) as usize)
}

pub fn code_height(t: &Theme, rows: usize) -> i32 {
    t.px(14) + rows as i32 * t.px(CODE_LINE) + t.px(6)
}

pub fn code(d: &mut CanvasDraw<'_>, rows: &[Vec<(String, Ink)>], live: bool) {
    let c = d.theme.colors;
    d.canvas.clear(c.surface);
    let blue = laguna(d.theme);
    let (font, size) = (d.theme.fonts.mono, d.theme.mono_size);
    let (lh, pad, top) = (d.px(CODE_LINE), d.px(15), d.px(14));
    let max = d.size().w;
    let mut x = pad as f32;
    for (n, row) in rows.iter().enumerate() {
        x = pad as f32;
        for (part, ink) in row {
            let color = match ink {
                Ink::Plain => c.text,
                Ink::Keyword => blue,
                Ink::Func => c.accent,
                Ink::Str => c.warning,
                Ink::Comment => c.text_dim,
            };
            let y = top + n as i32 * lh;
            text(d, font, size, color, x as i32, y, lh, part, max);
            x += maxos_gfx::measure(&TextStyle::new(font, size, color), part);
        }
    }
    if live {
        let up = d.px(4);
        let last = rows.len().max(1) as i32 - 1;
        cursor(d, x as i32, top + last * lh + up);
    }
}

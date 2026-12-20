//! Prisma: the MaxOS image viewer (PNG, JPEG baseline, GIF, BMP, TGA, PPM).

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use maxos_app::dialogs::{DialogMsg, Dialogs, FileDialog, MessageBox};
use maxos_app::trash;
use maxos_app::{Context, WindowOptions};
use maxos_gfx::{decode_image, rotate_ccw, rotate_cw, BlitMode, Color, Filter, ImageFormat, Point, Rect, Surface};
use maxos_i18n::{tr, tr_fmt};
use maxos_rt::{fs, process};
use maxos_ui::*;

maxos_rt::entry!(main);

const EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "tga", "ppm", "pgm"];

fn is_image_name(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    EXTS.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent_dir(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((p, _)) => p,
        None => "/",
    }
}

fn join_path(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn fmt_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{} KiB", (n + 512) / 1024)
    } else {
        let tenths = (n as u64 * 10) / (1024 * 1024);
        format!("{}.{} MiB", tenths / 10, tenths % 10)
    }
}

#[derive(Clone)]
enum Msg {
    Open,
    Opened(Option<String>),
    Prev,
    Next,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomActual,
    RotateLeft,
    RotateRight,
    Delete,
    DeleteConfirm(Option<usize>),
    Canvas(CanvasEvent),
    Key(Key, Modifiers),
    Dialog(DialogMsg),
}

impl From<DialogMsg> for Msg {
    fn from(m: DialogMsg) -> Self {
        Msg::Dialog(m)
    }
}

struct Prisma {
    dialogs: Dialogs<Msg>,
    // Widgets.
    canvas: WidgetId,
    empty: WidgetId,
    prev_btn: WidgetId,
    next_btn: WidgetId,
    zoom_in_btn: WidgetId,
    zoom_out_btn: WidgetId,
    fit_btn: WidgetId,
    actual_btn: WidgetId,
    rot_l_btn: WidgetId,
    rot_r_btn: WidgetId,
    del_btn: WidgetId,
    zoom_label: WidgetId,
    status_left: WidgetId,
    status_right: WidgetId,
    // State.
    path: Option<String>,
    siblings: Vec<String>,
    sibling_idx: Option<usize>,
    surface: Option<Surface<'static>>,
    format: Option<ImageFormat>,
    file_bytes: usize,
    fit: bool,
    zoom: f32,
    pan: Point,
    dragging: bool,
    drag_last: Point,
    canvas_size: maxos_gfx::Size,
}

impl Prisma {
    fn new(ui: &mut Ui<Msg>, _cx: &Context<Msg>) -> Self {
        let mut p = Self {
            dialogs: Dialogs::new(),
            canvas: WidgetId::NONE,
            empty: WidgetId::NONE,
            prev_btn: WidgetId::NONE,
            next_btn: WidgetId::NONE,
            zoom_in_btn: WidgetId::NONE,
            zoom_out_btn: WidgetId::NONE,
            fit_btn: WidgetId::NONE,
            actual_btn: WidgetId::NONE,
            rot_l_btn: WidgetId::NONE,
            rot_r_btn: WidgetId::NONE,
            del_btn: WidgetId::NONE,
            zoom_label: WidgetId::NONE,
            status_left: WidgetId::NONE,
            status_right: WidgetId::NONE,
            path: None,
            siblings: Vec::new(),
            sibling_idx: None,
            surface: None,
            format: None,
            file_bytes: 0,
            fit: true,
            zoom: 1.0,
            pan: Point::ZERO,
            dragging: false,
            drag_last: Point::ZERO,
            canvas_size: maxos_gfx::Size::new(0, 0),
        };

        ui.set_title("Prisma");
        ui.on_key(|k, m, _| Some(Msg::Key(k, m)));

        ui.build(|b| {
            b.column().fill().children(|b| {
                // Toolbar.
                b.row()
                    .insets(Insets::xy(10, 8))
                    .spacing(4)
                    .align_items(Align::Center)
                    .style(PanelStyle::Toolbar)
                    .children(|b| {
                        b.button(tr("Open"))
                            .icon(Icon::Folder)
                            .tooltip(tr("Open image (Ctrl+O)"))
                            .on_click(Msg::Open);
                        b.icon_button(Icon::ChevronLeft)
                            .tooltip(tr("Previous image"))
                            .on_click(Msg::Prev)
                            .bind(&mut p.prev_btn);
                        b.icon_button(Icon::ChevronRight)
                            .tooltip(tr("Next image"))
                            .on_click(Msg::Next)
                            .bind(&mut p.next_btn);
                        b.spacer();
                        b.icon_button(Icon::Minus)
                            .tooltip(tr("Zoom out"))
                            .on_click(Msg::ZoomOut)
                            .bind(&mut p.zoom_out_btn);
                        b.label("100 %")
                            .small()
                            .width(56)
                            .text_align(TextAlign::Center)
                            .bind(&mut p.zoom_label);
                        b.icon_button(Icon::Plus)
                            .tooltip(tr("Zoom in"))
                            .on_click(Msg::ZoomIn)
                            .bind(&mut p.zoom_in_btn);
                        b.button(tr("Fit"))
                            .flat()
                            .tooltip(tr("Fit to window (F)"))
                            .on_click(Msg::ZoomFit)
                            .bind(&mut p.fit_btn);
                        b.button("1:1")
                            .flat()
                            .tooltip(tr("Actual size (1)"))
                            .on_click(Msg::ZoomActual)
                            .bind(&mut p.actual_btn);
                        b.spacer();
                        b.icon_button(Icon::ArrowLeft)
                            .tooltip(tr("Rotate left (L)"))
                            .on_click(Msg::RotateLeft)
                            .bind(&mut p.rot_l_btn);
                        b.icon_button(Icon::ArrowRight)
                            .tooltip(tr("Rotate right (R)"))
                            .on_click(Msg::RotateRight)
                            .bind(&mut p.rot_r_btn);
                        b.icon_button(Icon::Trash)
                            .tooltip(tr("Move to trash (Delete)"))
                            .on_click(Msg::Delete)
                            .bind(&mut p.del_btn);
                    });

                // Main viewer area.
                b.stack().fill().children(|b| {
                    b.canvas(Color::TRANSPARENT)
                        .fill()
                        .focusable()
                        .on_event(Msg::Canvas)
                        .bind(&mut p.canvas);
                    b.column()
                        .fill()
                        .padding(32)
                        .spacing(12)
                        .justify(Justify::Center)
                        .align_items(Align::Center)
                        .bind(&mut p.empty)
                        .children(|b| {
                            b.icon(Icon::Image, 56).tone(Tone::Accent);
                            b.heading("Prisma");
                            b.label(tr("Open an image to view it here (PNG, JPEG, GIF, BMP, TGA, PPM)."))
                                .dim()
                                .wrap()
                                .text_align(TextAlign::Center);
                            b.button(tr("Open image\u{2026}"))
                                .primary()
                                .icon(Icon::Folder)
                                .on_click(Msg::Open);
                        });
                });

                // Status bar.
                b.row()
                    .insets(Insets::xy(14, 6))
                    .spacing(10)
                    .align_items(Align::Center)
                    .style(PanelStyle::StatusBar)
                    .children(|b| {
                        b.label(tr("No image open")).small().dim().fill().bind(&mut p.status_left);
                        b.label("").small().dim().bind(&mut p.status_right);
                    });
            });
        });

        let start = process::args().nth(1).map(String::from);
        if let Some(path) = start {
            p.load_file(ui, &path);
        } else {
            p.sync_controls(ui);
        }
        p
    }

    fn scan_siblings(&mut self, current: &str) {
        self.siblings.clear();
        self.sibling_idx = None;
        let dir = parent_dir(current);
        let Ok(rd) = fs::read_dir(dir) else {
            return;
        };
        let mut names: Vec<String> = rd
            .flatten()
            .filter(|e| !e.is_dir() && is_image_name(&e.name))
            .map(|e| join_path(dir, &e.name))
            .collect();
        names.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
        self.sibling_idx = names.iter().position(|p| p == current);
        self.siblings = names;
    }

    fn load_file(&mut self, ui: &mut Ui<Msg>, path: &str) {
        match fs::read(path).ok().and_then(|bytes| {
            let sz = bytes.len();
            decode_image(&bytes).ok().map(|d| (d, sz))
        }) {
            Some((dec, sz)) => {
                self.path = Some(String::from(path));
                self.surface = Some(dec.surface);
                self.format = Some(dec.format);
                self.file_bytes = sz;
                self.fit = true;
                self.zoom = 1.0;
                self.pan = Point::ZERO;
                self.scan_siblings(path);
                ui.set_title(&format!("{} \u{2014} Prisma", file_name(path)));
                ui.set_visible(self.empty, false);
                self.update_fit_zoom();
                self.sync_controls(ui);
                self.draw(ui);
            }
            None => {
                self.dialogs.message(
                    ui,
                    MessageBox::new(
                        tr("Cannot open image"),
                        &tr_fmt("Could not read or decode \"{0}\".", &[file_name(path)]),
                    )
                    .icon(Icon::Warning)
                    .button(tr("OK")),
                    |_| Msg::ZoomFit,
                );
                self.sync_controls(ui);
            }
        }
    }

    fn effective_zoom(&self) -> f32 {
        let Some(surf) = &self.surface else {
            return 1.0;
        };
        if !self.fit || self.canvas_size.w <= 16 || self.canvas_size.h <= 16 {
            return self.zoom;
        }
        let pad = 24.0;
        let aw = (self.canvas_size.w as f32 - pad).max(16.0);
        let ah = (self.canvas_size.h as f32 - pad).max(16.0);
        let zx = aw / surf.width().max(1) as f32;
        let zy = ah / surf.height().max(1) as f32;
        zx.min(zy).min(1.0).max(0.05)
    }

    fn update_fit_zoom(&mut self) {
        if self.fit {
            self.zoom = self.effective_zoom();
        }
    }

    fn sync_controls(&self, ui: &mut Ui<Msg>) {
        let has = self.surface.is_some();
        let has_prev = self.sibling_idx.is_some_and(|i| i > 0);
        let has_next = self
            .sibling_idx
            .is_some_and(|i| i + 1 < self.siblings.len());
        let can_trash = self.path.as_deref().is_some_and(|p| {
            p.starts_with(maxos_rt::abi::paths::DATA_DIR)
                && !p.starts_with(maxos_rt::abi::paths::TRASH_DIR)
        });
        ui.set_enabled(self.prev_btn, has_prev);
        ui.set_enabled(self.next_btn, has_next);
        ui.set_enabled(self.zoom_in_btn, has);
        ui.set_enabled(self.zoom_out_btn, has);
        ui.set_enabled(self.fit_btn, has);
        ui.set_enabled(self.actual_btn, has);
        ui.set_enabled(self.rot_l_btn, has);
        ui.set_enabled(self.rot_r_btn, has);
        ui.set_enabled(self.del_btn, has && can_trash);

        if let (Some(surf), Some(fmt), Some(path)) = (&self.surface, self.format, &self.path) {
            let pct = (self.effective_zoom() * 100.0 + 0.5) as i32;
            ui.set_text(self.zoom_label, &format!("{pct} %"));
            ui.set_text(self.status_left, file_name(path));
            ui.set_text(
                self.status_right,
                &format!(
                    "{} \u{d7} {} px \u{b7} {} \u{b7} {}",
                    surf.width(),
                    surf.height(),
                    fmt.name(),
                    fmt_bytes(self.file_bytes)
                ),
            );
        } else {
            ui.set_text(self.zoom_label, "100 %");
            ui.set_text(self.status_left, tr("No image open"));
            ui.set_text(self.status_right, "");
        }
    }

    fn draw(&mut self, ui: &mut Ui<Msg>) {
        let z = self.effective_zoom();
        let pan = self.pan;
        let surf_ref = self.surface.as_ref();
        ui.draw_canvas(self.canvas, |d| {
            let t = d.theme;
            let s = d.size();
            if s.w <= 0 || s.h <= 0 {
                return;
            }
            d.canvas.clear(t.colors.bg);
            let Some(img) = surf_ref else {
                return;
            };
            let dw = ((img.width() as f32 * z) + 0.5) as i32;
            let dh = ((img.height() as f32 * z) + 0.5) as i32;
            let dst = Rect::new(
                (s.w - dw) / 2 + pan.x,
                (s.h - dh) / 2 + pan.y,
                dw.max(1),
                dh.max(1),
            );
            // Subtle checkerboard for transparent regions.
            let tile = t.px(12).max(6);
            let c1 = t.colors.surface;
            let c2 = t.colors.chrome;
            let vis = dst.intersect(&Rect::new(0, 0, s.w, s.h));
            if !vis.is_empty() {
                d.canvas.set_clip(vis);
                let gx0 = (vis.x - dst.x) / tile;
                let gy0 = (vis.y - dst.y) / tile;
                let gx1 = (vis.right() - dst.x + tile - 1) / tile;
                let gy1 = (vis.bottom() - dst.y + tile - 1) / tile;
                for gy in gy0..=gy1 {
                    for gx in gx0..=gx1 {
                        let col = if (gx + gy) & 1 == 0 { c1 } else { c2 };
                        d.canvas.fill_rect(
                            Rect::new(dst.x + gx * tile, dst.y + gy * tile, tile, tile),
                            col,
                        );
                    }
                }
                d.canvas.reset_clip();
            }
            let filter = if (z - 1.0).abs() < 0.01 {
                Filter::Nearest
            } else {
                Filter::Bilinear
            };
            if (z - 1.0).abs() < 0.01 {
                d.canvas.blit(&img.view(), img.bounds(), dst.origin(), BlitMode::Over);
            } else {
                d.canvas.blit_scaled(&img.view(), img.bounds(), dst, filter);
            }
            d.canvas.stroke_rect(dst.outset(1), t.line(), t.colors.border);
        });
    }

    fn set_zoom(&mut self, ui: &mut Ui<Msg>, next: f32) {
        if self.surface.is_none() {
            return;
        }
        self.fit = false;
        self.zoom = next.clamp(0.05, 8.0);
        self.sync_controls(ui);
        self.draw(ui);
    }

    fn step_sibling(&mut self, ui: &mut Ui<Msg>, delta: isize) {
        let Some(idx) = self.sibling_idx else {
            return;
        };
        let next = idx as isize + delta;
        if next >= 0 && (next as usize) < self.siblings.len() {
            let path = self.siblings[next as usize].clone();
            self.load_file(ui, &path);
        }
    }

    fn open_dialog(&mut self, ui: &mut Ui<Msg>) {
        let start = self
            .path
            .as_deref()
            .map(parent_dir)
            .map(String::from)
            .unwrap_or_else(|| format!("{}/Pictures", maxos_rt::abi::paths::DEFAULT_USER_HOME));
        self.dialogs.file(
            ui,
            FileDialog::open()
                .title(tr("Open image"))
                .dir(&start)
                .filter(tr("Images"), EXTS),
            Msg::Opened,
        );
    }
}

impl App for Prisma {
    type Msg = Msg;

    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        match msg {
            Msg::Dialog(m) => self.dialogs.update(ui, m),
            Msg::Open => self.open_dialog(ui),
            Msg::Opened(Some(path)) => self.load_file(ui, &path),
            Msg::Opened(None) => {}
            Msg::Prev => self.step_sibling(ui, -1),
            Msg::Next => self.step_sibling(ui, 1),
            Msg::ZoomIn => {
                let cur = self.effective_zoom();
                self.set_zoom(ui, cur * 1.25);
            }
            Msg::ZoomOut => {
                let cur = self.effective_zoom();
                self.set_zoom(ui, cur / 1.25);
            }
            Msg::ZoomFit => {
                self.fit = true;
                self.pan = Point::ZERO;
                self.update_fit_zoom();
                self.sync_controls(ui);
                self.draw(ui);
            }
            Msg::ZoomActual => {
                self.fit = false;
                self.zoom = 1.0;
                self.pan = Point::ZERO;
                self.sync_controls(ui);
                self.draw(ui);
            }
            Msg::RotateLeft => {
                if let Some(s) = self.surface.take() {
                    self.surface = Some(rotate_ccw(&s));
                    self.pan = Point::ZERO;
                    self.update_fit_zoom();
                    self.sync_controls(ui);
                    self.draw(ui);
                }
            }
            Msg::RotateRight => {
                if let Some(s) = self.surface.take() {
                    self.surface = Some(rotate_cw(&s));
                    self.pan = Point::ZERO;
                    self.update_fit_zoom();
                    self.sync_controls(ui);
                    self.draw(ui);
                }
            }
            Msg::Delete => {
                if let Some(path) = &self.path {
                    self.dialogs.message(
                        ui,
                        MessageBox::new(
                            tr("Move to trash?"),
                            &tr_fmt("Move \"{0}\" to the Trash?", &[file_name(path)]),
                        )
                        .icon(Icon::Trash)
                        .destructive(tr("Move to trash"))
                        .cancel(tr("Cancel")),
                        Msg::DeleteConfirm,
                    );
                }
            }
            Msg::DeleteConfirm(Some(0)) => {
                if let Some(path) = self.path.clone() {
                    if trash::move_to_trash(&path).is_ok() {
                        let next_path = self.sibling_idx.and_then(|i| {
                            if i + 1 < self.siblings.len() {
                                Some(self.siblings[i + 1].clone())
                            } else if i > 0 {
                                Some(self.siblings[i - 1].clone())
                            } else {
                                None
                            }
                        });
                        if let Some(np) = next_path {
                            self.load_file(ui, &np);
                        } else {
                            self.path = None;
                            self.surface = None;
                            self.format = None;
                            self.siblings.clear();
                            self.sibling_idx = None;
                            ui.set_title("Prisma");
                            ui.set_visible(self.empty, true);
                            self.sync_controls(ui);
                            self.draw(ui);
                        }
                    }
                }
            }
            Msg::DeleteConfirm(_) => {}
            Msg::Canvas(ev) => match ev {
                CanvasEvent::Resized(sz) => {
                    self.canvas_size = sz;
                    self.update_fit_zoom();
                    self.sync_controls(ui);
                    self.draw(ui);
                }
                CanvasEvent::Scroll { dy, .. } => {
                    if self.surface.is_some() && dy != 0 {
                        let cur = self.effective_zoom();
                        let factor = if dy < 0 { 1.15 } else { 1.0 / 1.15 };
                        self.set_zoom(ui, cur * factor);
                    }
                }
                CanvasEvent::PointerDown { pos, button: MouseButton::Left, .. } => {
                    if self.surface.is_some() {
                        self.dragging = true;
                        self.drag_last = pos;
                    }
                }
                CanvasEvent::PointerMove { pos, dragging: true } => {
                    if self.dragging {
                        let dx = pos.x - self.drag_last.x;
                        let dy = pos.y - self.drag_last.y;
                        self.drag_last = pos;
                        self.pan = Point::new(self.pan.x + dx, self.pan.y + dy);
                        self.draw(ui);
                    }
                }
                CanvasEvent::PointerUp { button: MouseButton::Left, .. } => {
                    self.dragging = false;
                }
                _ => {}
            },
            Msg::Key(k, m) => match k {
                Key::Char('o') | Key::Char('O') if m.ctrl => self.open_dialog(ui),
                Key::Left => self.step_sibling(ui, -1),
                Key::Right => self.step_sibling(ui, 1),
                Key::Char('+') | Key::Char('=') => {
                    let cur = self.effective_zoom();
                    self.set_zoom(ui, cur * 1.25);
                }
                Key::Char('-') => {
                    let cur = self.effective_zoom();
                    self.set_zoom(ui, cur / 1.25);
                }
                Key::Char('f') | Key::Char('F') | Key::Char('0') => {
                    self.update(ui, Msg::ZoomFit);
                }
                Key::Char('1') => {
                    self.update(ui, Msg::ZoomActual);
                }
                Key::Char('l') | Key::Char('L') => {
                    self.update(ui, Msg::RotateLeft);
                }
                Key::Char('r') | Key::Char('R') => {
                    self.update(ui, Msg::RotateRight);
                }
                Key::Delete => {
                    if self.path.is_some() {
                        self.update(ui, Msg::Delete);
                    }
                }
                _ => {}
            },
        }
    }
}

fn main() -> i32 {
    maxos_app::run(
        WindowOptions::new("Prisma", 860, 620)
            .app("Prisma", Icon::Image)
            .min_size(520, 400)
            .centered(),
        Prisma::new,
    )
}

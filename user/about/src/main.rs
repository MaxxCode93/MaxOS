//! about: the "About MaxOS" window — OS version, CPUs, memory, live uptime (a periodic
//! source of the event loop), process count, display, kernel command line; copy it all to the
//! clipboard or close.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;

use maxos_app::{Context, WindowOptions};
use maxos_gfx::{Color, Path, Rect};
use maxos_i18n::{tr, tr_fmt};
use maxos_rt::sysinfo;
use maxos_ui::*;

maxos_rt::entry!(main);

#[derive(Clone)]
enum Msg {
    Second,
    Copy,
    Close,
    Logo(CanvasEvent),
}

struct About {
    cx: Context<Msg>,
    logo: WidgetId,
    uptime: WidgetId,
    memory: WidgetId,
    procs: WidgetId,
    status: WidgetId,
    cmdline: String,
    cpus: u32,
}

fn mib(bytes: u64) -> u64 {
    bytes / (1024 * 1024)
}

/// The CPU architecture this build runs on.
fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    }
}

/// Architecture and machine for the header line (the arm64 build targets QEMU `virt`).
fn platform() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64 \u{b7} QEMU virt"
    } else {
        "x86_64"
    }
}

/// The same for the text copied to the clipboard.
fn machine() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64, QEMU virt"
    } else {
        "x86_64"
    }
}

fn uptime_text(ns: u64) -> String {
    let s = ns / 1_000_000_000;
    match (s / 86_400, s / 3600 % 24, s / 60 % 60, s % 60) {
        (0, 0, m, s) => format!("{m} min {s:02} s"),
        (0, h, m, s) => format!("{h} h {m:02} min {s:02} s"),
        (d, h, m, _) => format!("{d} d {h} h {m:02} min"),
    }
}

/// A "Label ........ value" row; returns the value label.
fn row(b: &mut Builder<'_, Msg>, name: &str, value: &str) -> WidgetId {
    let mut id = WidgetId::NONE;
    b.row().spacing(16).min_height(26).align_items(Align::Center).children(|b| {
        b.label(name).dim().width(110);
        b.label(value).fill().bind(&mut id);
    });
    id
}

fn draw_maxos_logo(ui: &mut Ui<Msg>, id: WidgetId) {
    ui.draw_canvas(id, |d| {
        let t = d.theme;
        let s = d.size();
        if s.w <= 0 || s.h <= 0 {
            return;
        }
        let r = Rect::new(0, 0, s.w, s.h);
        let l = t.line();
        d.canvas.fill_rounded_rect(r, t.radius_large, t.colors.accent_soft);
        d.canvas.stroke_rounded_rect(r, t.radius_large, l as f32, t.colors.border_strong);

        let side = s.w.min(s.h) as f32 * 0.72;
        let ox = (s.w as f32 - side) * 0.5;
        let oy = (s.h as f32 - side) * 0.5;
        let pt = |gx: f32, gy: f32| (ox + gx * (side / 256.0), oy + gy * (side / 256.0));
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
        d.canvas.stroke_path(&p, (side * (26.0 / 256.0)).max(2.0), t.colors.text);
        let (nx, ny) = pt(128.0, 160.0);
        d.canvas.fill_circle(nx, ny, (side * (34.0 / 256.0)).max(3.5), t.colors.accent.fade(60));
        d.canvas.fill_circle(nx, ny, (side * (22.0 / 256.0)).max(2.5), t.colors.accent);
    });
}

impl About {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>) -> About {
        let si = sysinfo::system().ok();
        let cmdline = sysinfo::cmdline().unwrap_or_default();
        let cpus = si.map_or(1, |s| s.cpu_count);
        let mut a = About {
            cx: cx.clone(),
            logo: WidgetId::NONE,
            uptime: WidgetId::NONE,
            memory: WidgetId::NONE,
            procs: WidgetId::NONE,
            status: WidgetId::NONE,
            cmdline,
            cpus,
        };
        let screen = cx.screen_size();
        // The title given to `WindowOptions` is written before the language is set.
        ui.set_title(tr("About MaxOS"));
        ui.build(|b| {
            b.column().fill().children(|b| {
                b.column().fill().padding(24).spacing(18).children(|b| {
                    b.row().spacing(16).align_items(Align::Center).children(|b| {
                        b.canvas(Color::TRANSPARENT)
                            .width(56)
                            .height(56)
                            .on_event(Msg::Logo)
                            .bind(&mut a.logo);
                        b.column().spacing(2).fill().children(|b| {
                            b.title("MaxOS");
                            b.caption(&tr_fmt("Version {0} \u{b7} {1}", &[env!("CARGO_PKG_VERSION"), platform()]));
                        });
                    });
                    b.card().spacing(2).children(|b| {
                        let n = format!("{cpus}");
                        row(
                            b,
                            tr("Processor"),
                            &if cpus == 1 {
                                tr_fmt("{0} \u{d7} {1} CPU", &[n.as_str(), arch()])
                            } else {
                                tr_fmt("{0} \u{d7} {1} CPUs", &[n.as_str(), arch()])
                            },
                        );
                        b.separator();
                        a.memory = row(b, tr("Memory"), "");
                        b.separator();
                        a.uptime = row(b, tr("Uptime"), "");
                        b.separator();
                        a.procs = row(b, tr("Processes"), "");
                        b.separator();
                        row(b, tr("Display"), &format!("{} \u{d7} {}", screen.w, screen.h));
                    });
                    b.column().spacing(6).children(|b| {
                        b.label(tr("Kernel command line")).small().dim();
                        let shown = if a.cmdline.is_empty() {
                            tr("(empty)")
                        } else {
                            a.cmdline.as_str()
                        };
                        b.label(shown).mono().wrap().max_lines(3);
                    });
                });
                b.row()
                    .insets(Insets::new(24, 12, 24, 12))
                    .spacing(8)
                    .style(PanelStyle::StatusBar)
                    .children(|b| {
                        b.label("").dim().small().fill().bind(&mut a.status);
                        b.button(tr("Copy info")).icon(Icon::Copy).on_click(Msg::Copy);
                        b.button(tr("Close"))
                            .primary()
                            .default_button()
                            .cancel_button()
                            .on_click(Msg::Close);
                    });
            });
        });
        a.refresh(ui);
        cx.every(1000, Msg::Second);
        a
    }

    fn refresh(&self, ui: &mut Ui<Msg>) {
        let Ok(s) = sysinfo::system() else { return };
        let used = s.total_ram.saturating_sub(s.free_ram);
        ui.set_text(
            self.memory,
            &tr_fmt("{0} MiB used of {1} MiB", &[format!("{}", mib(used)).as_str(), format!("{}", mib(s.total_ram)).as_str()]),
        );
        ui.set_text(self.uptime, &uptime_text(s.uptime_ns));
        ui.set_text(
            self.procs,
            &tr_fmt("{0} processes, {1} threads", &[format!("{}", s.process_count).as_str(), format!("{}", s.thread_count).as_str()]),
        );
    }

    fn summary(&self) -> String {
        let s = sysinfo::system().ok();
        format!(
            "MaxOS {} ({})\nCPUs: {}\nMemory: {} MiB\nUptime: {}\nCommand line: {}\n",
            env!("CARGO_PKG_VERSION"),
            machine(),
            self.cpus,
            s.map_or(0, |s| mib(s.total_ram)),
            s.map_or(String::new(), |s| uptime_text(s.uptime_ns)),
            self.cmdline
        )
    }
}

impl App for About {
    type Msg = Msg;
    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        match msg {
            // Nothing to show while minimized: skip the work.
            Msg::Second if self.cx.visible() => self.refresh(ui),
            Msg::Second => {}
            Msg::Copy => {
                ui.request(Request::SetClipboard(self.summary()));
                ui.set_text(self.status, tr("Copied to the clipboard"));
            }
            Msg::Logo(CanvasEvent::Resized(_)) => draw_maxos_logo(ui, self.logo),
            Msg::Logo(_) => {}
            Msg::Close => ui.close(),
        }
    }
}

fn main() -> i32 {
    maxos_app::run(
        WindowOptions::new("About MaxOS", 460, 440)
            .app("About", Icon::Info)
            .min_size(380, 400)
            .centered(),
        About::new,
    )
}

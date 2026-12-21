//! The widget tree: a sidebar of sections and one page per section.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use maxos_app::{Resolution, Settings};
use maxos_gfx::{Color, Path, Rect};
use maxos_rt::sysinfo;
use maxos_i18n::tr;
use maxos_ui::*;

use crate::clock;
use crate::{Msg, SECTIONS};

/// Widgets the app changes after building.
#[derive(Default)]
pub struct Ids {
    pub sidebar: WidgetId,
    pub pages: Vec<WidgetId>,
    pub tiles: [WidgetId; 2],
    pub theme_caption: WidgetId,
    pub wallpaper: WidgetId,
    pub accent: WidgetId,
    pub desktop_icon_size: WidgetId,
    pub panel_compact: WidgetId,
    pub save_warning: WidgetId,
    pub motion: WidgetId,
    pub layout: WidgetId,
    pub layout_hint: WidgetId,
    pub language: WidgetId,
    pub test_field: WidgetId,
    pub time: WidgetId,
    pub date: WidgetId,
    pub zone_caption: WidgetId,
    pub zone: WidgetId,
    pub offset: WidgetId,
    pub offset_value: WidgetId,
    pub clock24: WidgetId,
    pub dt_month: WidgetId,
    pub dt_day_lbl: WidgetId,
    pub dt_year_lbl: WidgetId,
    pub dt_hour_lbl: WidgetId,
    pub dt_min_lbl: WidgetId,
    pub dt_sec_lbl: WidgetId,
    pub dt_preview: WidgetId,
    pub dt_status: WidgetId,
    pub volumes: WidgetId,
    pub disk_box: WidgetId,
    pub nodisk_box: WidgetId,
    pub ro_box: WidgetId,
    pub disk_state: WidgetId,
    pub usage: WidgetId,
    pub usage_text: WidgetId,
    pub free_text: WidgetId,
    pub prefs_text: WidgetId,
    pub resolution: WidgetId,
    pub scale: WidgetId,
    pub looks_like: WidgetId,
    pub scale_note: WidgetId,
    pub display_error: WidgetId,
    pub about_logo: WidgetId,
    pub net: crate::network::NetIds,
    pub remote: crate::remote::RemoteIds,
}

/// The UI scales offered, as on the segmented control.
pub const SCALES: [u16; 5] = Scale::STEPS;

/// "1920 × 1200".
pub fn res_text(r: Resolution) -> String {
    format!("{} \u{d7} {}", r.width, r.height)
}

/// A "title + hint ........ control" row inside a card.
pub(crate) fn setting_row(
    b: &mut Builder<'_, Msg>,
    title: &str,
    hint: &str,
    control: impl FnOnce(&mut Builder<'_, Msg>),
) {
    b.row()
        .spacing(16)
        .min_height(44)
        .align_items(Align::Center)
        .children(|b| {
            b.column().spacing(2).fill().children(|b| {
                b.label(title);
                if !hint.is_empty() {
                    b.caption(hint).wrap();
                }
            });
            control(b);
        });
}

/// A page: scrolls, with a large title and an intro line.
pub(crate) fn page(
    b: &mut Builder<'_, Msg>,
    title: &str,
    intro: &str,
    body: impl FnOnce(&mut Builder<'_, Msg>),
) -> WidgetId {
    b.scroll()
        .fill()
        .insets(Insets::new(28, 22, 28, 24))
        .spacing(16)
        .visible(false)
        .children(|b| {
            b.column().spacing(4).children(|b| {
                b.title(title);
                b.label(intro).dim().wrap();
            });
            body(b);
        })
}

pub fn build(ui: &mut Ui<Msg>, s: &Settings) -> Ids {
    let mut ids = Ids::default();
    let items = SECTIONS
        .iter()
        .enumerate()
        .map(|(i, (_, icon))| {
            ListItem::new(&crate::section_title(i)).icon(*icon, Tone::Accent)
        })
        .collect();
    ui.build(|b| {
        b.row()
            .fill()
            .align(Align::Stretch)
            .align_items(Align::Stretch)
            .children(|b| {
                b.column()
                    .width(196)
                    .style(PanelStyle::Sidebar)
                    .insets(Insets::new(10, 18, 10, 12))
                    .spacing(12)
                    .children(|b| {
                        b.row()
                            .spacing(10)
                            .insets(Insets::new(8, 0, 0, 0))
                            .align_items(Align::Center)
                            .children(|b| {
                                b.icon(Icon::Settings, 22).tone(Tone::Accent);
                                b.heading(tr("Settings"));
                            });
                        b.list(VecModel { items })
                            .transparent()
                            .row_height(38)
                            .fill()
                            .on_select(Msg::Section)
                            .bind(&mut ids.sidebar);
                    });
                b.stack().fill().style(PanelStyle::Window).children(|b| {
                    let p = appearance(b, &mut ids, s);
                    ids.pages.push(p);
                    let p = display(b, &mut ids, s);
                    ids.pages.push(p);
                    let p = crate::network::build(b, &mut ids.net);
                    ids.pages.push(p);
                    let p = crate::remote::build(b, &mut ids.remote);
                    ids.pages.push(p);
                    let p = keyboard(b, &mut ids);
                    ids.pages.push(p);
                    let p = date_time(b, &mut ids, s);
                    ids.pages.push(p);
                    let p = storage(b, &mut ids);
                    ids.pages.push(p);
                    let p = about(b, &mut ids);
                    ids.pages.push(p);
                });
            });
    });
    ids
}

fn appearance(b: &mut Builder<'_, Msg>, ids: &mut Ids, s: &Settings) -> WidgetId {
    page(
        b,
        tr("Appearance"),
        tr("How the desktop and every app look. Changes apply at once."),
        |b| {
            b.card()
                .spacing(10)
                .visible(false)
                .bind(&mut ids.save_warning)
                .children(|b| {
                    b.row().spacing(10).align_items(Align::Center).children(|b| {
                        b.icon(Icon::Warning, 18).tone(Tone::Warning);
                        b.label(tr("Settings apply now, but cannot be saved because /Data is unavailable or read-only."))
                            .small()
                            .wrap()
                            .fill();
                    });
                });
            b.card().spacing(12).children(|b| {
                b.heading(tr("Theme"));
                b.row().spacing(18).children(|b| {
                    for (k, (name, dark)) in
                        [(tr("Light"), false), (tr("Dark"), true)].into_iter().enumerate()
                    {
                        // Tiles share the width (up to 220 px each) at a fixed height.
                        b.column()
                            .spacing(8)
                            .fill()
                            .max_width(220)
                            .align_items(Align::Center)
                            .children(|b| {
                                b.canvas(Color::TRANSPARENT)
                                    .height(134)
                                    .align(Align::Stretch)
                                    .focusable()
                                    .cursor(CursorShape::Pointer)
                                    .on_event(if dark {
                                        |e| Msg::Tile(true, e)
                                    } else {
                                        |e| Msg::Tile(false, e)
                                    })
                                    .bind(&mut ids.tiles[k]);
                                b.label(name);
                            });
                    }
                });
                b.caption(crate::theme_caption(s.dark))
                    .wrap()
                    .bind(&mut ids.theme_caption);
            });
            b.card().spacing(12).children(|b| {
                b.heading(tr("Personalization"));
                setting_row(
                    b,
                    tr("Wallpaper"),
                    tr("Background style for the desktop."),
                    |b| {
                        b.segmented(
                            &[tr("MaxOS"), tr("Waves"), tr("Aurora"), tr("Minimal")],
                            (s.wallpaper as usize).min(3),
                        )
                        .on_select(Msg::Wallpaper)
                        .bind(&mut ids.wallpaper);
                    },
                );
                b.separator();
                setting_row(
                    b,
                    tr("Accent colour"),
                    tr("Highlight colour for buttons, focus rings and active items."),
                    |b| {
                        b.segmented(
                            &[tr("Mint"), tr("Blue"), tr("Violet"), tr("Amber"), tr("Coral")],
                            (s.accent as usize).min(4),
                        )
                        .on_select(Msg::Accent)
                        .bind(&mut ids.accent);
                    },
                );
            });
            b.card().spacing(12).children(|b| {
                b.heading(tr("Desktop & Taskbar"));
                setting_row(
                    b,
                    tr("Desktop icons"),
                    tr("Size of icons on the desktop grid."),
                    |b| {
                        b.segmented(
                            &[tr("Small"), tr("Medium"), tr("Large")],
                            (s.desktop_icon_size as usize).min(2),
                        )
                        .on_select(Msg::DesktopIconSize)
                        .bind(&mut ids.desktop_icon_size);
                    },
                );
                b.separator();
                setting_row(
                    b,
                    tr("Compact taskbar"),
                    tr("Use a slimmer bottom bar to leave more room for windows."),
                    |b| {
                        b.switch(s.panel_compact)
                            .on_toggle(Msg::PanelCompact)
                            .bind(&mut ids.panel_compact);
                    },
                );
            });
            b.card().children(|b| {
                b.heading(tr("Motion"));
                setting_row(
                    b,
                    tr("Reduce motion"),
                    tr("Windows, menus and the launcher appear without animating."),
                    |b| {
                        b.switch(s.reduce_motion)
                            .on_toggle(Msg::Motion)
                            .bind(&mut ids.motion);
                    },
                );
            });
        },
    )
}

fn display(b: &mut Builder<'_, Msg>, ids: &mut Ids, s: &Settings) -> WidgetId {
    let choices: Vec<String> = s.resolution_choices().into_iter().map(res_text).collect();
    let refs: Vec<&str> = choices.iter().map(String::as_str).collect();
    let labels = SCALES.map(|p| format!("{p} %"));
    let scale_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let current = SCALES.iter().position(|&p| p == s.scale).unwrap_or(0);
    page(
        b,
        tr("Display"),
        tr("Screen resolution and the size of everything on it. Changes apply at once."),
        |b| {
            b.card().children(|b| {
                b.heading(tr("Resolution"));
                setting_row(
                    b,
                    tr("Screen resolution"),
                    tr("More pixels: sharper text at a larger scale, or more room at 100 %."),
                    |b| {
                        b.dropdown(&refs, 0)
                            .width(190)
                            .on_select(Msg::Resolution)
                            .bind(&mut ids.resolution);
                    },
                );
                b.label("")
                    .tone(Tone::Danger)
                    .small()
                    .wrap()
                    .visible(false)
                    .bind(&mut ids.display_error);
            });
            b.card().spacing(10).children(|b| {
                b.heading(tr("Scale"));
                b.caption(tr("Makes text, controls and windows larger without blurring them."))
                    .wrap();
                b.segmented(&scale_refs, current)
                    .on_select(Msg::Scale)
                    .bind(&mut ids.scale);
                b.label("").bind(&mut ids.looks_like);
                b.caption("")
                    .wrap()
                    .visible(false)
                    .bind(&mut ids.scale_note);
            });
        },
    )
}

fn keyboard(b: &mut Builder<'_, Msg>, ids: &mut Ids) -> WidgetId {
    page(
        b,
        tr("Keyboard"),
        tr("The layout applies to every app from the next key you press."),
        |b| {
            b.card().spacing(10).children(|b| {
                b.heading(tr("Language"));
                let names = maxos_i18n::Lang::ALL.map(|l| l.native_name());
                b.radio(&names, Some(0))
                    .on_select(Msg::Language)
                    .bind(&mut ids.language);
                b.caption(tr("Choose the language of the interface. Translations are added app by app; texts that are not translated yet stay in English."))
                    .wrap();
            });
            b.card().spacing(10).children(|b| {
                b.heading(tr("Layout"));
                b.radio(
                    &[
                        "English (US) \u{2014} QWERTY",
                        "Fran\u{e7}ais \u{2014} AZERTY",
                        "Espa\u{f1}ol (Latinoam\u{e9}rica) \u{2014} QWERTY",
                    ],
                    Some(0),
                )
                .on_select(Msg::Layout)
                .bind(&mut ids.layout);
                b.caption(crate::layout_hint("us"))
                    .wrap()
                    .bind(&mut ids.layout_hint);
            });
            b.card().spacing(10).children(|b| {
                b.heading(tr("Try it"));
                b.text_field("")
                    .placeholder(tr("Type here to test the layout"))
                    .on_change(Msg::Typed)
                    .bind(&mut ids.test_field);
                b.caption(
                    tr("Tip: the layout chip on the panel, next to the clock, switches layouts too."),
                )
                .wrap();
            });
        },
    )
}

fn date_time(b: &mut Builder<'_, Msg>, ids: &mut Ids, s: &Settings) -> WidgetId {
    let items = clock::zone_items();
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    page(
        b,
        tr("Date & time"),
        tr("The panel clock and every app use this time zone."),
        |b| {
            b.card().spacing(4).children(|b| {
                b.row()
                    .spacing(16)
                    .align_items(Align::Center)
                    .children(|b| {
                        b.icon(Icon::Clock, 40).tone(Tone::Accent);
                        b.column().spacing(2).fill().children(|b| {
                            b.label("--:--:--")
                                .role(TextRole::Title)
                                .bind(&mut ids.time);
                            b.label("").bind(&mut ids.date);
                            b.caption(&clock::zone_caption(s.tz_minutes))
                                .bind(&mut ids.zone_caption);
                        });
                    });
            });
            b.card().children(|b| {
                b.heading(tr("Time zone"));
                setting_row(
                    b,
                    tr("Region"),
                    tr("Fixed offsets: daylight saving time is not applied."),
                    |b| {
                        b.dropdown(&refs, clock::zone_index(s.tz_minutes))
                            .width(230)
                            .on_select(Msg::Zone)
                            .bind(&mut ids.zone);
                    },
                );
                b.separator();
                // The slider gets a line of its own: it stays usable in a half-screen window.
                b.column()
                    .spacing(6)
                    .insets(Insets::new(0, 6, 0, 4))
                    .children(|b| {
                        b.row().spacing(12).children(|b| {
                            b.column().spacing(2).fill().children(|b| {
                                b.label(tr("Offset from UTC"));
                                b.caption(tr("Drag, or use the arrow keys: 15-minute steps."))
                                    .wrap();
                            });
                            b.label(&clock::offset_text(s.tz_minutes))
                                .width(96)
                                .text_align(TextAlign::Right)
                                .bind(&mut ids.offset_value);
                        });
                        b.slider(
                            clock::MIN_OFFSET as f32,
                            clock::MAX_OFFSET as f32,
                            s.tz_minutes as f32,
                        )
                        .step(15.0)
                        .align(Align::Stretch)
                        .on_change(Msg::Offset)
                        .bind(&mut ids.offset);
                    });
            });
            b.card().children(|b| {
                b.heading(tr("Clock"));
                setting_row(
                    b,
                    tr("24-hour time"),
                    tr("Off: 12-hour time with AM and PM."),
                    |b| {
                        b.switch(s.clock_24h)
                            .on_toggle(Msg::Clock24)
                            .bind(&mut ids.clock24);
                    },
                );
            });
            b.card().spacing(10).children(|b| {
                b.heading(tr("Set date and time manually"));
                b.caption(tr("Adjust the system clock using your current time zone."))
                    .wrap();
                let months = [
                    tr("January"),
                    tr("February"),
                    tr("March"),
                    tr("April"),
                    tr("May"),
                    tr("June"),
                    tr("July"),
                    tr("August"),
                    tr("September"),
                    tr("October"),
                    tr("November"),
                    tr("December"),
                ];
                b.column().spacing(6).children(|b| {
                    b.label(tr("Date")).dim().small();
                    b.row().spacing(12).align_items(Align::Center).children(|b| {
                        b.dropdown(&months, 0)
                            .width(136)
                            .on_select(Msg::DtMonth)
                            .bind(&mut ids.dt_month);
                        b.row().spacing(4).align_items(Align::Center).children(|b| {
                            b.button("\u{2212}").on_click(Msg::DtStep { field: 1, delta: -1 });
                            b.label("01")
                                .width(26)
                                .text_align(TextAlign::Center)
                                .bind(&mut ids.dt_day_lbl);
                            b.button("+").on_click(Msg::DtStep { field: 1, delta: 1 });
                        });
                        b.row().spacing(4).align_items(Align::Center).children(|b| {
                            b.button("\u{2212}").on_click(Msg::DtStep { field: 0, delta: -1 });
                            b.label("2026")
                                .width(44)
                                .text_align(TextAlign::Center)
                                .bind(&mut ids.dt_year_lbl);
                            b.button("+").on_click(Msg::DtStep { field: 0, delta: 1 });
                        });
                    });
                });
                b.separator();
                b.column().spacing(6).children(|b| {
                    b.label(tr("Time")).dim().small();
                    b.row().spacing(8).align_items(Align::Center).children(|b| {
                        b.row().spacing(4).align_items(Align::Center).children(|b| {
                            b.button("\u{2212}").on_click(Msg::DtStep { field: 2, delta: -1 });
                            b.label("00")
                                .width(26)
                                .text_align(TextAlign::Center)
                                .bind(&mut ids.dt_hour_lbl);
                            b.button("+").on_click(Msg::DtStep { field: 2, delta: 1 });
                        });
                        b.label(":");
                        b.row().spacing(4).align_items(Align::Center).children(|b| {
                            b.button("\u{2212}").on_click(Msg::DtStep { field: 3, delta: -1 });
                            b.label("00")
                                .width(26)
                                .text_align(TextAlign::Center)
                                .bind(&mut ids.dt_min_lbl);
                            b.button("+").on_click(Msg::DtStep { field: 3, delta: 1 });
                        });
                        b.label(":");
                        b.row().spacing(4).align_items(Align::Center).children(|b| {
                            b.button("\u{2212}").on_click(Msg::DtStep { field: 4, delta: -1 });
                            b.label("00")
                                .width(26)
                                .text_align(TextAlign::Center)
                                .bind(&mut ids.dt_sec_lbl);
                            b.button("+").on_click(Msg::DtStep { field: 4, delta: 1 });
                        });
                    });
                });
                b.separator();
                b.row()
                    .spacing(10)
                    .min_height(38)
                    .align_items(Align::Center)
                    .children(|b| {
                        b.column().spacing(2).fill().children(|b| {
                            b.label("").small().bind(&mut ids.dt_preview);
                            b.label("").small().dim().wrap().bind(&mut ids.dt_status);
                        });
                        b.button(tr("Current")).on_click(Msg::FillDateTime);
                        b.button(tr("Apply")).primary().on_click(Msg::ApplyDateTime);
                    });
            });
        },
    )
}

fn storage(b: &mut Builder<'_, Msg>, ids: &mut Ids) -> WidgetId {
    page(
        b,
        tr("Storage"),
        tr("The persistent data volume, where your files and settings live."),
        |b| {
            ids.volumes = b.card().spacing(10).visible(false).children(|_| {});
            ids.disk_box = b.card().spacing(10).children(|b| {
                b.row()
                    .spacing(14)
                    .align_items(Align::Center)
                    .children(|b| {
                        b.icon(Icon::Folder, 32).tone(Tone::Accent);
                        b.column().spacing(2).fill().children(|b| {
                            b.heading(tr("Data volume"));
                            b.caption(tr("Mounted at /data \u{b7} maxos-fs, copy-on-write"));
                        });
                        b.label(tr("Writable")).dim().bind(&mut ids.disk_state);
                    });
                b.progress(0.0).bind(&mut ids.usage);
                b.row().children(|b| {
                    b.label("").fill().bind(&mut ids.usage_text);
                    b.label("").dim().bind(&mut ids.free_text);
                });
                ids.ro_box = b.row().spacing(10).visible(false).children(|b| {
                    b.icon(Icon::Warning, 18).tone(Tone::Warning);
                    b.label(tr("The volume is read-only: changes apply now but are lost at reboot."))
                        .wrap()
                        .fill();
                });
                b.separator();
                b.label("").small().dim().wrap().bind(&mut ids.prefs_text);
            });
            ids.nodisk_box = b.card().spacing(10).visible(false).children(|b| {
                b.row()
                    .spacing(14)
                    .align_items(Align::Center)
                    .children(|b| {
                        b.icon(Icon::Warning, 32).tone(Tone::Warning);
                        b.column().spacing(2).fill().children(|b| {
                            b.heading(tr("No disk attached"));
                            b.caption(tr("There is no /data volume on this machine."));
                        });
                    });
                b.label(tr("Settings still apply right away, but they last only until the next reboot. \
                 Start the machine with a disk (cargo xtask run attaches one) to keep them."))
                .wrap();
            });
            b.row().children(|b| {
                b.spacer();
                b.button(tr("Refresh"))
                    .icon(Icon::Refresh)
                    .on_click(Msg::Refresh);
            });
        },
    )
}

pub(crate) fn draw_about_logo(ui: &mut Ui<Msg>, id: WidgetId) {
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
        d.canvas.fill_circle(nx, ny, (side * (34.0 / 256.0)).max(3.0), t.colors.accent.fade(60));
        d.canvas.fill_circle(nx, ny, (side * (22.0 / 256.0)).max(2.2), t.colors.accent);
    });
}

fn about(b: &mut Builder<'_, Msg>, ids: &mut Ids) -> WidgetId {
    let si = sysinfo::system().ok();
    let cpus = si.map_or(1, |s| s.cpu_count);
    let mem = si.map_or(0, |s| s.total_ram / (1024 * 1024));
    page(
        b,
        tr("About"),
        tr("This computer and the system running on it."),
        |b| {
            b.card().spacing(12).children(|b| {
                b.row()
                    .spacing(16)
                    .align_items(Align::Center)
                    .children(|b| {
                        b.canvas(Color::TRANSPARENT)
                            .width(48)
                            .height(48)
                            .on_event(Msg::AboutLogo)
                            .bind(&mut ids.about_logo);
                        b.column().spacing(2).fill().children(|b| {
                            b.title("MaxOS");
                            b.caption(&maxos_i18n::tr_fmt("Version {0} \u{b7} {1}", &[env!("CARGO_PKG_VERSION"), about_platform()]));
                        });
                    });
                b.separator();
                for (k, v) in [
                    (
                        tr("Processor"),
                        if cpus == 1 {
                            maxos_i18n::tr_fmt("{0} \u{d7} {1} CPU", &[&format!("{}", cpus), about_arch()])
                        } else {
                            maxos_i18n::tr_fmt("{0} \u{d7} {1} CPUs", &[&format!("{}", cpus), about_arch()])
                        },
                    ),
                    (tr("Memory"), format!("{} MiB", mem)),
                ] {
                    b.row().spacing(16).min_height(28).align_items(Align::Center).children(|b| {
                        b.label(k).dim().width(110);
                        b.label(&v).fill();
                    });
                }
            });
            b.row().children(|b| {
                b.spacer();
                b.button(tr("More about this system\u{2026}"))
                    .icon(Icon::Info)
                    .on_click(Msg::OpenAbout);
            });
        },
    )
}

/// Architecture name for the "Processor" row of "About" (same logic as `user/about`).
fn about_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    }
}

/// Architecture and machine for the header line of "About" (the arm64 build targets QEMU `virt`).
fn about_platform() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64 \u{b7} QEMU virt"
    } else {
        "x86_64"
    }
}

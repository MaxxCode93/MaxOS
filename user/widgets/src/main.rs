//! widgets: the maxos-ui gallery as a live, resizable window — buttons, toggles, sliders, text
//! fields, a text area, a long list, dropdowns, tabs and popup menus — so input routing, text
//! entry, scrolling, popups, focus and resize are all exercised for real. Every interaction
//! is echoed in the status bar (and on the serial console, for automated checks).

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use maxos_app::{Context, Notification, WindowOptions};
use maxos_i18n::{tr, tr_fmt};
use maxos_rt::println;
use maxos_ui::*;

maxos_rt::entry!(main);

#[derive(Clone, Debug)]
enum Msg {
    Tab(usize),
    Button(&'static str),
    Check(bool),
    Switch(bool),
    Radio(usize),
    Slider(f32),
    Segment(usize),
    Dropdown(usize),
    Name,
    Submit,
    Notes,
    Select(usize),
    Activate(usize),
    Context(usize),
    Menu(&'static str),
    Notify,
    NotifClosed(u32, u8),
}

const PAGES: [&str; 4] = ["Controls", "Text", "List", "Settings"];

#[derive(Default)]
struct Widgets {
    pages: Vec<WidgetId>,
    status: WidgetId,
    slider_value: WidgetId,
    progress: WidgetId,
    name: WidgetId,
    echo: WidgetId,
    notes: WidgetId,
    list: WidgetId,
    clicks: u32,
    cx: Option<Context<Msg>>,
}

impl Widgets {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>) -> Widgets {
        let mut w = Widgets { cx: Some(cx.clone()), ..Widgets::default() };
        cx.on_notification_closed(|id, reason| Msg::NotifClosed(id, reason));
        let rows: Vec<String> = (1..=200)
            .map(|i| tr_fmt("Row {0} \u{b7} item number {1}", &[format!("{i:03}").as_str(), format!("{i}").as_str()]))
            .collect();
        ui.build(|b| {
            b.column().fill().children(|b| {
                b.column().insets(Insets::new(20, 14, 20, 0)).spacing(10).style(PanelStyle::Toolbar).children(|b| {
                    b.title("Widgets");
                    b.tabs(&[tr("Controls"), tr("Text"), tr("List"), tr("Settings")], 0).on_select(Msg::Tab);
                });
                b.stack().fill().children(|b| {
                    let p = controls_page(b, &mut w);
                    w.pages.push(p);
                    let p = text_page(b, &mut w);
                    w.pages.push(p);
                    let p = b.column().fill().padding(16).spacing(8).visible(false).children(|b| {
                        b.caption(tr("200 rows: wheel or drag the scrollbar; right-click a row for a menu."));
                        b.list(rows)
                            .fill()
                            .on_select(Msg::Select)
                            .on_activate(Msg::Activate)
                            .on_context_menu(Msg::Context)
                            .bind(&mut w.list);
                    });
                    w.pages.push(p);
                    w.pages.push(settings_page(b));
                });
                b.row().insets(Insets::new(20, 10, 20, 10)).spacing(8).style(PanelStyle::StatusBar).children(|b| {
                    b.label(tr("Ready")).dim().small().fill().bind(&mut w.status);
                });
            });
        });
        w
    }

    fn status(&self, ui: &mut Ui<Msg>, text: &str) {
        println!("widgets: {}", text);
        ui.set_text(self.status, text);
    }
}

fn controls_page(b: &mut Builder<'_, Msg>, w: &mut Widgets) -> WidgetId {
    b.scroll().fill().padding(20).spacing(14).children(|b| {
        b.heading(tr("Buttons"));
        b.row().spacing(8).children(|b| {
            b.button(tr("Primary"))
                .primary()
                .on_click(Msg::Button("Primary"));
            b.button(tr("Secondary")).on_click(Msg::Button("Secondary"));
            b.button(tr("Delete"))
                .icon(Icon::Trash)
                .destructive()
                .on_click(Msg::Button("Delete"));
            b.button(tr("Flat")).flat().on_click(Msg::Button("Flat"));
            b.button(tr("Disabled")).enabled(false);
            b.button(tr("Notify")).icon(Icon::Info).on_click(Msg::Notify);
        });
        b.row().spacing(4).children(|b| {
            for (i, n, tip) in [
                (Icon::Plus, "Plus", tr("Plus")),
                (Icon::Edit, "Edit", tr("Edit")),
                (Icon::Copy, "Copy", tr("Copy")),
                (Icon::Search, "Search", tr("Search")),
                (Icon::Settings, "Settings", tr("Settings")),
            ] {
                b.icon_button(i).tooltip(tip).on_click(Msg::Button(n));
            }
        });
        b.heading(tr("Toggles"));
        b.row().spacing(18).children(|b| {
            b.checkbox(tr("Checkbox"), true).on_toggle(Msg::Check);
            b.checkbox(tr("Disabled"), false).enabled(false);
            b.switch(false).text(tr("Switch")).on_toggle(Msg::Switch);
        });
        b.radio(&[tr("Small"), tr("Medium"), tr("Large")], Some(1))
            .horizontal()
            .on_select(Msg::Radio);
        b.heading(tr("Values"));
        b.row().spacing(12).children(|b| {
            b.slider(0.0, 100.0, 40.0).width(260).on_change(Msg::Slider);
            b.label("40")
                .width(36)
                .text_align(TextAlign::Right)
                .bind(&mut w.slider_value);
        });
        b.progress(0.4).width(308).bind(&mut w.progress);
        b.segmented(&[tr("Day"), tr("Week"), tr("Month"), tr("Year")], 1)
            .on_select(Msg::Segment);
        b.row().spacing(8).children(|b| {
            b.label(tr("Dropdown"));
            b.dropdown(&[tr("Lagoon"), tr("Ember"), tr("Iris"), tr("Moss"), tr("Graphite")], 0)
                .width(160)
                .on_select(Msg::Dropdown);
        });
    })
}

fn text_page(b: &mut Builder<'_, Msg>, w: &mut Widgets) -> WidgetId {
    b.column()
        .fill()
        .padding(20)
        .spacing(10)
        .visible(false)
        .children(|b| {
            b.label(tr("Name")).small().dim();
            b.text_field("")
                .placeholder(tr("Type here, Enter to submit"))
                .on_change(Msg::Name)
                .on_submit(Msg::Submit)
                .bind(&mut w.name);
            b.label(&tr_fmt("You typed: {0}", &[""])).bind(&mut w.echo);
            b.label(tr("Notes")).small().dim();
            b.text_area(
                tr("Multi-line text.\nArrows, Home/End, Shift+selection, Ctrl+A/C/X/V, Ctrl+Z."),
            )
            .fill()
            .on_change(Msg::Notes)
            .bind(&mut w.notes);
        })
}

/// A "label ............ control" row inside a card.
fn setting_row(
    b: &mut Builder<'_, Msg>,
    title: &str,
    hint: &str,
    control: impl FnOnce(&mut Builder<'_, Msg>),
) {
    b.row().spacing(16).min_height(40).children(|b| {
        b.column().spacing(2).fill().children(|b| {
            b.label(title);
            if !hint.is_empty() {
                b.caption(hint);
            }
        });
        control(b);
    });
}

fn settings_page(b: &mut Builder<'_, Msg>) -> WidgetId {
    b.scroll()
        .fill()
        .insets(Insets::new(20, 16, 20, 16))
        .spacing(16)
        .visible(false)
        .children(|b| {
            for (k, card) in [tr("Look and feel"), tr("Desktop"), tr("Sound"), tr("Privacy"), tr("Updates")]
                .iter()
                .enumerate()
            {
                b.card().children(|b| {
                    b.heading(card);
                    setting_row(b, tr("Enabled"), tr("A switch in a card"), |b| {
                        b.switch(k % 2 == 0).on_toggle(Msg::Switch);
                    });
                    b.separator();
                    setting_row(b, tr("Level"), "", |b| {
                        b.slider(0.0, 100.0, 20.0 * k as f32)
                            .width(180)
                            .on_change(Msg::Slider);
                    });
                    b.separator();
                    setting_row(b, tr("Mode"), tr("Pick one"), |b| {
                        b.dropdown(&[tr("Automatic"), tr("Manual"), tr("Off")], 0)
                            .width(140)
                            .on_select(Msg::Dropdown);
                    });
                });
            }
        })
}

impl App for Widgets {
    type Msg = Msg;
    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        match msg {
            Msg::Tab(k) => {
                for (i, p) in self.pages.iter().enumerate() {
                    ui.set_visible(*p, i == k);
                }
                self.status(ui, &format!("tab {}", PAGES.get(k).unwrap_or(&"?")));
            }
            Msg::Button(n) => {
                self.clicks += 1;
                self.status(ui, &format!("clicked {} ({} clicks)", n, self.clicks));
            }
            Msg::Check(on) => self.status(ui, &format!("checkbox {}", on)),
            Msg::Switch(on) => self.status(ui, &format!("switch {}", on)),
            Msg::Radio(k) => self.status(ui, &format!("radio {}", k)),
            Msg::Slider(v) => {
                ui.set_text(self.slider_value, &format!("{}", v as i32));
                ui.set_value(self.progress, v / 100.0);
                self.status(ui, &format!("slider {}", v as i32));
            }
            Msg::Segment(k) => self.status(ui, &format!("segment {}", k)),
            Msg::Dropdown(k) => self.status(ui, &format!("dropdown {}", k)),
            Msg::Name => {
                let t = String::from(ui.text(self.name));
                ui.set_text(self.echo, &tr_fmt("You typed: {0}", &[t.as_str()]));
                self.status(ui, &format!("text {:?}", t));
            }
            Msg::Submit => {
                let t = String::from(ui.text(self.name));
                self.status(ui, &format!("submitted {:?}", t));
            }
            Msg::Notes => {
                let n = ui.text(self.notes).chars().count();
                self.status(ui, &format!("notes: {} characters", n));
            }
            Msg::Select(i) => self.status(ui, &format!("selected row {}", i + 1)),
            Msg::Activate(i) => self.status(ui, &format!("opened row {}", i + 1)),
            Msg::Context(i) => {
                let at = ui.pointer().unwrap_or_default();
                ui.popup_menu(
                    at,
                    alloc::vec![
                        MenuItem::new(tr("Open"), Msg::Menu("open")).icon(Icon::FileText),
                        MenuItem::new(tr("Copy"), Msg::Menu("copy")).icon(Icon::Copy),
                        MenuItem::separator(),
                        MenuItem::new(tr("Delete"), Msg::Menu("delete"))
                            .icon(Icon::Trash)
                            .danger(),
                    ],
                    None,
                );
                self.status(ui, &format!("menu for row {}", i + 1));
            }
            Msg::Menu(what) => self.status(ui, &format!("menu: {}", what)),
            Msg::Notify => {
                self.clicks += 1;
                if let Some(cx) = &self.cx {
                    cx.notify(
                        Notification::new(tr("Hello from Widgets"))
                            .body(&format!("Notification number {} from the gallery app.", self.clicks)),
                    );
                }
                self.status(ui, &format!("notification {} sent", self.clicks));
            }
            Msg::NotifClosed(id, reason) => {
                self.status(ui, &format!("notification {} closed (reason {})", id, reason))
            }
        }
    }
}

fn main() -> i32 {
    maxos_app::run(
        WindowOptions::new("Widgets", 720, 520)
            .app("Widgets", Icon::Grid)
            .min_size(420, 320),
        Widgets::new,
    )
}

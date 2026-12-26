//! Native MaxOS desktop window for `aichat` (`libs/ui` + `libs/app`).
//!
//! Model loading and inference run on a background `maxos_rt::thread` so the UI thread
//! never freezes and can repaint live `%` progress and streamed tokens smoothly.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

use aichat::ChatState;
use maxos_agent::local::LocalEngine;
use maxos_llm::par::{Pool, Waiter};
use maxos_rt::{sys, sysinfo};
use core::sync::atomic::AtomicU32;
use maxos_app::dialogs::{DialogMsg, Dialogs, FileDialog};
use maxos_app::{Context, SourceId, WindowOptions};
use maxos_llm::{Error as LlmError, GgufReader, LoadStep, ModelLoader, Sampler};
use maxos_rt::fs::{File, SeekFrom};
use maxos_rt::println;
use maxos_rt::sync::Mutex;
use maxos_rt::thread;
use maxos_rt::time::Instant;
use maxos_ui::*;
use alloc::boxed::Box;
use maxos_gfx::{Color, Font};

#[path = "paint.rs"]
mod paint;

/// El botón «Detener» la pone a true; `generate` la mira antes de cada token.
static STOP: AtomicBool = AtomicBool::new(false);
/// Tokens del prompt ya leídos y por leer, para la cabecera.
static PROMPT_DONE: AtomicUsize = AtomicUsize::new(0);
static PROMPT_TOTAL: AtomicUsize = AtomicUsize::new(0);

maxos_rt::entry!(main);

const DEFAULT_MAX_TOKENS: usize = 256;

#[derive(Clone, Debug)]
enum Msg {
    OpenModel,
    OpenChosen(Option<String>),
    Cancel,
    Poll,
    Clear,
    Open(usize),
    Send,
    Typing,
    Stop,
    Continue,
    Suggest(usize),
    Copy(usize, usize),
    CopyReply(usize),
    Piece(u8, CanvasEvent),
    Resize(Size),
    Theme,
    Dialog(DialogMsg),
}

/// Sugerencias de la pantalla de inicio: texto del botón y lo que pone en la entrada.
const SUGGESTIONS: [(&str, &str); 4] = [
    ("Escribir código", "Escribe una función en Rust que "),
    ("Cazar un error", "Explica este error del compilador: "),
    ("Explicar", "Explica cómo funciona FAT32"),
    ("Conversar", ""),
];

impl From<DialogMsg> for Msg {
    fn from(m: DialogMsg) -> Msg {
        Msg::Dialog(m)
    }
}

struct Futex;

impl Waiter for Futex {
    fn wait(&self, word: &AtomicU32, expected: u32) {
        let _ = sys::futex_wait(word.as_ptr(), expected, u64::MAX);
    }
    fn wake_all(&self, word: &AtomicU32) {
        let _ = sys::futex_wake(word.as_ptr(), u32::MAX);
    }
}

static POOL: Pool = Pool::new(&Futex);

/// One inference thread per CPU: the caller of `generate` plus these.
fn start_workers() {
    let cpus = sysinfo::system().map_or(1, |s| s.cpu_count);
    for _ in 1..cpus.min(8) {
        if thread::spawn(|| POOL.worker()).is_ok() {
            POOL.add_worker();
        }
    }
}

struct RtFileReader {
    file: File,
    cancel: Arc<AtomicBool>,
}

impl GgufReader for RtFileReader {
    fn read_at(&mut self, offset: u64, dst: &mut [u8]) -> Result<(), LlmError> {
        let mut done = 0usize;
        while done < dst.len() {
            if self.cancel.load(Ordering::Acquire) {
                return Err(LlmError::Io);
            }
            let chunk_end = (done + 1024 * 1024).min(dst.len());
            let n = self
                .file
                .read_at(&mut dst[done..chunk_end], offset + done as u64)
                .map_err(|_| LlmError::Io)?;
            if n == 0 {
                return Err(LlmError::Truncated);
            }
            done += n;
        }
        Ok(())
    }
}

enum WorkerEvent {
    None,
    Loaded(String, LocalEngine),
    LoadFailed(String, String),
    Generated(LocalEngine, String, usize),
}

struct SharedWorker {
    busy: AtomicBool,
    cancel: Arc<AtomicBool>,
    percent: AtomicU8,
    done_layers: AtomicUsize,
    total_layers: AtomicUsize,
    dropped: AtomicUsize,
    tokens: AtomicUsize,
    streaming_text: Mutex<String>,
    result: Mutex<WorkerEvent>,
}

impl SharedWorker {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            busy: AtomicBool::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
            percent: AtomicU8::new(0),
            done_layers: AtomicUsize::new(0),
            total_layers: AtomicUsize::new(0),
            dropped: AtomicUsize::new(0),
            tokens: AtomicUsize::new(0),
            streaming_text: Mutex::new(String::new()),
            result: Mutex::new(WorkerEvent::None),
        })
    }
}

// Ids de las piezas dibujadas (cada una es un lienzo).
const NEW: u8 = 0;
const OPEN: u8 = 1;
const SEND: u8 = 2;
const CANCEL: u8 = 3;
const STOP_BTN: u8 = 4;
const MORE: u8 = 5;
const CARD: u8 = 6; // 6..=9
const RECENT: u8 = 10;
const FOOTER: u8 = 11;
const HEADER: u8 = 12;
const HERO: u8 = 13;
const LOADV: u8 = 14;
const ROW: u8 = 15; // una pieza por fila de «Recientes»
const PIECES: usize = ROW as usize + aichat::MAX_RECENTS;

/// Segunda línea de cada tarjeta de inicio.
const SUBTITLES: [&str; 4] = [
    "Una función en Rust",
    "Pega el mensaje del compilador",
    "Cómo funciona FAT32",
    "Cualquier pregunta",
];

static BOLD: &[u8] = include_bytes!("../../../assets/fonts/Lato-Bold.ttf");

fn ev<const ID: u8>(e: CanvasEvent) -> Msg {
    Msg::Piece(ID, e)
}

fn piece(b: &mut Builder<'_, Msg>, ids: &mut [WidgetId; PIECES], id: u8, f: fn(CanvasEvent) -> Msg, w: i32, h: i32, under: Color) {
    let c = b.canvas(under).height(h).on_event(f);
    let c = if w > 0 { c.width(w) } else if w < 0 { c.fill() } else { c };
    let c = if matches!(id, NEW..=9) || id >= ROW { c.focusable() } else { c };
    ids[id as usize] = c.id();
}

struct AiChatApp {
    cx: Context<Msg>,
    state: ChatState,
    dialogs: Dialogs<Msg>,
    bold: &'static Font<'static>,
    ids: [WidgetId; PIECES],
    sidebar: WidgetId,
    top: WidgetId,
    bottom: WidgetId,
    pad_l: WidgetId,
    pad_r: WidgetId,
    cards: WidgetId,
    loading: WidgetId,
    stop_row: WidgetId,
    more_row: WidgetId,
    chat: WidgetId,
    history: WidgetId,
    live: WidgetId,
    live_text: String,
    input: WidgetId,
    active_job: Option<Arc<SharedWorker>>,
    poll_timer: Option<SourceId>,
    loading_label: Option<(String, u64)>,
    load: (u8, usize, usize),
    note: Option<String>,
    gen_start: Option<Instant>,
    hover: Option<u8>,
    down: Option<u8>,
    busy: bool,
    cut: bool,
    generating: bool,
    ctx_used: usize,
    ctx_total: usize,
}

impl AiChatApp {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>) -> Self {
        let none = WidgetId::NONE;
        let mut ids = [none; PIECES];
        let (mut sidebar, mut top, mut bottom, mut pad_l, mut pad_r) = (none, none, none, none, none);
        let (mut cards, mut loading, mut stop_row, mut more_row) = (none, none, none, none);
        let (mut chat, mut input) = (none, none);
        let (mut history, mut live) = (none, none);
        let colors = ui.theme().colors;
        let (bg, chrome, surface) = (colors.bg, colors.chrome, colors.surface);

        ui.build(|b| {
            b.row().spacing(0).align_items(Align::Stretch).fill().children(|b| {
                b.column()
                    .width(240)
                    .spacing(0)
                    .style(PanelStyle::Sidebar)
                    .bind(&mut sidebar)
                    .children(|b| {
                        b.column()
                            .insets(Insets::new(10, 12, 11, 0))
                            .spacing(6)
                            .children(|b| {
                                piece(b, &mut ids, NEW, ev::<NEW>, 0, 44, chrome);
                                piece(b, &mut ids, RECENT, ev::<RECENT>, 0, 28, chrome);
                                let rows: [fn(CanvasEvent) -> Msg; aichat::MAX_RECENTS] =
                                    [ev::<15>, ev::<16>, ev::<17>, ev::<18>, ev::<19>, ev::<20>];
                                for (i, f) in rows.into_iter().enumerate() {
                                    piece(b, &mut ids, ROW + i as u8, f, 0, 44, chrome);
                                }
                            });
                        b.spacer();
                        piece(b, &mut ids, FOOTER, ev::<FOOTER>, 0, 132, chrome);
                    });

                b.column()
                    .insets(Insets::new(28, 12, 28, 18))
                    .spacing(16)
                    .fill()
                    .children(|b| {
                        b.row()
                            .style(PanelStyle::Card)
                            .padding(8)
                            .spacing(12)
                            .align_items(Align::Center)
                            .children(|b| {
                                piece(b, &mut ids, HEADER, ev::<HEADER>, -1, 44, surface);
                                piece(b, &mut ids, OPEN, ev::<OPEN>, 104, 44, surface);
                            });
                        b.row().spacing(0).align_items(Align::Stretch).fill().children(|b| {
                            b.column().width(24).bind(&mut pad_l);
                            b.column().spacing(16).fill().children(|b| {
                                b.spacer().bind(&mut top);
                                piece(b, &mut ids, HERO, ev::<HERO>, 0, 72, bg);
                                b.column()
                                    .spacing(12)
                                    .insets(Insets::new(0, 0, 0, 8))
                                    .bind(&mut cards)
                                    .children(|b| {
                                        b.row().spacing(12).children(|b| {
                                            piece(b, &mut ids, CARD, ev::<6>, -1, 76, bg);
                                            piece(b, &mut ids, CARD + 1, ev::<7>, -1, 76, bg);
                                        });
                                        b.row().spacing(12).children(|b| {
                                            piece(b, &mut ids, CARD + 2, ev::<8>, -1, 76, bg);
                                            piece(b, &mut ids, CARD + 3, ev::<9>, -1, 76, bg);
                                        });
                                    });
                                b.column().spacing(14).fill().bind(&mut loading).children(|b| {
                                    b.spacer();
                                    piece(b, &mut ids, LOADV, ev::<LOADV>, 0, 160, bg);
                                    b.row().spacing(0).children(|b| {
                                        b.column().width(32);
                                        piece(b, &mut ids, CANCEL, ev::<CANCEL>, 130, 44, bg);
                                    });
                                    b.spacer();
                                });
                                b.scroll().spacing(14).fill().bind(&mut chat).children(|b| {
                                    b.column().spacing(14).bind(&mut history);
                                    b.column().spacing(14).bind(&mut live);
                                });
                                b.row().bind(&mut stop_row).children(|b| {
                                    b.spacer();
                                    piece(b, &mut ids, STOP_BTN, ev::<STOP_BTN>, 176, 44, bg);
                                    b.spacer();
                                });
                                b.row().bind(&mut more_row).children(|b| {
                                    b.spacer();
                                    piece(b, &mut ids, MORE, ev::<MORE>, 176, 44, bg);
                                    b.spacer();
                                });
                                b.row()
                                    .style(PanelStyle::Card)
                                    .padding(6)
                                    .spacing(8)
                                    .align_items(Align::End)
                                    .children(|b| {
                                        b.text_area("")
                                            .placeholder("Escribe un mensaje… (Mayús+Enter: otra línea)")
                                            .plain()
                                            .height(44)
                                            .on_submit(Msg::Send)
                                            .on_change(Msg::Typing)
                                            .fill()
                                            .bind(&mut input);
                                        piece(b, &mut ids, SEND, ev::<SEND>, 46, 44, surface);
                                    });
                                b.spacer().bind(&mut bottom);
                            });
                            b.column().width(24).bind(&mut pad_r);
                        });
                    });
            });
        });
        ui.on_resize(Msg::Resize);
        cx.on_theme_change(|_| Msg::Theme);
        ui.focus(input);

        let bold = match Font::from_bytes(BOLD) {
            Ok(f) => &*Box::leak(Box::new(f)),
            Err(_) => ui.theme().fonts.ui,
        };
        let mut app = Self {
            cx: cx.clone(),
            state: ChatState::new(),
            dialogs: Dialogs::new(),
            bold,
            ids,
            sidebar,
            top,
            bottom,
            pad_l,
            pad_r,
            cards,
            loading,
            stop_row,
            more_row,
            chat,
            history,
            live,
            live_text: String::new(),
            input,
            active_job: None,
            poll_timer: None,
            loading_label: None,
            load: (0, 0, 0),
            note: None,
            gen_start: None,
            hover: None,
            down: None,
            busy: false,
            cut: false,
            generating: false,
            ctx_used: 0,
            ctx_total: 0,
        };
        app.refresh(ui);
        app
    }

    /// Vuelve a montar lo que depende del estado y redibuja las piezas.
    fn refresh(&mut self, ui: &mut Ui<Msg>) {
        let loading = self.loading_label.is_some();
        let home = !loading && self.state.messages.is_empty();
        let follow = ui.scrolled_to_end(self.chat);
        for id in [self.top, self.bottom, self.pad_l, self.pad_r, self.cards, self.ids[HERO as usize]] {
            ui.set_visible(id, home);
        }
        let recents = self.state.recent_titles().len();
        for i in 0..aichat::MAX_RECENTS {
            ui.set_visible(self.ids[usize::from(ROW) + i], i < recents);
        }
        ui.set_visible(self.loading, loading);
        ui.set_visible(self.chat, !loading && !home);
        ui.set_visible(self.stop_row, self.generating);
        ui.set_visible(self.more_row, self.cut && !self.busy);

        ui.rebuild(self.history, |_| {});
        ui.rebuild(self.live, |_| {});
        if !loading && !home {
            let width = self.chat_width(ui);
            for (m, (role, text)) in self.state.messages.iter().enumerate() {
                let user = matches!(role, maxos_agent::Role::User);
                self.add_message(ui, self.history, Some(m), user, text, width);
            }
            if self.generating {
                self.show_live(ui);
            }
        }
        if follow {
            ui.scroll_to_end(self.chat);
        }
        self.draw_all(ui);
    }

    /// Un lienzo de `h` píxeles al final de `parent`; deja pasar la rueda del ratón.
    fn canvas_block(ui: &mut Ui<Msg>, parent: WidgetId, under: Color, h: i32) -> WidgetId {
        let h = ui.scale().logical(h) + 1;
        let mut id = WidgetId::NONE;
        ui.append(parent, |b| {
            b.canvas(under).height(h).passive().bind(&mut id);
        });
        id
    }

    /// Un mensaje: la burbuja del usuario, o el texto y los bloques de código de la IA.
    /// `index` es `None` en la respuesta que se está escribiendo.
    fn add_message(
        &self,
        ui: &mut Ui<Msg>,
        parent: WidgetId,
        index: Option<usize>,
        user: bool,
        text: &str,
        width: i32,
    ) {
        let theme = *ui.theme();
        let bold = self.bold;
        let c = theme.colors;
        if user {
            let lay = paint::layout(&theme, bold, text, width * 3 / 4 - theme.px(32), false);
            let id = Self::canvas_block(ui, parent, c.bg, paint::bubble_height(&theme, &lay));
            ui.draw_canvas(id, |d| paint::bubble(d, bold, &lay));
            return;
        }
        let live = index.is_none();
        let mut segments = aichat::segments(text);
        if segments.is_empty() && live {
            segments.push(aichat::Segment { lang: None, text: "" });
        }
        let count = segments.len();
        for (n, seg) in segments.iter().enumerate() {
            let cursor = live && n + 1 == count;
            let Some(lang) = seg.lang else {
                let lay = paint::layout(&theme, bold, seg.text, width, true);
                let id = Self::canvas_block(ui, parent, c.bg, paint::prose_height(&theme, &lay));
                ui.draw_canvas(id, |d| paint::prose(d, bold, &lay, cursor));
                continue;
            };
            let rows = paint::code_layout(&theme, seg.text, lang, width - theme.px(34));
            let h = ui.scale().logical(paint::code_height(&theme, rows.len())) + 1;
            let mut id = WidgetId::NONE;
            ui.append(parent, |b| {
                b.column()
                    .style(PanelStyle::Card)
                    .spacing(0)
                    .insets(Insets::new(1, 1, 1, 8))
                    .children(|b| {
                        b.row()
                            .insets(Insets::new(15, 0, 0, 0))
                            .spacing(8)
                            .align_items(Align::Center)
                            .children(|b| {
                                b.label(aichat::text::file_name(lang)).dim().fill();
                                if let Some(m) = index {
                                    b.button("Copiar")
                                        .flat()
                                        .height(44)
                                        .on_click(Msg::Copy(m, n));
                                } else {
                                    b.column().width(1).height(44);
                                }
                            });
                        b.separator();
                        b.canvas(c.surface).height(h).passive().bind(&mut id);
                    });
            });
            ui.draw_canvas(id, |d| paint::code(d, &rows, cursor));
        }
        if let Some(m) = index {
            ui.append(parent, |b| {
                b.row().spacing(0).children(|b| {
                    b.button("Copiar respuesta")
                        .flat()
                        .height(32)
                        .on_click(Msg::CopyReply(m));
                    b.spacer();
                });
            });
        }
    }

    fn chat_width(&self, ui: &mut Ui<Msg>) -> i32 {
        ui.rect(self.chat).w - ui.px(10)
    }

    /// Rehace solo la respuesta en curso.
    fn show_live(&self, ui: &mut Ui<Msg>) {
        let width = self.chat_width(ui);
        ui.rebuild(self.live, |_| {});
        self.add_message(ui, self.live, None, false, &self.live_text, width);
    }

    fn draw_all(&self, ui: &mut Ui<Msg>) {
        for id in 0..PIECES as u8 {
            self.draw(ui, id);
        }
    }

    fn title(&self) -> &str {
        match self.state.messages.first() {
            Some((_, text)) => text.lines().next().unwrap_or(""),
            None => "",
        }
    }

    fn enabled(&self, id: u8) -> bool {
        !(self.busy && (matches!(id, NEW | OPEN | SEND) || id >= ROW))
    }

    /// Texto y color del estado de la cabecera.
    fn status(&self, t: &Theme) -> (String, Color) {
        let c = t.colors;
        if self.loading_label.is_some() {
            return (String::from("Cargando"), c.warning);
        }
        if self.generating {
            let tokens = self
                .active_job
                .as_ref()
                .map_or(0, |w| w.tokens.load(Ordering::Acquire));
            let ms = self.gen_start.as_ref().map_or(0, |s| s.elapsed().as_millis());
            let text = if tokens == 0 {
                let total = PROMPT_TOTAL.load(Ordering::Acquire);
                let done = PROMPT_DONE.load(Ordering::Acquire);
                if total > 8 && done < total {
                    format!("Leyendo el mensaje, {} %", done * 100 / total)
                } else {
                    String::from("Pensando")
                }
            } else {
                let x10 = tokens as u128 * 10_000 / u128::from(ms).max(1);
                format!("Generando, {}.{} tokens/s", x10 / 10, x10 % 10)
            };
            return (text, c.accent);
        }
        if let Some(note) = &self.note {
            return (note.clone(), c.warning);
        }
        if self.state.model_label.is_empty() {
            (String::from("Sin modelo"), c.text_dim)
        } else {
            (String::from("Listo"), c.accent)
        }
    }

    fn draw(&self, ui: &mut Ui<Msg>, id: u8) {
        let Some(&w) = self.ids.get(id as usize) else {
            return;
        };
        if !ui.is_visible(w) {
            return;
        }
        let bold = self.bold;
        let st = paint::Press {
            hover: self.hover == Some(id),
            down: self.down == Some(id),
            enabled: self.enabled(id),
        };
        let has_model = !self.state.model_label.is_empty();
        let model = if has_model {
            aichat::pretty_name(&self.state.model_label)
        } else {
            String::from("Sin modelo")
        };
        let loading = self.loading_label.as_ref();
        let title = self.title();
        let row = usize::from(id.saturating_sub(ROW));
        let row_title = if id >= ROW {
            self.state.recent_titles().get(row).copied().unwrap_or("")
        } else {
            ""
        };
        let current = self.state.current_row() == Some(row);
        let (status, status_color) = self.status(ui.theme());
        ui.draw_canvas(w, |d| {
            use paint::{Glyph, Look};
            let c = d.theme.colors;
            match id {
                NEW => paint::button(d, bold, c.chrome, Look::Primary, Glyph::Plus, "Nueva conversación", st),
                OPEN => paint::button(d, bold, c.surface, Look::Outline, Glyph::None, "Abrir .gguf", st),
                SEND => paint::button(d, bold, c.surface, Look::Primary, Glyph::Send, "", st),
                CANCEL => paint::button(d, bold, c.bg, Look::Outline, Glyph::None, "Cancelar carga", st),
                STOP_BTN => paint::button(d, bold, c.bg, Look::Outline, Glyph::Stop, "Detener respuesta", st),
                MORE => paint::button(d, bold, c.bg, Look::Outline, Glyph::None, "Continuar respuesta", st),
                6..=9 => {
                    let i = usize::from(id - CARD);
                    let (icon, color) = [
                        (Glyph::Code, c.accent),
                        (Glyph::Bug, c.danger),
                        (Glyph::Book, paint::laguna(d.theme)),
                        (Glyph::Talk, c.warning),
                    ][i];
                    paint::card(d, bold, icon, color, SUGGESTIONS[i].0, SUBTITLES[i], st);
                }
                RECENT => paint::recent_label(d),
                _ if id >= ROW => paint::recent_row(d, row_title, current, st),
                FOOTER => {
                    let (used, total) = if loading.is_some() {
                        (0, 0)
                    } else {
                        (self.ctx_used, self.ctx_total)
                    };
                    let hint = if loading.is_some() {
                        "Disponible al cargar"
                    } else {
                        "Carga un modelo"
                    };
                    paint::footer(d, bold, &model, hint, used, total);
                }
                HEADER => {
                    let title = if loading.is_some() {
                        "Preparando el modelo"
                    } else if title.is_empty() {
                        "Nueva conversación"
                    } else {
                        title
                    };
                    let count = self.state.messages.len();
                    let sub = if !has_model {
                        String::from("Abre un .gguf para empezar")
                    } else if count == 0 {
                        format!("{model} · sin mensajes")
                    } else if count == 1 {
                        format!("{model} · 1 mensaje")
                    } else {
                        format!("{model} · {count} mensajes")
                    };
                    paint::header(d, bold, title, &sub, &status, status_color);
                }
                HERO => paint::hero(
                    d,
                    if has_model {
                        "Todo se ejecuta en tu equipo, sin conexión."
                    } else {
                        "Abre un archivo .gguf desde /Storage o /Data para empezar."
                    },
                ),
                LOADV => {
                    if let Some((label, mib)) = loading {
                        let name = format!("Cargando {} ({mib} MiB)", aichat::pretty_name(label));
                        let (pct, done, total) = self.load;
                        let detail = if total == 0 {
                            String::from("Leyendo la cabecera GGUF en segundo plano.")
                        } else {
                            format!("Capa {done} de {total}. Puedes seguir usando el escritorio mientras tanto.")
                        };
                        paint::loading(d, pct, &name, &detail);
                    }
                }
                _ => {}
            }
        });
    }

    fn set_note(&mut self, ui: &mut Ui<Msg>, note: String) {
        self.note = Some(note);
        self.draw(ui, HEADER);
    }

    /// Ratón y teclado sobre las piezas dibujadas.
    fn on_piece(&mut self, ui: &mut Ui<Msg>, id: u8, e: CanvasEvent) {
        let clickable = id <= 9 || id >= ROW;
        let mut click = false;
        match e {
            CanvasEvent::Resized(_) => {}
            CanvasEvent::PointerMove { .. } if clickable && self.hover != Some(id) => self.hover = Some(id),
            CanvasEvent::PointerLeave if clickable => {
                self.hover = None;
                self.down = None;
            }
            CanvasEvent::PointerDown { button: MouseButton::Left, .. } if clickable => self.down = Some(id),
            CanvasEvent::PointerUp { pos, button: MouseButton::Left } if clickable => {
                let r = ui.rect(self.ids[id as usize]);
                click = self.down == Some(id) && pos.x >= 0 && pos.y >= 0 && pos.x < r.w && pos.y < r.h;
                self.down = None;
            }
            CanvasEvent::KeyDown { key: Key::Enter | Key::Char(' '), .. } => click = clickable,
            _ => return,
        }
        self.draw(ui, id);
        if click && self.enabled(id) {
            ui.post(match id {
                NEW => Msg::Clear,
                OPEN => Msg::OpenModel,
                SEND => Msg::Send,
                CANCEL => Msg::Cancel,
                STOP_BTN => Msg::Stop,
                MORE => Msg::Continue,
                _ if id >= ROW => Msg::Open(usize::from(id - ROW)),
                _ => Msg::Suggest(usize::from(id - CARD)),
            });
        }
    }

    /// Lee del motor cuánto contexto va usado.
    fn read_context(&mut self) {
        if let Some(e) = &self.state.engine {
            self.ctx_used = e.model.cached_tokens();
            self.ctx_total = e.model.config.max_seq_len;
        }
    }

    fn is_busy(&self) -> bool {
        self.active_job
            .as_ref()
            .is_some_and(|w| w.busy.load(Ordering::Acquire))
    }

    fn set_busy_ui(&mut self, ui: &mut Ui<Msg>, busy: bool) {
        self.busy = busy;
        ui.set_enabled(self.input, !busy);
        for id in [NEW, OPEN, SEND].into_iter().chain(ROW..PIECES as u8) {
            self.draw(ui, id);
        }
    }

    fn ensure_poll(&mut self) {
        if self.poll_timer.is_none() {
            self.poll_timer = Some(self.cx.every(100, Msg::Poll));
        }
    }

    fn stop_poll(&mut self) {
        if let Some(id) = self.poll_timer.take() {
            self.cx.cancel(id);
        }
    }

    fn start_load_model(&mut self, ui: &mut Ui<Msg>, path: &str) {
        if self.is_busy() {
            self.set_note(ui, String::from("Espera a que termine la operación actual"));
            return;
        }
        println!("aichat: opening {path}");
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                println!("aichat: open failed: {e:?}");
                self.set_note(ui, format!("Error abriendo {path}: {e:?}"));
                return;
            }
        };
        let file_len = match file.seek(SeekFrom::End(0)) {
            Ok(len) => len,
            Err(e) => {
                println!("aichat: seek failed: {e:?}");
                self.set_note(ui, format!("Error leyendo tamaño de {path}: {e:?}"));
                return;
            }
        };
        let mib = file_len / (1024 * 1024);
        let label = String::from(path.rsplit('/').next().unwrap_or(path));
        println!("aichat: loading GGUF ({mib} MiB) in background thread...");

        let w = SharedWorker::new();
        w.busy.store(true, Ordering::Release);
        self.active_job = Some(w.clone());
        self.loading_label = Some((label.clone(), mib));
        self.generating = false;

        self.cut = false;
        self.note = None;
        self.load = (0, 0, 0);
        self.set_busy_ui(ui, true);
        self.refresh(ui);

        let label_bg = label;
        let cancel_flag = w.cancel.clone();
        let _ = thread::spawn(move || {
            let reader = RtFileReader {
                file,
                cancel: cancel_flag,
            };
            let mut loader = ModelLoader::new(reader, file_len);
            loop {
                if w.cancel.load(Ordering::Acquire) {
                    w.busy.store(false, Ordering::Release);
                    break;
                }
                match loader.step() {
                    Ok(LoadStep::Progress {
                        done_layers,
                        total_layers,
                        percent,
                    }) => {
                        if w.cancel.load(Ordering::Acquire) {
                            w.busy.store(false, Ordering::Release);
                            break;
                        }
                        w.done_layers.store(done_layers, Ordering::Release);
                        w.total_layers.store(total_layers, Ordering::Release);
                        w.percent.store(percent, Ordering::Release);
                        println!("aichat: {label_bg} {percent}% ({done_layers}/{total_layers})");
                    }
                    Ok(LoadStep::Done(mut model)) => {
                        model.set_pool(&POOL);
                        if !w.cancel.load(Ordering::Acquire) {
                            let engine = LocalEngine {
                                model,
                                sampler: Sampler::greedy(),
                            };
                            *w.result.lock() = WorkerEvent::Loaded(label_bg, engine);
                        }
                        w.busy.store(false, Ordering::Release);
                        break;
                    }
                    Err(e) => {
                        if !w.cancel.load(Ordering::Acquire) {
                            *w.result.lock() =
                                WorkerEvent::LoadFailed(label_bg, format!("{e:?}"));
                        }
                        w.busy.store(false, Ordering::Release);
                        break;
                    }
                }
            }
        });

        self.ensure_poll();
    }

    fn cancel_load(&mut self, ui: &mut Ui<Msg>) {
        if let Some(w) = self.active_job.take() {
            w.cancel.store(true, Ordering::Release);
            println!("aichat: model load cancelled by user");
        }
        self.stop_poll();
        self.loading_label = None;
        self.generating = false;
        self.set_busy_ui(ui, false);
        self.refresh(ui);
        ui.focus(self.input);
    }

    fn send(&mut self, ui: &mut Ui<Msg>) {
        if self.is_busy() {
            self.set_note(ui, String::from("Espera a que termine la operación actual"));
            return;
        }
        let raw = ui.text(self.input);
        let prompt = raw.trim();
        if prompt.is_empty() {
            return;
        }
        let Some(mut engine) = self.state.engine.take() else {
            self.set_note(ui, String::from("Abre primero un archivo .gguf"));
            return;
        };
        let prompt_owned = String::from(prompt);
        ui.set_text(self.input, "");
        ui.set_height(self.input, 44);
        PROMPT_DONE.store(0, Ordering::Release);
        PROMPT_TOTAL.store(0, Ordering::Release);
        self.state
            .messages
            .push((maxos_agent::Role::User, prompt_owned.clone()));

        let history = self.state.messages[..self.state.messages.len() - 1].to_vec();
        let w = SharedWorker::new();
        w.busy.store(true, Ordering::Release);
        self.active_job = Some(w.clone());
        self.generating = true;
        STOP.store(false, Ordering::Release);
        self.cut = false;
        self.note = None;
        self.gen_start = Some(Instant::now());
        self.live_text.clear();

        self.set_busy_ui(ui, true);
        self.refresh(ui);
        ui.scroll_to_end(self.chat);

        let _ = thread::spawn(move || {
            let mut tokens = 0usize;
            engine.model.set_stop(&STOP);
            engine.model.set_progress(&PROMPT_DONE, &PROMPT_TOTAL);
            let Some(from) = engine.history_start(&history, &prompt_owned, DEFAULT_MAX_TOKENS)
            else {
                let reply = String::from("El mensaje es demasiado largo para el contexto.");
                *w.result.lock() = WorkerEvent::Generated(engine, reply, 0);
                w.busy.store(false, Ordering::Release);
                return;
            };
            w.dropped.store(from, Ordering::Release);
            let reply = engine.chat_turn(&history[from..], &prompt_owned, DEFAULT_MAX_TOKENS, |piece| {
                tokens += 1;
                w.tokens.store(tokens, Ordering::Release);
                w.streaming_text.lock().push_str(piece);
            });
            *w.result.lock() = WorkerEvent::Generated(engine, reply, tokens);
            w.busy.store(false, Ordering::Release);
        });
        self.ensure_poll();
    }

    fn poll(&mut self, ui: &mut Ui<Msg>) {
        let Some(w) = self.active_job.clone() else {
            self.stop_poll();
            return;
        };
        let ev = core::mem::replace(&mut *w.result.lock(), WorkerEvent::None);
        if !matches!(ev, WorkerEvent::None) {
            self.stop_poll();
            self.active_job = None;
            self.loading_label = None;
            self.generating = false;
            self.set_busy_ui(ui, false);
        }
        match ev {
            WorkerEvent::Loaded(label, engine) => {
                self.state.engine = Some(engine);
                self.state.model_label = label;
                self.state.new_chat(self.ctx_used, self.cut);
                self.read_context();
                println!("aichat: loaded {}", self.state.status_text());
                self.note = None;
                self.refresh(ui);
                ui.focus(self.input);
            }
            WorkerEvent::LoadFailed(label, err) => {
                println!("aichat: load failed: {err}");
                self.note = Some(format!("No se pudo cargar {label}: {err}"));
                self.refresh(ui);
            }
            WorkerEvent::Generated(engine, reply, tokens) => {
                let cut = engine.model.limit_hit() && tokens > 0;
                let stopped = STOP.load(Ordering::Acquire);
                let dropped = w.dropped.load(Ordering::Acquire);
                self.state.engine = Some(engine);
                self.state
                    .messages
                    .push((maxos_agent::Role::Assistant, reply));
                self.read_context();
                let note = if stopped {
                    Some(String::from("Respuesta detenida"))
                } else if cut {
                    Some(format!("Respuesta cortada en {DEFAULT_MAX_TOKENS} tokens"))
                } else if dropped > 0 {
                    Some(format!("Contexto lleno: {dropped} mensajes antiguos fuera"))
                } else {
                    None
                };
                self.cut = cut;
                self.note = note;
                self.refresh(ui);
                ui.focus(self.input);
            }
            WorkerEvent::None => {
                if self.loading_label.is_some() {
                    let load = (
                        w.percent.load(Ordering::Acquire),
                        w.done_layers.load(Ordering::Acquire),
                        w.total_layers.load(Ordering::Acquire),
                    );
                    if load != self.load {
                        self.load = load;
                        self.draw(ui, LOADV);
                    }
                } else if self.generating {
                    if w.tokens.load(Ordering::Acquire) == 0 {
                        self.draw(ui, HEADER);
                    }
                    let partial = w.streaming_text.lock().clone();
                    if partial != self.live_text {
                        self.live_text = partial;
                        let follow = ui.scrolled_to_end(self.chat);
                        self.show_live(ui);
                        if follow {
                            ui.scroll_to_end(self.chat);
                        }
                        self.draw(ui, HEADER);
                    }
                }
            }
        }
    }
}

impl App for AiChatApp {
    type Msg = Msg;

    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        match msg {
            Msg::OpenModel => {
                if self.is_busy() {
                    return;
                }
                let d = FileDialog::open().filter("GGUF models", &["gguf"]);
                self.dialogs.file(ui, d, Msg::OpenChosen);
            }
            Msg::OpenChosen(Some(path)) => {
                self.start_load_model(ui, &path);
            }
            Msg::OpenChosen(None) => ui.focus(self.input),
            Msg::Cancel => self.cancel_load(ui),
            Msg::Poll => self.poll(ui),
            Msg::Clear => {
                if self.is_busy() {
                    return;
                }
                self.state.new_chat(self.ctx_used, self.cut);
                self.ctx_used = 0;
                self.cut = false;
                self.note = None;
                self.refresh(ui);
                ui.focus(self.input);
            }
            Msg::Open(row) => {
                if self.is_busy() {
                    return;
                }
                if let Some((used, cut)) = self.state.open(row, self.ctx_used, self.cut) {
                    self.ctx_used = used;
                    self.cut = cut;
                    self.note = None;
                    self.refresh(ui);
                    ui.scroll_to_end(self.chat);
                }
                ui.focus(self.input);
            }
            Msg::Send => self.send(ui),
            Msg::Typing => {
                // La caja crece con el texto, hasta cinco líneas.
                let rows = ui.text_stats(self.input).rows.clamp(1, 5) as i32;
                ui.set_height(self.input, 27 + rows * 17);
            }
            Msg::Stop => {
                STOP.store(true, Ordering::Release);
            }
            Msg::Continue => {
                ui.set_text(self.input, "Continúa exactamente donde lo dejaste.");
                self.send(ui);
            }
            Msg::Suggest(i) => {
                ui.set_text(self.input, SUGGESTIONS[i].1);
                ui.focus(self.input);
            }
            Msg::Copy(m, n) => {
                if let Some((_, text)) = self.state.messages.get(m)
                    && let Some(seg) = aichat::segments(text).get(n)
                {
                    ui.request(Request::SetClipboard(String::from(seg.text)));
                }
            }
            Msg::CopyReply(m) => {
                if let Some((_, text)) = self.state.messages.get(m) {
                    ui.request(Request::SetClipboard(text.clone()));
                    self.set_note(ui, String::from("Respuesta copiada"));
                }
            }
            Msg::Piece(id, e) => self.on_piece(ui, id, e),
            Msg::Resize(size) => {
                let wide = size.w >= ui.theme().px(640);
                ui.set_visible(self.sidebar, wide);
                self.refresh(ui);
            }
            Msg::Theme => self.refresh(ui),
            Msg::Dialog(d) => self.dialogs.update(ui, d),
        }
    }
}

fn main() -> i32 {
    start_workers();
    maxos_app::run(
        WindowOptions::new("MaxOS AI Chat", 1080, 660)
            .app("AI Chat", Icon::Chat)
            .min_size(760, 560)
            .centered(),
        AiChatApp::new,
    )
}

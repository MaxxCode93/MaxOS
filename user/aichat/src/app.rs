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

/// El botón «Detener» la pone a true; `generate` la mira antes de cada token.
static STOP: AtomicBool = AtomicBool::new(false);

maxos_rt::entry!(main);

const DEFAULT_MAX_TOKENS: usize = 256;

#[derive(Clone, Debug)]
enum Msg {
    OpenModel,
    OpenChosen(Option<String>),
    Cancel,
    Poll,
    Clear,
    Send,
    Stop,
    Continue,
    Suggest(usize),
    Copy(usize, usize),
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
    println!("aichat: diag hilos de inferencia={}", POOL.threads());
}

struct RtFileReader {
    file: File,
    cancel: Arc<AtomicBool>,
    start: Instant,
    total: u64,
    next_log: u64,
}

impl GgufReader for RtFileReader {
    fn read_at(&mut self, offset: u64, dst: &mut [u8]) -> Result<(), LlmError> {
        let mut done = 0usize;
        let big = dst.len() >= 1024 * 1024;
        if big {
            println!(
                "aichat: diag pide off={offset} len={} t={} ms",
                dst.len(),
                self.start.elapsed().as_millis()
            );
        }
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
            self.total += n as u64;
            if self.total >= self.next_log {
                let ms = self.start.elapsed().as_millis().max(1);
                println!(
                    "aichat: diag leidos {} MiB, {} KiB/s de media",
                    self.total / (1024 * 1024),
                    (self.total as u128 * 1000 / 1024) / ms as u128
                );
                self.next_log = self.total + 8 * 1024 * 1024;
            }
        }
        if big {
            println!(
                "aichat: diag servido off={offset} t={} ms",
                self.start.elapsed().as_millis()
            );
        }
        Ok(())
    }
}

enum WorkerEvent {
    None,
    Loaded(String, LocalEngine),
    LoadFailed(String, String),
    Generated(LocalEngine, String, u128, usize),
}

struct SharedWorker {
    busy: AtomicBool,
    cancel: Arc<AtomicBool>,
    percent: AtomicU8,
    done_layers: AtomicUsize,
    total_layers: AtomicUsize,
    dropped: AtomicUsize,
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
            streaming_text: Mutex::new(String::new()),
            result: Mutex::new(WorkerEvent::None),
        })
    }
}

struct AiChatApp {
    cx: Context<Msg>,
    state: ChatState,
    dialogs: Dialogs<Msg>,
    sidebar: WidgetId,
    model_name: WidgetId,
    ctx_label: WidgetId,
    tide: WidgetId,
    title: WidgetId,
    open_btn: WidgetId,
    clear_btn: WidgetId,
    send_btn: WidgetId,
    stop_btn: WidgetId,
    more_btn: WidgetId,
    status: WidgetId,
    home: WidgetId,
    home_hint: WidgetId,
    loading: WidgetId,
    percent: WidgetId,
    load_name: WidgetId,
    load_bar: WidgetId,
    load_detail: WidgetId,
    chat: WidgetId,
    live: WidgetId,
    input: WidgetId,
    active_job: Option<Arc<SharedWorker>>,
    poll_timer: Option<SourceId>,
    loading_label: Option<(String, u64)>,
    generating: bool,
    ctx_used: usize,
    ctx_total: usize,
}

impl AiChatApp {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>) -> Self {
        let none = WidgetId::NONE;
        let (mut sidebar, mut model_name, mut ctx_label, mut tide) = (none, none, none, none);
        let (mut title, mut open_btn, mut clear_btn, mut send_btn) = (none, none, none, none);
        let (mut status, mut home, mut home_hint, mut loading) = (none, none, none, none);
        let (mut percent, mut load_name, mut load_bar, mut load_detail) = (none, none, none, none);
        let (mut chat, mut input) = (none, none);
        let (mut stop_btn, mut more_btn) = (none, none);
        let background = ui.theme().colors.chrome;

        ui.build(|b| {
            b.row().spacing(0).align_items(Align::Stretch).fill().children(|b| {
                b.column()
                    .width(200)
                    .spacing(0)
                    .style(PanelStyle::Sidebar)
                    .bind(&mut sidebar)
                    .children(|b| {
                        b.column().padding(12).spacing(8).children(|b| {
                            b.button("Nueva conversación")
                                .primary()
                                .icon(Icon::Plus)
                                .on_click(Msg::Clear)
                                .bind(&mut clear_btn);
                        });
                        b.spacer();
                        b.column().padding(12).spacing(2).children(|b| {
                            b.label("").wrap().bind(&mut model_name);
                            b.label("").small().dim().wrap().bind(&mut ctx_label);
                        });
                        b.canvas(background).height(72).bind(&mut tide);
                    });

                b.column().padding(12).spacing(10).fill().children(|b| {
                    b.row().spacing(8).align_items(Align::Center).children(|b| {
                        b.heading("").fill().bind(&mut title);
                        b.button("Abrir .gguf")
                            .on_click(Msg::OpenModel)
                            .bind(&mut open_btn);
                    });
                    b.label("").small().dim().bind(&mut status);

                    b.column().spacing(10).fill().bind(&mut home).children(|b| {
                        b.spacer();
                        b.title("¿Qué construimos hoy?");
                        b.label("").dim().wrap().bind(&mut home_hint);
                        for row in 0..2 {
                            b.row().spacing(10).children(|b| {
                                for i in [row * 2, row * 2 + 1] {
                                    b.button(SUGGESTIONS[i].0)
                                        .fill()
                                        .on_click(Msg::Suggest(i));
                                }
                            });
                        }
                        b.spacer();
                    });

                    b.column().spacing(10).fill().bind(&mut loading).children(|b| {
                        b.spacer();
                        b.title("0 %").bind(&mut percent);
                        b.label("").wrap().bind(&mut load_name);
                        b.progress(0.0).bind(&mut load_bar);
                        b.label("").dim().wrap().bind(&mut load_detail);
                        b.row().children(|b| {
                            b.button("Cancelar carga").on_click(Msg::Cancel);
                        });
                        b.spacer();
                    });

                    b.scroll().spacing(10).fill().bind(&mut chat);

                    b.row().children(|b| {
                        b.button("Continuar respuesta")
                            .visible(false)
                            .on_click(Msg::Continue)
                            .bind(&mut more_btn);
                    });

                    b.row().spacing(8).align_items(Align::Center).children(|b| {
                        b.text_field("")
                            .placeholder("Escribe un mensaje y pulsa Enter...")
                            .on_submit(Msg::Send)
                            .fill()
                            .bind(&mut input);
                        b.button("Enviar")
                            .primary()
                            .on_click(Msg::Send)
                            .bind(&mut send_btn);
                        b.button("Detener")
                            .visible(false)
                            .on_click(Msg::Stop)
                            .bind(&mut stop_btn);
                    });
                });
            });
        });
        ui.on_resize(Msg::Resize);
        cx.on_theme_change(|_| Msg::Theme);
        ui.focus(input);

        let mut app = Self {
            cx: cx.clone(),
            state: ChatState::new(),
            dialogs: Dialogs::new(),
            sidebar,
            model_name,
            ctx_label,
            tide,
            title,
            open_btn,
            clear_btn,
            send_btn,
            stop_btn,
            more_btn,
            status,
            home,
            home_hint,
            loading,
            percent,
            load_name,
            load_bar,
            load_detail,
            chat,
            live: none,
            input,
            active_job: None,
            poll_timer: None,
            loading_label: None,
            generating: false,
            ctx_used: 0,
            ctx_total: 0,
        };
        ui.set_text(app.status, &app.state.status_text());
        app.refresh(ui);
        app
    }

    /// Vuelve a montar lo que depende del estado: vista central, barra lateral y marea.
    fn refresh(&mut self, ui: &mut Ui<Msg>) {
        let loading = self.loading_label.is_some();
        let empty = self.state.messages.is_empty();
        ui.set_visible(self.loading, loading);
        ui.set_visible(self.home, !loading && empty);
        ui.set_visible(self.chat, !loading && !empty);
        ui.set_visible(self.send_btn, !self.generating);
        ui.set_visible(self.stop_btn, self.generating);
        let follow = ui.scrolled_to_end(self.chat);

        let title = match self.state.messages.first() {
            _ if loading => "Preparando el modelo",
            Some((_, text)) => text.lines().next().unwrap_or(""),
            None => "Nueva conversación",
        };
        ui.set_text(self.title, title);

        let has_model = !self.state.model_label.is_empty();
        ui.set_text(
            self.home_hint,
            if has_model {
                "Todo se ejecuta en tu equipo, sin conexión."
            } else {
                "Abre un archivo .gguf desde /Storage o /Data para empezar."
            },
        );
        ui.set_text(
            self.model_name,
            if has_model {
                &self.state.model_label
            } else {
                "Sin modelo"
            },
        );
        let ctx = if self.ctx_total == 0 {
            String::new()
        } else {
            format!("Contexto {} de {}", self.ctx_used, self.ctx_total)
        };
        ui.set_text(self.ctx_label, &ctx);

        let messages = &self.state.messages;
        let generating = self.generating;
        let mut live = WidgetId::NONE;
        ui.rebuild(self.chat, |b| {
            for (m, (role, text)) in messages.iter().enumerate() {
                if matches!(role, maxos_agent::Role::User) {
                    b.card().padding(10).spacing(4).children(|b| {
                        b.label("Tú").small().tone(Tone::Accent);
                        b.label(text).wrap();
                    });
                    continue;
                }
                b.column().spacing(8).children(|b| {
                    b.label("IA").small().dim();
                    for (n, seg) in aichat::segments(text).iter().enumerate() {
                        let Some(lang) = seg.lang else {
                            b.label(seg.text).wrap();
                            continue;
                        };
                        b.card().padding(10).spacing(6).children(|b| {
                            b.row().spacing(8).align_items(Align::Center).children(|b| {
                                b.label(lang).small().dim().fill();
                                b.button("Copiar").flat().on_click(Msg::Copy(m, n));
                            });
                            b.label(seg.text).mono().wrap();
                        });
                    }
                });
            }
            if generating {
                b.column().spacing(8).children(|b| {
                    b.label("IA").small().dim();
                    b.label("...").wrap().bind(&mut live);
                });
            }
        });
        self.live = live;
        if follow {
            ui.scroll_to_end(self.chat);
        }
        self.draw_tide(ui);
    }

    /// La marea: dos olas cuya altura sigue al contexto usado.
    fn draw_tide(&self, ui: &mut Ui<Msg>) {
        let (used, total) = (self.ctx_used, self.ctx_total.max(1));
        ui.draw_canvas(self.tide, |d| {
            let size = d.size();
            let colors = d.theme.colors;
            let (amp, low, room) = (d.px(5), d.px(14), d.px(40));
            d.canvas.clear(colors.chrome);
            let level = (room as usize * used.min(total) / total) as i32;
            let half = (size.w / 3).max(1);
            for (color, shift, lift) in [
                (colors.accent.fade(50), 0, d.px(8)),
                (colors.accent.fade(100), half, 0),
            ] {
                for x in 0..size.w {
                    let t = (x + shift) % (2 * half);
                    let u = t % half;
                    let bump = 4 * amp * u * (half - u) / (half * half);
                    let wave = if t < half { -bump } else { bump };
                    let top = (size.h - low - lift - level + wave).clamp(0, size.h);
                    d.canvas.fill_rect(Rect::new(x, top, 1, size.h - top), color);
                }
            }
        });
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

    fn set_busy_ui(&self, ui: &mut Ui<Msg>, busy: bool) {
        let idle = !busy;
        ui.set_enabled(self.open_btn, idle);
        ui.set_enabled(self.clear_btn, idle);
        ui.set_enabled(self.input, idle);
        ui.set_enabled(self.send_btn, idle);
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
            ui.set_text(self.status, "Espera a que termine la operación actual...");
            return;
        }
        println!("aichat: opening {path}");
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                println!("aichat: open failed: {e:?}");
                ui.set_text(self.status, &format!("Error abriendo {path}: {e:?}"));
                return;
            }
        };
        let file_len = match file.seek(SeekFrom::End(0)) {
            Ok(len) => len,
            Err(e) => {
                println!("aichat: seek failed: {e:?}");
                ui.set_text(self.status, &format!("Error leyendo tamaño de {path}: {e:?}"));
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

        ui.set_visible(self.more_btn, false);
        self.set_busy_ui(ui, true);
        ui.set_text(self.status, &format!("Cargando {label} ({mib} MiB)... 0%"));
        ui.set_text(self.percent, "0 %");
        ui.set_text(self.load_name, &format!("Cargando {label} ({mib} MiB)"));
        ui.set_text(self.load_detail, "Leyendo cabecera GGUF en segundo plano...");
        ui.set_value(self.load_bar, 0.0);
        self.refresh(ui);

        let label_bg = label;
        let cancel_flag = w.cancel.clone();
        let _ = thread::spawn(move || {
            let reader = RtFileReader {
                file,
                cancel: cancel_flag,
                start: Instant::now(),
                total: 0,
                next_log: 8 * 1024 * 1024,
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
        ui.set_text(self.status, &self.state.status_text());
        self.set_busy_ui(ui, false);
        self.refresh(ui);
        ui.focus(self.input);
    }

    fn send(&mut self, ui: &mut Ui<Msg>) {
        if self.is_busy() {
            ui.set_text(self.status, "Espera a que termine la operación actual...");
            return;
        }
        let raw = ui.text(self.input);
        let prompt = raw.trim();
        if prompt.is_empty() {
            return;
        }
        let Some(mut engine) = self.state.engine.take() else {
            ui.set_text(self.status, "Abre primero un archivo .gguf");
            return;
        };
        let prompt_owned = String::from(prompt);
        ui.set_text(self.input, "");
        self.state
            .messages
            .push((maxos_agent::Role::User, prompt_owned.clone()));

        let history = self.state.messages[..self.state.messages.len() - 1].to_vec();
        let w = SharedWorker::new();
        w.busy.store(true, Ordering::Release);
        self.active_job = Some(w.clone());
        self.generating = true;
        STOP.store(false, Ordering::Release);
        ui.set_visible(self.more_btn, false);

        self.set_busy_ui(ui, true);
        ui.set_text(
            self.status,
            &format!("{} · pensando...", self.state.model_label),
        );
        self.refresh(ui);
        ui.scroll_to_end(self.chat);

        let _ = thread::spawn(move || {
            let start = Instant::now();
            let mut tokens = 0usize;
            println!(
                "aichat: diag avx2={}",
                maxos_llm::math::has_avx2_fma()
            );
            println!("aichat: diag generando...");
            engine.model.set_stop(&STOP);
            let Some(from) = engine.history_start(&history, &prompt_owned, DEFAULT_MAX_TOKENS)
            else {
                let reply = String::from("El mensaje es demasiado largo para el contexto.");
                *w.result.lock() = WorkerEvent::Generated(engine, reply, 1, 0);
                w.busy.store(false, Ordering::Release);
                return;
            };
            w.dropped.store(from, Ordering::Release);
            let reply = engine.chat_turn(&history[from..], &prompt_owned, DEFAULT_MAX_TOKENS, |piece| {
                tokens += 1;
                println!(
                    "aichat: diag token {tokens} t={} ms {piece:?}",
                    start.elapsed().as_millis()
                );
                w.streaming_text.lock().push_str(piece);
            });
            println!(
                "aichat: diag cache reutilizo {} tokens",
                engine.model.reused_tokens()
            );
            let elapsed_ms = start.elapsed().as_millis().max(1);
            *w.result.lock() = WorkerEvent::Generated(engine, reply, elapsed_ms, tokens);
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
                self.state.messages.clear();
                self.read_context();
                println!("aichat: loaded {}", self.state.status_text());
                ui.set_text(self.status, &self.state.status_text());
                self.refresh(ui);
                ui.focus(self.input);
            }
            WorkerEvent::LoadFailed(label, err) => {
                println!("aichat: load failed: {err}");
                ui.set_text(self.status, &format!("No se pudo cargar {label}: {err}"));
                self.refresh(ui);
            }
            WorkerEvent::Generated(engine, reply, elapsed_ms, tokens) => {
                let cut = engine.model.limit_hit() && tokens > 0;
                let stopped = STOP.load(Ordering::Acquire);
                let dropped = w.dropped.load(Ordering::Acquire);
                self.state.engine = Some(engine);
                self.state
                    .messages
                    .push((maxos_agent::Role::Assistant, reply));
                self.read_context();
                let tok_s_x10 = (tokens as u128 * 10_000) / elapsed_ms;
                ui.set_text(
                    self.status,
                    &format!(
                        "{} · {}.{} tok/s",
                        self.state.status_text(),
                        tok_s_x10 / 10,
                        tok_s_x10 % 10
                    ),
                );
                ui.set_visible(self.more_btn, cut);
                let note = if stopped {
                    Some(String::from("Respuesta detenida"))
                } else if cut {
                    Some(format!("Respuesta cortada en {DEFAULT_MAX_TOKENS} tokens"))
                } else if dropped > 0 {
                    Some(format!("Contexto lleno: {dropped} mensajes antiguos fuera"))
                } else {
                    None
                };
                if let Some(note) = note {
                    ui.set_text(self.status, &note);
                }
                self.refresh(ui);
                ui.focus(self.input);
            }
            WorkerEvent::None => {
                if let Some((ref label, mib)) = self.loading_label {
                    let pct = w.percent.load(Ordering::Acquire);
                    let done = w.done_layers.load(Ordering::Acquire);
                    let total = w.total_layers.load(Ordering::Acquire);
                    ui.set_text(self.percent, &format!("{pct} %"));
                    ui.set_text(self.load_name, &format!("Cargando {label} ({mib} MiB)"));
                    ui.set_text(self.load_detail, &format!("Capa {done} de {total}"));
                    ui.set_value(self.load_bar, f32::from(pct) / 100.0);
                } else if self.generating {
                    let partial = w.streaming_text.lock().clone();
                    if !partial.is_empty() {
                        let follow = ui.scrolled_to_end(self.chat);
                        ui.set_text(self.live, &partial);
                        if follow {
                            ui.scroll_to_end(self.chat);
                        }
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
                self.state.clear();
                self.ctx_used = 0;
                ui.set_visible(self.more_btn, false);
                ui.set_text(self.status, &self.state.status_text());
                self.refresh(ui);
                ui.focus(self.input);
            }
            Msg::Send => self.send(ui),
            Msg::Stop => {
                STOP.store(true, Ordering::Release);
                ui.set_text(self.status, "Deteniendo...");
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
            Msg::Resize(size) => {
                let wide = size.w >= ui.theme().px(640);
                ui.set_visible(self.sidebar, wide);
                self.draw_tide(ui);
            }
            Msg::Theme => self.draw_tide(ui),
            Msg::Dialog(d) => self.dialogs.update(ui, d),
        }
    }
}

fn main() -> i32 {
    start_workers();
    maxos_app::run(
        WindowOptions::new("MaxOS AI Chat", 760, 560)
            .app("AI Chat", Icon::Chat)
            .min_size(520, 400)
            .centered(),
        AiChatApp::new,
    )
}

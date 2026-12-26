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
use maxos_app::dialogs::{DialogMsg, Dialogs, FileDialog};
use maxos_app::{Context, SourceId, WindowOptions};
use maxos_llm::{Error as LlmError, GgufReader, LoadStep, ModelLoader, Sampler};
use maxos_rt::fs::{File, SeekFrom};
use maxos_rt::println;
use maxos_rt::sync::Mutex;
use maxos_rt::thread;
use maxos_rt::time::Instant;
use maxos_ui::*;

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
    Dialog(DialogMsg),
}

impl From<DialogMsg> for Msg {
    fn from(m: DialogMsg) -> Msg {
        Msg::Dialog(m)
    }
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
            streaming_text: Mutex::new(String::new()),
            result: Mutex::new(WorkerEvent::None),
        })
    }
}

struct AiChatApp {
    cx: Context<Msg>,
    state: ChatState,
    dialogs: Dialogs<Msg>,
    open_btn: WidgetId,
    clear_btn: WidgetId,
    cancel_btn: WidgetId,
    send_btn: WidgetId,
    status: WidgetId,
    transcript: WidgetId,
    input: WidgetId,
    active_job: Option<Arc<SharedWorker>>,
    poll_timer: Option<SourceId>,
    loading_label: Option<(String, u64)>,
    generating: bool,
}

impl AiChatApp {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>) -> Self {
        let mut open_btn = WidgetId::NONE;
        let mut clear_btn = WidgetId::NONE;
        let mut cancel_btn = WidgetId::NONE;
        let mut send_btn = WidgetId::NONE;
        let mut status = WidgetId::NONE;
        let mut transcript = WidgetId::NONE;
        let mut input = WidgetId::NONE;

        let state = ChatState::new();
        let initial_status = state.status_text();
        let initial_transcript = state.transcript();

        ui.build(|b| {
            b.column()
                .padding(12)
                .spacing(10)
                .fill()
                .children(|b| {
                    b.row()
                        .spacing(8)
                        .align_items(Align::Center)
                        .children(|b| {
                            b.button("Abrir .gguf")
                                .on_click(Msg::OpenModel)
                                .bind(&mut open_btn);
                            b.button("Limpiar")
                                .on_click(Msg::Clear)
                                .bind(&mut clear_btn);
                            b.button("Cancelar")
                                .visible(false)
                                .on_click(Msg::Cancel)
                                .bind(&mut cancel_btn);
                            b.label(&initial_status).dim().fill().bind(&mut status);
                        });

                    b.text_area(&initial_transcript)
                        .fill()
                        .bind(&mut transcript);

                    b.row()
                        .spacing(8)
                        .align_items(Align::Center)
                        .children(|b| {
                            b.text_field("")
                                .placeholder("Escribe un mensaje y pulsa Enter...")
                                .on_submit(Msg::Send)
                                .fill()
                                .bind(&mut input);
                            b.button("Enviar")
                                .primary()
                                .on_click(Msg::Send)
                                .bind(&mut send_btn);
                        });
                });
        });
        ui.focus(input);

        Self {
            cx: cx.clone(),
            state,
            dialogs: Dialogs::new(),
            open_btn,
            clear_btn,
            cancel_btn,
            send_btn,
            status,
            transcript,
            input,
            active_job: None,
            poll_timer: None,
            loading_label: None,
            generating: false,
        }
    }

    fn is_busy(&self) -> bool {
        self.active_job
            .as_ref()
            .is_some_and(|w| w.busy.load(Ordering::Acquire))
    }

    fn set_busy_ui(&self, ui: &mut Ui<Msg>, loading: bool, busy: bool) {
        let idle = !busy;
        ui.set_enabled(self.open_btn, idle);
        ui.set_enabled(self.clear_btn, idle);
        ui.set_enabled(self.input, idle);
        ui.set_enabled(self.send_btn, idle);
        ui.set_visible(self.cancel_btn, loading);
        ui.set_enabled(self.cancel_btn, loading);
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

        self.set_busy_ui(ui, true, true);
        ui.set_text(self.status, &format!("Cargando {label} ({mib} MiB)... 0%"));
        ui.set_text(
            self.transcript,
            &format!("Cargando modelo {label} ({mib} MiB)...\nLeyendo cabecera GGUF en segundo plano..."),
        );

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
                    Ok(LoadStep::Done(model)) => {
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
        self.state.clear();
        ui.set_text(self.input, "");
        ui.set_text(self.status, &self.state.status_text());
        ui.set_text(self.transcript, &self.state.transcript());
        self.set_busy_ui(ui, false, false);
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

        self.set_busy_ui(ui, false, true);
        ui.set_text(self.status, &format!("{} · pensando...", self.state.status_text()));
        ui.set_text(self.transcript, &format!("{}\n\nIA: ...", self.state.transcript()));

        let _ = thread::spawn(move || {
            let start = Instant::now();
            let mut tokens = 0usize;
            println!(
                "aichat: diag avx2={}",
                maxos_llm::math::has_avx2_fma()
            );
            println!("aichat: diag generando...");
            let reply = engine.chat_turn(&history, &prompt_owned, DEFAULT_MAX_TOKENS, |piece| {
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
        match ev {
            WorkerEvent::Loaded(label, engine) => {
                self.stop_poll();
                self.active_job = None;
                self.loading_label = None;
                self.state.engine = Some(engine);
                self.state.model_label = label;
                self.state.messages.clear();
                println!("aichat: loaded {}", self.state.status_text());
                self.set_busy_ui(ui, false, false);
                ui.set_text(self.status, &self.state.status_text());
                ui.set_text(self.transcript, &self.state.transcript());
                ui.focus(self.input);
                return;
            }
            WorkerEvent::LoadFailed(label, err) => {
                self.stop_poll();
                self.active_job = None;
                self.loading_label = None;
                println!("aichat: load failed: {err}");
                self.set_busy_ui(ui, false, false);
                ui.set_text(self.status, &format!("GGUF inválido: {err}"));
                ui.set_text(self.transcript, &format!("No se pudo cargar {label}: {err}"));
                return;
            }
            WorkerEvent::Generated(engine, reply, elapsed_ms, tokens) => {
                self.stop_poll();
                self.active_job = None;
                self.generating = false;
                self.state.engine = Some(engine);
                self.state
                    .messages
                    .push((maxos_agent::Role::Assistant, reply));
                let tok_s_x10 = (tokens as u128 * 10_000) / elapsed_ms;
                let whole = tok_s_x10 / 10;
                let frac = tok_s_x10 % 10;
                self.set_busy_ui(ui, false, false);
                ui.set_text(
                    self.status,
                    &format!("{} · {whole}.{frac} tok/s", self.state.status_text()),
                );
                ui.set_text(self.transcript, &self.state.transcript());
                ui.focus(self.input);
                return;
            }
            WorkerEvent::None => {}
        }

        if let Some((ref label, mib)) = self.loading_label {
            let pct = w.percent.load(Ordering::Acquire);
            let done = w.done_layers.load(Ordering::Acquire);
            let total = w.total_layers.load(Ordering::Acquire);
            ui.set_text(
                self.status,
                &format!("Cargando {label}: {pct}% (capa {done}/{total} · {mib} MiB)"),
            );
            ui.set_text(
                self.transcript,
                &format!(
                    "Cargando {label} ({mib} MiB) en segundo plano...\nProgreso: {pct}% (capa {done} de {total})"
                ),
            );
        } else if self.generating {
            let partial = w.streaming_text.lock().clone();
            if !partial.is_empty() {
                ui.set_text(
                    self.transcript,
                    &format!("{}\n\nIA: {partial}", self.state.transcript()),
                );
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
                ui.set_text(self.transcript, &self.state.transcript());
                ui.set_text(self.status, &self.state.status_text());
                ui.focus(self.input);
            }
            Msg::Send => self.send(ui),
            Msg::Dialog(d) => self.dialogs.update(ui, d),
        }
    }
}

fn main() -> i32 {
    maxos_app::run(
        WindowOptions::new("MaxOS AI Chat", 760, 560)
            .app("AI Chat", Icon::Chat)
            .min_size(520, 400)
            .centered(),
        AiChatApp::new,
    )
}

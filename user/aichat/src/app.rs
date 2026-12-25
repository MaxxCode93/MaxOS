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

struct RtFileReader(File);

impl GgufReader for RtFileReader {
    fn read_at(&mut self, offset: u64, dst: &mut [u8]) -> Result<(), LlmError> {
        let mut done = 0usize;
        while done < dst.len() {
            let n = self
                .0
                .read_at(&mut dst[done..], offset + done as u64)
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
    Generated(LocalEngine, String, u128, usize),
}

struct SharedWorker {
    busy: AtomicBool,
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
    status: WidgetId,
    transcript: WidgetId,
    input: WidgetId,
    worker: Arc<SharedWorker>,
    poll_timer: Option<SourceId>,
    loading_label: Option<(String, u64)>,
    generating: bool,
}

impl AiChatApp {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>) -> Self {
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
                            b.button("Abrir .gguf").on_click(Msg::OpenModel);
                            b.button("Limpiar").on_click(Msg::Clear);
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
                            b.button("Enviar").primary().on_click(Msg::Send);
                        });
                });
        });
        ui.focus(input);

        Self {
            cx: cx.clone(),
            state,
            dialogs: Dialogs::new(),
            status,
            transcript,
            input,
            worker: SharedWorker::new(),
            poll_timer: None,
            loading_label: None,
            generating: false,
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
        if self.worker.busy.load(Ordering::Acquire) {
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

        self.worker.busy.store(true, Ordering::Release);
        self.worker.percent.store(0, Ordering::Release);
        self.worker.done_layers.store(0, Ordering::Release);
        self.worker.total_layers.store(0, Ordering::Release);
        *self.worker.result.lock() = WorkerEvent::None;
        self.loading_label = Some((label.clone(), mib));
        self.generating = false;

        ui.set_text(self.status, &format!("Cargando {label} ({mib} MiB)... 0%"));
        ui.set_text(
            self.transcript,
            &format!("Cargando modelo {label} ({mib} MiB)...\nLeyendo cabecera GGUF en segundo plano..."),
        );

        let w = self.worker.clone();
        let label_bg = label;
        let _ = thread::spawn(move || {
            let mut loader = ModelLoader::new(RtFileReader(file), file_len);
            loop {
                match loader.step() {
                    Ok(LoadStep::Progress {
                        done_layers,
                        total_layers,
                        percent,
                    }) => {
                        w.done_layers.store(done_layers, Ordering::Release);
                        w.total_layers.store(total_layers, Ordering::Release);
                        w.percent.store(percent, Ordering::Release);
                        println!("aichat: {label_bg} {percent}% ({done_layers}/{total_layers})");
                    }
                    Ok(LoadStep::Done(model)) => {
                        let engine = LocalEngine {
                            model,
                            sampler: Sampler::greedy(),
                        };
                        *w.result.lock() = WorkerEvent::Loaded(label_bg, engine);
                        w.busy.store(false, Ordering::Release);
                        break;
                    }
                    Err(e) => {
                        *w.result.lock() =
                            WorkerEvent::LoadFailed(label_bg, format!("{e:?}"));
                        w.busy.store(false, Ordering::Release);
                        break;
                    }
                }
            }
        });

        self.ensure_poll();
    }

    fn send(&mut self, ui: &mut Ui<Msg>) {
        if self.worker.busy.load(Ordering::Acquire) {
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
        self.worker.busy.store(true, Ordering::Release);
        self.worker.streaming_text.lock().clear();
        *self.worker.result.lock() = WorkerEvent::None;
        self.generating = true;

        ui.set_text(self.status, &format!("{} · pensando...", self.state.status_text()));
        ui.set_text(self.transcript, &format!("{}\n\nIA: ...", self.state.transcript()));

        let w = self.worker.clone();
        let _ = thread::spawn(move || {
            let start = Instant::now();
            let mut tokens = 0usize;
            let reply = engine.chat_turn(&history, &prompt_owned, DEFAULT_MAX_TOKENS, |piece| {
                tokens += 1;
                w.streaming_text.lock().push_str(piece);
            });
            let elapsed_ms = start.elapsed().as_millis().max(1);
            *w.result.lock() = WorkerEvent::Generated(engine, reply, elapsed_ms, tokens);
            w.busy.store(false, Ordering::Release);
        });
        self.ensure_poll();
    }

    fn poll(&mut self, ui: &mut Ui<Msg>) {
        let ev = core::mem::replace(&mut *self.worker.result.lock(), WorkerEvent::None);
        match ev {
            WorkerEvent::Loaded(label, engine) => {
                self.stop_poll();
                self.loading_label = None;
                self.state.engine = Some(engine);
                self.state.model_label = label;
                self.state.messages.clear();
                println!("aichat: loaded {}", self.state.status_text());
                ui.set_text(self.status, &self.state.status_text());
                ui.set_text(self.transcript, &self.state.transcript());
                ui.focus(self.input);
                return;
            }
            WorkerEvent::LoadFailed(label, err) => {
                self.stop_poll();
                self.loading_label = None;
                println!("aichat: load failed: {err}");
                ui.set_text(self.status, &format!("GGUF inválido: {err}"));
                ui.set_text(self.transcript, &format!("No se pudo cargar {label}: {err}"));
                return;
            }
            WorkerEvent::Generated(engine, reply, elapsed_ms, tokens) => {
                self.stop_poll();
                self.generating = false;
                self.state.engine = Some(engine);
                self.state
                    .messages
                    .push((maxos_agent::Role::Assistant, reply));
                let tok_s_x10 = (tokens as u128 * 10_000) / elapsed_ms;
                let whole = tok_s_x10 / 10;
                let frac = tok_s_x10 % 10;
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
            let pct = self.worker.percent.load(Ordering::Acquire);
            let done = self.worker.done_layers.load(Ordering::Acquire);
            let total = self.worker.total_layers.load(Ordering::Acquire);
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
            let partial = self.worker.streaming_text.lock().clone();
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
                let d = FileDialog::open().filter("GGUF models", &["gguf"]);
                self.dialogs.file(ui, d, Msg::OpenChosen);
            }
            Msg::OpenChosen(Some(path)) => {
                self.start_load_model(ui, &path);
            }
            Msg::OpenChosen(None) => ui.focus(self.input),
            Msg::Poll => self.poll(ui),
            Msg::Clear => {
                if self.worker.busy.load(Ordering::Acquire) {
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

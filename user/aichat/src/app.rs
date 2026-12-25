//! Native MaxOS desktop window for `aichat` (`libs/ui` + `libs/app`).

use alloc::format;
use alloc::string::String;

use aichat::ChatState;
use maxos_agent::local::LocalEngine;
use maxos_app::dialogs::{DialogMsg, Dialogs, FileDialog};
use maxos_app::{Context, SourceId, WindowOptions};
use maxos_llm::{Error as LlmError, GgufReader, LoadStep, ModelLoader, Sampler};
use maxos_rt::fs::{File, SeekFrom};
use maxos_rt::println;
use maxos_rt::time::Instant;
use maxos_ui::*;

maxos_rt::entry!(main);

const DEFAULT_MAX_TOKENS: usize = 256;

#[derive(Clone, Debug)]
enum Msg {
    OpenModel,
    OpenChosen(Option<String>),
    LoadTick,
    Clear,
    Send,
    Dialog(DialogMsg),
}

impl From<DialogMsg> for Msg {
    fn from(m: DialogMsg) -> Msg {
        Msg::Dialog(m)
    }
}

struct AiChatApp {
    cx: Context<Msg>,
    state: ChatState,
    dialogs: Dialogs<Msg>,
    status: WidgetId,
    transcript: WidgetId,
    input: WidgetId,
    loader: Option<(String, u64, ModelLoader<RtFileReader>)>,
    load_timer: Option<SourceId>,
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
                    // Top toolbar: Open .gguf, Clear, and model/RAM status
                    b.row()
                        .spacing(8)
                        .align_items(Align::Center)
                        .children(|b| {
                            b.button("Abrir .gguf").on_click(Msg::OpenModel);
                            b.button("Limpiar").on_click(Msg::Clear);
                            b.label(&initial_status).dim().fill().bind(&mut status);
                        });

                    // Scrollable multi-line chat transcript
                    b.text_area(&initial_transcript)
                        .fill()
                        .bind(&mut transcript);

                    // Bottom prompt bar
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
            loader: None,
            load_timer: None,
        }
    }

    fn stop_loader(&mut self) {
        self.loader = None;
        if let Some(id) = self.load_timer.take() {
            self.cx.cancel(id);
        }
    }

    fn start_load_model(&mut self, ui: &mut Ui<Msg>, path: &str) {
        self.stop_loader();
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
        println!("aichat: loading GGUF ({mib} MiB) incrementally...");
        ui.set_text(self.status, &format!("Cargando {label} ({mib} MiB)... 0%"));
        ui.set_text(
            self.transcript,
            &format!("Cargando modelo {label} ({mib} MiB)...\nLeyendo cabecera GGUF y vocabulario..."),
        );
        self.loader = Some((label, mib, ModelLoader::new(RtFileReader(file), file_len)));
        self.load_timer = Some(self.cx.every(1, Msg::LoadTick));
    }

    fn step_load(&mut self, ui: &mut Ui<Msg>) {
        let Some((label, mib, mut loader)) = self.loader.take() else {
            self.stop_loader();
            return;
        };
        match loader.step() {
            Ok(LoadStep::Progress {
                done_layers,
                total_layers,
                percent,
            }) => {
                println!("aichat: {label} {percent}% ({done_layers}/{total_layers})");
                ui.set_text(
                    self.status,
                    &format!("Cargando {label}: {percent}% (capa {done_layers}/{total_layers} · {mib} MiB)"),
                );
                ui.set_text(
                    self.transcript,
                    &format!(
                        "Cargando {label} ({mib} MiB)...\nProgreso: {percent}% (capa {done_layers} de {total_layers})"
                    ),
                );
                self.loader = Some((label, mib, loader));
            }
            Ok(LoadStep::Done(model)) => {
                self.stop_loader();
                let engine = LocalEngine {
                    model,
                    sampler: Sampler::greedy(),
                };
                self.state.engine = Some(engine);
                self.state.model_label = label;
                self.state.messages.clear();
                println!("aichat: loaded {}", self.state.status_text());
                ui.set_text(self.status, &self.state.status_text());
                ui.set_text(self.transcript, &self.state.transcript());
                ui.focus(self.input);
            }
            Err(e) => {
                self.stop_loader();
                println!("aichat: invalid GGUF: {e:?}");
                ui.set_text(self.status, &format!("GGUF inválido: {e:?}"));
                ui.set_text(
                    self.transcript,
                    &format!("No se pudo cargar {label}: {e:?}"),
                );
            }
        }
    }

    fn send(&mut self, ui: &mut Ui<Msg>) {
        let raw = ui.text(self.input);
        let prompt = raw.trim();
        if prompt.is_empty() {
            return;
        }
        if self.state.engine.is_none() {
            ui.set_text(self.status, "Abre primero un archivo .gguf");
            return;
        }
        let prompt_owned = String::from(prompt);
        ui.set_text(self.input, "");

        let start = Instant::now();
        let mut generated_tokens = 0usize;
        let res = self
            .state
            .send_prompt(&prompt_owned, DEFAULT_MAX_TOKENS, |_| {
                generated_tokens += 1;
            });

        match res {
            Ok(_) => {
                let elapsed_ms = start.elapsed().as_millis().max(1);
                let tok_s_x10 = (generated_tokens as u128 * 10_000) / elapsed_ms;
                let whole = tok_s_x10 / 10;
                let frac = tok_s_x10 % 10;
                ui.set_text(
                    self.status,
                    &format!("{} · {whole}.{frac} tok/s", self.state.status_text()),
                );
                ui.set_text(self.transcript, &self.state.transcript());
            }
            Err(e) => {
                ui.set_text(self.status, e);
            }
        }
        ui.focus(self.input);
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
            Msg::LoadTick => self.step_load(ui),
            Msg::Clear => {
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

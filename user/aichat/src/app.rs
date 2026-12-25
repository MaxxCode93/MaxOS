//! Native MaxOS desktop window for `aichat` (`libs/ui` + `libs/app`).

use alloc::format;
use alloc::string::String;

use aichat::ChatState;
use maxos_app::dialogs::{DialogMsg, Dialogs, FileDialog};
use maxos_app::{Context, WindowOptions};
use maxos_llm::{Error as LlmError, GgufReader};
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
    state: ChatState,
    dialogs: Dialogs<Msg>,
    status: WidgetId,
    transcript: WidgetId,
    input: WidgetId,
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
    fn new(ui: &mut Ui<Msg>, _cx: &Context<Msg>) -> Self {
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
            state,
            dialogs: Dialogs::new(),
            status,
            transcript,
            input,
        }
    }

    fn load_model(&mut self, ui: &mut Ui<Msg>, path: &str) {
        ui.set_text(self.status, &format!("Cargando {path}..."));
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
        println!("aichat: loading GGUF ({} MiB)...", file_len / (1024 * 1024));
        let label = path.rsplit('/').next().unwrap_or(path);
        let mut reader = RtFileReader(file);
        match self.state.load_gguf_reader(label, &mut reader, file_len) {
            Ok(_) => {
                println!("aichat: loaded {}", self.state.status_text());
                ui.set_text(self.status, &self.state.status_text());
                ui.set_text(self.transcript, &self.state.transcript());
            }
            Err(e) => {
                println!("aichat: invalid GGUF: {e:?}");
                ui.set_text(self.status, &format!("GGUF inválido: {e:?}"));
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
                self.load_model(ui, &path);
                ui.focus(self.input);
            }
            Msg::OpenChosen(None) => ui.focus(self.input),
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
            .app("AI Chat", Icon::Star)
            .min_size(520, 400)
            .centered(),
        AiChatApp::new,
    )
}

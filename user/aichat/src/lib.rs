//! `aichat` core state (`no_std` + `alloc`), tested on host with `cargo test -p aichat`.

#![no_std]

extern crate alloc;

pub mod text;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use maxos_agent::Role;
use maxos_agent::local::LocalEngine;
use maxos_llm::{Error as LlmError, GgufReader};

/// A piece of a reply: plain text (`lang` is `None`) or a fenced code block.
#[derive(Debug, PartialEq)]
pub struct Segment<'a> {
    pub lang: Option<&'a str>,
    pub text: &'a str,
}

/// Splits a reply at its Markdown code fences. An unclosed fence runs to the end.
pub fn segments(reply: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut lang = None;
    let (mut start, mut pos) = (0, 0);
    for line in reply.split_inclusive('\n') {
        if let Some(rest) = line.trim_start().strip_prefix("```") {
            push_segment(&mut out, lang, &reply[start..pos]);
            lang = match lang {
                Some(_) => None,
                None if rest.trim().is_empty() => Some("código"),
                None => Some(rest.trim()),
            };
            start = pos + line.len();
        }
        pos += line.len();
    }
    push_segment(&mut out, lang, &reply[start..]);
    out
}

fn push_segment<'a>(out: &mut Vec<Segment<'a>>, lang: Option<&'a str>, text: &'a str) {
    let text = text.trim_matches('\n');
    if !text.trim().is_empty() {
        out.push(Segment { lang, text });
    }
}

/// Nombre legible de un archivo de modelo: «qwen2.5-coder-3b-instruct-q6_k.gguf» queda
/// en «Qwen Coder 3B».
pub fn pretty_name(file: &str) -> String {
    let stem = file.strip_suffix(".gguf").unwrap_or(file);
    let mut out = String::new();
    for (i, part) in stem.split(['-', '_']).enumerate() {
        let low = part.to_ascii_lowercase();
        let quant = low.len() > 1 && low.starts_with('q') && low.as_bytes()[1].is_ascii_digit();
        if quant || matches!(low.as_str(), "instruct" | "chat" | "it") {
            break;
        }
        let part = if i == 0 {
            part.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
        } else {
            part
        };
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        if part.starts_with(|c: char| c.is_ascii_digit()) {
            out.push_str(&part.to_ascii_uppercase());
        } else {
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                out.push_str(chars.as_str());
            }
        }
    }
    if out.is_empty() {
        String::from(file)
    } else {
        out
    }
}

/// Cuántas conversaciones enseña «Recientes»; al pasarse se descarta la última de la lista.
pub const MAX_RECENTS: usize = 6;

/// Una conversación guardada en memoria.
pub struct Chat {
    pub messages: Vec<(Role, String)>,
    pub ctx_used: usize,
    pub cut: bool,
}

fn first_line(messages: &[(Role, String)]) -> &str {
    messages
        .first()
        .and_then(|(_, text)| text.lines().next())
        .unwrap_or("")
}

/// Holds the active local GGUF engine and chat transcript.
pub struct ChatState {
    pub engine: Option<LocalEngine>,
    pub model_label: String,
    pub messages: Vec<(Role, String)>,
    /// Las conversaciones que no están abiertas, en el orden de la lista.
    pub others: Vec<Chat>,
    /// Fila que ocupa en la lista la conversación abierta.
    pub slot: usize,
}

impl Default for ChatState {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatState {
    pub fn new() -> Self {
        Self {
            engine: None,
            model_label: String::new(),
            messages: Vec::new(),
            others: Vec::new(),
            slot: 0,
        }
    }

    /// Fila marcada en «Recientes»; `None` si la conversación abierta aún está vacía.
    pub fn current_row(&self) -> Option<usize> {
        (!self.messages.is_empty()).then(|| self.slot.min(self.others.len()))
    }

    /// Títulos de «Recientes»: la primera línea de cada conversación.
    pub fn recent_titles(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.others.iter().map(|c| first_line(&c.messages)).collect();
        if let Some(row) = self.current_row() {
            out.insert(row, first_line(&self.messages));
        }
        out.truncate(MAX_RECENTS);
        out
    }

    /// Devuelve la conversación abierta a la lista (las vacías no se guardan).
    fn archive(&mut self, ctx_used: usize, cut: bool) {
        let Some(row) = self.current_row() else {
            return;
        };
        let messages = core::mem::take(&mut self.messages);
        self.others.insert(
            row,
            Chat {
                messages,
                ctx_used,
                cut,
            },
        );
        self.others.truncate(MAX_RECENTS);
    }

    /// Guarda la conversación abierta y empieza otra, que irá la primera.
    pub fn new_chat(&mut self, ctx_used: usize, cut: bool) {
        self.archive(ctx_used, cut);
        self.slot = 0;
    }

    /// Abre la conversación de la fila `row` y devuelve su contexto usado y si quedó
    /// cortada. `None` si la fila no existe o ya es la abierta.
    pub fn open(&mut self, row: usize, ctx_used: usize, cut: bool) -> Option<(usize, bool)> {
        if self.current_row() == Some(row) || row >= self.recent_titles().len() {
            return None;
        }
        self.archive(ctx_used, cut);
        let chat = self.others.remove(row);
        self.messages = chat.messages;
        self.slot = row;
        Some((chat.ctx_used, chat.cut))
    }

    /// Loads a `.gguf` model from bytes and resets the conversation.
    pub fn load_gguf(&mut self, label: &str, bytes: &[u8]) -> Result<String, LlmError> {
        let engine = LocalEngine::from_gguf_bytes(bytes)?;
        let summary = engine.summary();
        self.engine = Some(engine);
        self.model_label = String::from(label);
        self.messages.clear();
        Ok(summary)
    }

    /// Streams a `.gguf` model tensor-by-tensor (`1x` peak RAM) and resets the conversation.
    pub fn load_gguf_reader<R: GgufReader + ?Sized>(
        &mut self,
        label: &str,
        r: &mut R,
        file_len: u64,
    ) -> Result<String, LlmError> {
        let engine = LocalEngine::from_gguf_reader(r, file_len)?;
        let summary = engine.summary();
        self.engine = Some(engine);
        self.model_label = String::from(label);
        self.messages.clear();
        Ok(summary)
    }

    /// Returns the status bar text.
    pub fn status_text(&self) -> String {
        match &self.engine {
            Some(e) => format!("{} ({})", self.model_label, e.summary()),
            None => String::from("Sin modelo cargado — pulsa 'Abrir .gguf'"),
        }
    }

    /// Clears the chat history and resets the model's KV cache.
    pub fn clear(&mut self) {
        self.messages.clear();
        if let Some(e) = &mut self.engine {
            e.model.reset_cache();
        }
    }

    /// Appends a user prompt, runs inference, and stores the assistant reply.
    pub fn send_prompt<F>(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        on_piece: F,
    ) -> Result<String, &'static str>
    where
        F: FnMut(&str),
    {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return Err("empty prompt");
        }
        let Some(engine) = &mut self.engine else {
            return Err("no model loaded");
        };
        let reply = engine.chat_turn(&self.messages, trimmed, max_tokens, on_piece);
        self.messages.push((Role::User, String::from(trimmed)));
        self.messages.push((Role::Assistant, reply.clone()));
        Ok(reply)
    }

    /// Formats the conversation transcript for the UI text view.
    pub fn transcript(&self) -> String {
        if self.messages.is_empty() {
            return String::from(
                "Bienvenido a MaxOS AI Chat (100% offline).\n\
                 Abre un archivo .gguf desde /Storage o /Data y escribe abajo para conversar.",
            );
        }
        let mut out = String::new();
        for (i, (role, text)) in self.messages.iter().enumerate() {
            if i > 0 {
                out.push_str("\n\n");
            }
            match role {
                Role::User => out.push_str("Tú: "),
                Role::Assistant => out.push_str("IA: "),
            }
            out.push_str(text);
        }
        out
    }
}

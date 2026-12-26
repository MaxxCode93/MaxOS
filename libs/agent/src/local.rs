//! Local offline GGUF inference engine wrapper for `maxos-agent` (`no_std` + `alloc`).

use alloc::format;
use alloc::string::String;

use maxos_llm::{Error as LlmError, GgufReader, Model, Sampler};

use crate::message::Role;

/// Offline local LLM engine backed by `maxos_llm::Model`.
pub struct LocalEngine {
    pub model: Model,
    pub sampler: Sampler,
}

impl LocalEngine {
    /// Loads a quantized GGUF model from raw bytes.
    pub fn from_gguf_bytes(bytes: &[u8]) -> Result<Self, LlmError> {
        let model = Model::from_gguf_bytes(bytes)?;
        Ok(Self {
            model,
            sampler: Sampler::greedy(),
        })
    }

    /// Streams a quantized GGUF model tensor-by-tensor (`1x` peak RAM).
    pub fn from_gguf_reader<R: GgufReader + ?Sized>(
        r: &mut R,
        file_len: u64,
    ) -> Result<Self, LlmError> {
        let model = Model::from_gguf_reader(r, file_len)?;
        Ok(Self {
            model,
            sampler: Sampler::greedy(),
        })
    }

    /// Returns a compact human-readable summary of the loaded model and its RAM footprint.
    pub fn summary(&self) -> String {
        let c = &self.model.config;
        let mib = self.model.memory_bytes() / (1024 * 1024);
        format!(
            "{} · dim={} · layers={} · heads={}/{} · ctx={} · {} MiB RAM",
            c.arch, c.dim, c.n_layers, c.n_heads, c.n_kv_heads, c.max_seq_len, mib
        )
    }

    pub fn memory_bytes(&self) -> usize {
        self.model.memory_bytes()
    }

    /// Formats conversation turns into a clean prompt string for local models.
    pub fn format_prompt(history: &[(Role, String)], user_prompt: &str) -> String {
        let mut p = String::new();
        for (role, text) in history {
            match role {
                Role::User => {
                    p.push_str("User: ");
                    p.push_str(text);
                    p.push('\n');
                }
                Role::Assistant => {
                    p.push_str("Assistant: ");
                    p.push_str(text);
                    p.push('\n');
                }
            }
        }
        p.push_str("User: ");
        p.push_str(user_prompt);
        p.push_str("\nAssistant:");
        p
    }

    /// ChatML prompt (Qwen). No system message, to keep the prompt short.
    pub fn format_chatml(history: &[(Role, String)], user_prompt: &str) -> String {
        let mut p = String::new();
        let mut turn = |role: &str, text: &str| {
            p.push_str("<|im_start|>");
            p.push_str(role);
            p.push('\n');
            p.push_str(text);
            p.push_str("<|im_end|>\n");
        };
        for (role, text) in history {
            match role {
                Role::User => turn("user", text),
                Role::Assistant => turn("assistant", text),
            }
        }
        turn("user", user_prompt);
        p.push_str("<|im_start|>assistant\n");
        p
    }

    /// Runs one chat turn, streaming generated pieces to `on_piece` and returning the full reply.
    pub fn chat_turn<F>(
        &mut self,
        history: &[(Role, String)],
        user_prompt: &str,
        max_tokens: usize,
        mut on_piece: F,
    ) -> String
    where
        F: FnMut(&str),
    {
        let prompt = if self.model.tokenizer.has_chatml() {
            Self::format_chatml(history, user_prompt)
        } else {
            Self::format_prompt(history, user_prompt)
        };
        let mut reply = String::new();
        let _ = self
            .model
            .generate(&prompt, max_tokens, &mut self.sampler, |piece| {
                reply.push_str(piece);
                on_piece(piece);
            });
        reply
    }
}

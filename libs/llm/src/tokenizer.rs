//! BPE tokenizer initialized directly from GGUF metadata (`no_std` + `alloc`).
//!
//! Supports both SentencePiece-style (`tokenizer.ggml.scores`, `▁` spaces, `<0xXX>` byte
//! tokens) and GPT-2 / Qwen2-style (`tokenizer.ggml.merges`, `Ġ` spaces).

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::gguf::{Error, GgufFile};

#[derive(Clone, Debug)]
pub struct Tokenizer {
    vocab: Vec<String>,
    scores: Vec<f32>,
    token_to_id: BTreeMap<String, u32>,
    merges: BTreeMap<(String, String), usize>,
    pub bos_id: u32,
    pub eos_id: u32,
    is_gpt2_bpe: bool,
}

impl Tokenizer {
    pub fn from_gguf(gguf: &GgufFile) -> Result<Self, Error> {
        let tokens_val = gguf
            .metadata
            .get("tokenizer.ggml.tokens")
            .ok_or(Error::MissingMetadata("tokenizer.ggml.tokens"))?;
        let arr = tokens_val
            .as_array()
            .ok_or(Error::MissingMetadata("tokenizer.ggml.tokens"))?;

        let mut vocab = Vec::with_capacity(arr.len());
        let mut token_to_id = BTreeMap::new();
        for (i, v) in arr.iter().enumerate() {
            let s = v.as_str().ok_or(Error::InvalidUtf8)?;
            let owned = String::from(s);
            token_to_id.insert(owned.clone(), i as u32);
            vocab.push(owned);
        }

        let mut scores = Vec::with_capacity(vocab.len());
        if let Some(sc_arr) = gguf
            .metadata
            .get("tokenizer.ggml.scores")
            .and_then(|v| v.as_array())
        {
            for v in sc_arr {
                scores.push(v.as_f32().unwrap_or(0.0));
            }
        }
        if scores.len() < vocab.len() {
            scores.resize(vocab.len(), 0.0);
        }

        let mut merges = BTreeMap::new();
        if let Some(m_arr) = gguf
            .metadata
            .get("tokenizer.ggml.merges")
            .and_then(|v| v.as_array())
        {
            for (rank, v) in m_arr.iter().enumerate() {
                if let Some(pair_str) = v.as_str()
                    && let Some((a, b)) = pair_str.split_once(' ')
                {
                    merges.insert((String::from(a), String::from(b)), rank);
                }
            }
        }

        let model_kind = gguf.meta_str("tokenizer.ggml.model").unwrap_or("llama");
        let is_gpt2_bpe = model_kind == "gpt2" || !merges.is_empty();

        let bos_id = gguf.meta_u32("tokenizer.ggml.bos_token_id").unwrap_or(1);
        let eos_id = gguf.meta_u32("tokenizer.ggml.eos_token_id").unwrap_or(2);

        Ok(Self {
            vocab,
            scores,
            token_to_id,
            merges,
            bos_id,
            eos_id,
            is_gpt2_bpe,
        })
    }

    pub fn vocab_size(&self) -> usize {
        self.vocab.len()
    }

    /// Encodes `text` into token IDs using greedy BPE merges.
    pub fn encode(&self, text: &str, add_bos: bool) -> Vec<u32> {
        let mut out = Vec::new();
        if add_bos && (self.bos_id as usize) < self.vocab.len() {
            out.push(self.bos_id);
        }
        if text.is_empty() {
            return out;
        }

        let normalized = if self.is_gpt2_bpe {
            text.replace(' ', "\u{0120}").replace('\n', "\u{010a}")
        } else {
            // SentencePiece: leading space or spaces become U+2581 ('▁')
            let mut s = String::with_capacity(text.len() + 4);
            s.push('\u{2581}');
            for ch in text.chars() {
                if ch == ' ' {
                    s.push('\u{2581}');
                } else {
                    s.push(ch);
                }
            }
            s
        };

        // Initial segmentation: each UTF-8 character as a symbol (falling back to byte tokens)
        let mut syms: Vec<String> = Vec::new();
        for ch in normalized.chars() {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            if self.token_to_id.contains_key(s) {
                syms.push(String::from(s));
            } else {
                for &b in s.as_bytes() {
                    let hex = format!("<0x{b:02X}>");
                    if self.token_to_id.contains_key(&hex) {
                        syms.push(hex);
                    }
                }
            }
        }

        // Iteratively merge the best adjacent pair
        while syms.len() >= 2 {
            let mut best_idx: Option<usize> = None;
            let mut best_rank_or_score = if self.merges.is_empty() {
                f32::NEG_INFINITY
            } else {
                usize::MAX as f32
            };

            for i in 0..(syms.len() - 1) {
                if !self.merges.is_empty() {
                    if let Some(&rank) = self.merges.get(&(syms[i].clone(), syms[i + 1].clone()))
                        && (rank as f32) < best_rank_or_score
                    {
                        best_rank_or_score = rank as f32;
                        best_idx = Some(i);
                    }
                } else {
                    let mut merged = String::with_capacity(syms[i].len() + syms[i + 1].len());
                    merged.push_str(&syms[i]);
                    merged.push_str(&syms[i + 1]);
                    if let Some(&id) = self.token_to_id.get(&merged) {
                        let sc = self.scores.get(id as usize).copied().unwrap_or(0.0);
                        if sc > best_rank_or_score {
                            best_rank_or_score = sc;
                            best_idx = Some(i);
                        }
                    }
                }
            }

            let Some(i) = best_idx else {
                break;
            };
            let right = syms.remove(i + 1);
            syms[i].push_str(&right);
        }

        for sym in syms {
            if let Some(&id) = self.token_to_id.get(&sym) {
                out.push(id);
            }
        }
        out
    }

    /// Decodes a single token ID to printable text.
    pub fn decode_token(&self, id: u32) -> String {
        let Some(raw) = self.vocab.get(id as usize) else {
            return String::new();
        };
        if raw.starts_with("<0x") && raw.ends_with('>') && raw.len() == 6 {
            if let Ok(b) = u8::from_str_radix(&raw[3..5], 16) {
                let bytes = [b];
                return String::from_utf8_lossy(&bytes).into_owned();
            }
        }
        if self.is_gpt2_bpe {
            raw.replace('\u{0120}', " ").replace('\u{010a}', "\n")
        } else {
            raw.replace('\u{2581}', " ")
        }
    }

    /// Decodes a sequence of token IDs into a `String`.
    pub fn decode(&self, ids: &[u32]) -> String {
        let mut out = String::new();
        for &id in ids {
            if id == self.bos_id || id == self.eos_id {
                continue;
            }
            out.push_str(&self.decode_token(id));
        }
        out
    }
}

//! BPE tokenizer initialized directly from GGUF metadata (`no_std` + `alloc`).
//!
//! Supports both SentencePiece-style (`tokenizer.ggml.scores`, `▁` spaces, `<0xXX>` byte
//! tokens) and GPT-2 / Qwen2-style (`tokenizer.ggml.merges`, `Ġ` spaces).

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::gguf::{Error, GgufFile};

/// ChatML control tokens (Qwen): encoded as one ID each, never split by BPE.
const SPECIAL_TOKENS: [&str; 3] = ["<|im_start|>", "<|im_end|>", "<|endoftext|>"];

/// GPT-2 byte <-> char table: printable bytes map to themselves, the rest to U+0100 onwards
/// in ascending byte order.
fn is_direct_byte(b: u8) -> bool {
    matches!(b, b'!'..=b'~' | 0xA1..=0xAC | 0xAE..=0xFF)
}

fn byte_to_char(b: u8) -> char {
    if is_direct_byte(b) {
        return char::from(b);
    }
    let n = (0..b).filter(|&x| !is_direct_byte(x)).count() as u32;
    char::from_u32(256 + n).unwrap_or('?')
}

fn char_to_byte(c: char) -> Option<u8> {
    let u = c as u32;
    if u < 256 {
        return Some(u as u8).filter(|&b| is_direct_byte(b));
    }
    (0..=255u8)
        .filter(|&b| !is_direct_byte(b))
        .nth((u - 256) as usize)
}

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
        let mut rest = text;
        while !rest.is_empty() {
            // Earliest special token in what is left, if any.
            let next = SPECIAL_TOKENS
                .iter()
                .filter_map(|&s| {
                    let id = *self.token_to_id.get(s)?;
                    rest.find(s).map(|at| (at, s.len(), id))
                })
                .min_by_key(|&(at, _, _)| at);
            let Some((at, len, id)) = next else {
                self.encode_plain(rest, &mut out);
                break;
            };
            self.encode_plain(&rest[..at], &mut out);
            out.push(id);
            rest = &rest[at + len..];
        }
        out
    }

    /// Encodes a stretch of text that holds no special tokens.
    fn encode_plain(&self, text: &str, out: &mut Vec<u32>) {
        if text.is_empty() {
            return;
        }

        let normalized = if self.is_gpt2_bpe {
            // One symbol per UTF-8 byte.
            text.bytes().map(byte_to_char).collect::<String>()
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
    }

    /// `true` when the vocabulary has the ChatML markers.
    pub fn has_chatml(&self) -> bool {
        self.token_to_id.contains_key("<|im_start|>") && self.token_to_id.contains_key("<|im_end|>")
    }

    /// `true` when generation must stop at `id`.
    pub fn is_stop(&self, id: u32) -> bool {
        id == self.eos_id
            || self
                .vocab
                .get(id as usize)
                .is_some_and(|t| SPECIAL_TOKENS.contains(&t.as_str()))
    }

    /// Raw bytes of a token. A character may be split across several tokens.
    pub fn token_bytes(&self, id: u32) -> Vec<u8> {
        let Some(raw) = self.vocab.get(id as usize) else {
            return Vec::new();
        };
        if raw.starts_with("<0x")
            && raw.ends_with('>')
            && raw.len() == 6
            && let Ok(b) = u8::from_str_radix(&raw[3..5], 16)
        {
            return Vec::from([b]);
        }
        if !self.is_gpt2_bpe {
            return raw.replace('\u{2581}', " ").into_bytes();
        }
        let mut out = Vec::with_capacity(raw.len());
        for c in raw.chars() {
            match char_to_byte(c) {
                Some(b) => out.push(b),
                None => out.extend_from_slice(c.encode_utf8(&mut [0u8; 4]).as_bytes()),
            }
        }
        out
    }

    /// Decodes a single token ID to printable text.
    pub fn decode_token(&self, id: u32) -> String {
        String::from_utf8_lossy(&self.token_bytes(id)).into_owned()
    }

    /// Decodes a sequence of token IDs into a `String`.
    pub fn decode(&self, ids: &[u32]) -> String {
        let mut out = Vec::new();
        for &id in ids {
            if id == self.bos_id || id == self.eos_id {
                continue;
            }
            out.extend_from_slice(&self.token_bytes(id));
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}

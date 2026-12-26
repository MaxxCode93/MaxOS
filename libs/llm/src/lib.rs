//! # maxos-llm — Native `no_std` quantized LLM inference engine for MaxOS
//!
//! Zero third-party crates (`core` + `alloc`). Parses standard GGUF v2/v3 files, keeps
//! weights quantized (`Q4_0`, `Q8_0`, `F16`, `F32`) in RAM, and runs Llama / Qwen2 / Mistral
//! Transformer inference with a built-in BPE tokenizer.

#![no_std]

extern crate alloc;

pub mod gguf;
pub mod math;
pub mod model;
pub mod par;
pub mod quant;
pub mod tokenizer;

pub use gguf::{Error, GgufFile, GgufReader, TensorInfo, Value};
pub use model::{LoadStep, Model, ModelConfig, ModelLoader, Sampler};
pub use quant::GgmlType;
pub use tokenizer::Tokenizer;

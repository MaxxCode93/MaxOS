//! Quantized Llama / Qwen2 / Mistral Transformer inference engine (`no_std` + `alloc`).
//!
//! Weights remain in their native GGUF quantization (`Q4_0`, `Q8_0`, `F16`, `F32`) in RAM
//! and are multiplied on the fly via fused dot products, keeping memory usage minimal.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::gguf::{Error, GgufFile, GgufReader};
use crate::math::{cosf, f16_to_f32, powf, rmsnorm, silu, sinf, softmax, sqrtf};
use crate::quant::{
    GgmlType, dequantize_row_q4_0, dequantize_row_q4_k, dequantize_row_q6_k, dequantize_row_q8_0,
    vec_dot_f16_f32, vec_dot_f32_bytes, vec_dot_q4_0_f32, vec_dot_q4_k_f32, vec_dot_q6_k_f32,
    vec_dot_q8_0_f32,
};
use crate::par::Pool;
use crate::tokenizer::Tokenizer;

#[derive(Clone, Debug)]
pub struct ModelConfig {
    pub arch: String,
    pub dim: usize,
    pub hidden_dim: usize,
    pub n_layers: usize,
    pub n_heads: usize,
    pub n_kv_heads: usize,
    pub head_dim: usize,
    pub vocab_size: usize,
    pub max_seq_len: usize,
    pub rms_eps: f32,
    pub rope_freq_base: f32,
}

impl ModelConfig {
    pub fn from_gguf(gguf: &GgufFile, vocab_size: usize) -> Result<Self, Error> {
        let arch = gguf.meta_str("general.architecture").unwrap_or("llama");
        if arch != "llama" && arch != "qwen2" && arch != "mistral" {
            return Err(Error::UnsupportedArchitecture(String::from(arch)));
        }

        let get_u32 = |suffix: &str| -> Result<usize, Error> {
            let key = format!("{arch}.{suffix}");
            gguf.meta_u32(&key)
                .map(|v| v as usize)
                .ok_or(Error::MissingMetadata("architecture hyperparameter"))
        };

        let dim = get_u32("embedding_length")?;
        let hidden_dim = get_u32("feed_forward_length")?;
        let n_layers = get_u32("block_count")?;
        let n_heads = get_u32("attention.head_count")?;
        let n_kv_heads = gguf
            .meta_u32(&format!("{arch}.attention.head_count_kv"))
            .map(|v| v as usize)
            .unwrap_or(n_heads);
        let max_seq_len = gguf
            .meta_u32(&format!("{arch}.context_length"))
            .map(|v| (v as usize).min(4096))
            .unwrap_or(2048);
        let rms_eps = gguf
            .meta_f32(&format!("{arch}.attention.layer_norm_rms_epsilon"))
            .unwrap_or(1e-5);
        let rope_freq_base = gguf
            .meta_f32(&format!("{arch}.rope.freq_base"))
            .unwrap_or(10000.0);

        if n_heads == 0 || n_kv_heads == 0 || !dim.is_multiple_of(n_heads) {
            return Err(Error::MissingMetadata("invalid head geometry"));
        }

        Ok(Self {
            arch: String::from(arch),
            dim,
            hidden_dim,
            n_layers,
            n_heads,
            n_kv_heads,
            head_dim: dim / n_heads,
            vocab_size,
            max_seq_len,
            rms_eps,
            rope_freq_base,
        })
    }
}

#[derive(Clone)]
struct QuantTensor {
    ggml_type: GgmlType,
    rows: usize,
    cols: usize,
    row_bytes: usize,
    data: Vec<u8>,
}

impl QuantTensor {
    fn from_gguf(gguf: &GgufFile, file_bytes: &[u8], name: &str) -> Result<Self, Error> {
        let info = gguf.tensor(name)?;
        match info.ggml_type {
            GgmlType::F32
            | GgmlType::F16
            | GgmlType::Q8_0
            | GgmlType::Q4_0
            | GgmlType::Q4K
            | GgmlType::Q6K => {}
            other => return Err(Error::UnsupportedTensorType(String::from(name), other)),
        }
        let cols = usize::try_from(info.dims[0]).map_err(|_| Error::OutOfBounds)?;
        let rows = if info.n_dims >= 2 {
            usize::try_from(info.dims[1]).map_err(|_| Error::OutOfBounds)?
        } else {
            1
        };
        let row_bytes = info
            .ggml_type
            .row_bytes(cols)
            .ok_or(Error::OutOfBounds)?;
        let bytes = gguf.tensor_bytes(file_bytes, info)?;
        Ok(Self {
            ggml_type: info.ggml_type,
            rows,
            cols,
            row_bytes,
            data: bytes.to_vec(),
        })
    }

    fn try_from_gguf(gguf: &GgufFile, file_bytes: &[u8], name: &str) -> Result<Option<Self>, Error> {
        if gguf.tensors.contains_key(name) {
            Self::from_gguf(gguf, file_bytes, name).map(Some)
        } else {
            Ok(None)
        }
    }

    fn from_reader<R: GgufReader + ?Sized>(
        gguf: &GgufFile,
        r: &mut R,
        name: &str,
    ) -> Result<Self, Error> {
        let info = gguf.tensor(name)?;
        match info.ggml_type {
            GgmlType::F32
            | GgmlType::F16
            | GgmlType::Q8_0
            | GgmlType::Q4_0
            | GgmlType::Q4K
            | GgmlType::Q6K => {}
            other => return Err(Error::UnsupportedTensorType(String::from(name), other)),
        }
        let cols = usize::try_from(info.dims[0]).map_err(|_| Error::OutOfBounds)?;
        let rows = if info.n_dims >= 2 {
            usize::try_from(info.dims[1]).map_err(|_| Error::OutOfBounds)?
        } else {
            1
        };
        let row_bytes = info
            .ggml_type
            .row_bytes(cols)
            .ok_or(Error::OutOfBounds)?;
        let data = gguf.read_tensor_vec(r, info)?;
        Ok(Self {
            ggml_type: info.ggml_type,
            rows,
            cols,
            row_bytes,
            data,
        })
    }

    fn try_from_reader<R: GgufReader + ?Sized>(
        gguf: &GgufFile,
        r: &mut R,
        name: &str,
    ) -> Result<Option<Self>, Error> {
        if gguf.tensors.contains_key(name) {
            Self::from_reader(gguf, r, name).map(Some)
        } else {
            Ok(None)
        }
    }

    fn row_slice(&self, row: usize) -> &[u8] {
        let start = row * self.row_bytes;
        &self.data[start..start + self.row_bytes]
    }

    /// Decodes a single row into `out` (`out.len() == self.cols`).
    fn decode_row(&self, row: usize, out: &mut [f32]) {
        let src = self.row_slice(row);
        match self.ggml_type {
            GgmlType::F32 => {
                for (i, dst) in out.iter_mut().enumerate() {
                    *dst = f32::from_le_bytes([
                        src[4 * i],
                        src[4 * i + 1],
                        src[4 * i + 2],
                        src[4 * i + 3],
                    ]);
                }
            }
            GgmlType::F16 => {
                for (i, dst) in out.iter_mut().enumerate() {
                    *dst = f16_to_f32(u16::from_le_bytes([src[2 * i], src[2 * i + 1]]));
                }
            }
            GgmlType::Q8_0 => dequantize_row_q8_0(src, out),
            GgmlType::Q4_0 => dequantize_row_q4_0(src, out),
            GgmlType::Q4K => dequantize_row_q4_k(src, out),
            GgmlType::Q6K => dequantize_row_q6_k(src, out),
            _ => unreachable!(),
        }
    }

    /// Matrix-vector multiply: `out[r] = dot(W[r, :], x)`.
    fn matmul(&self, pool: Option<&Pool>, out: &mut [f32], x: &[f32]) {
        debug_assert_eq!(out.len(), self.rows);
        debug_assert_eq!(x.len(), self.cols);
        let rows = out.len();
        let Some(pool) = pool.filter(|p| p.threads() > 1 && rows * self.cols >= p.min_work()) else {
            self.matmul_rows(0, out, x);
            return;
        };
        // Several chunks per thread, so a slower CPU does not hold the others back.
        let chunk = rows.div_ceil(pool.threads() * 4).max(1);
        let base = core::sync::atomic::AtomicPtr::new(out.as_mut_ptr());
        pool.run(rows.div_ceil(chunk), &|i| {
            let first = i * chunk;
            let len = chunk.min(rows - first);
            // SAFETY: the chunks are disjoint parts of `out`, and `run` returns only after
            // all of them have finished.
            let part = unsafe {
                core::slice::from_raw_parts_mut(
                    base.load(core::sync::atomic::Ordering::Relaxed).add(first),
                    len,
                )
            };
            self.matmul_rows(first, part, x);
        });
    }

    /// `out[i] = dot(W[first + i, :], x)`.
    fn matmul_rows(&self, first: usize, out: &mut [f32], x: &[f32]) {
        match self.ggml_type {
            GgmlType::F32 => {
                for (r, dst) in out.iter_mut().enumerate() {
                    *dst = vec_dot_f32_bytes(self.row_slice(first + r), x);
                }
            }
            GgmlType::F16 => {
                for (r, dst) in out.iter_mut().enumerate() {
                    *dst = vec_dot_f16_f32(self.row_slice(first + r), x);
                }
            }
            GgmlType::Q8_0 => {
                for (r, dst) in out.iter_mut().enumerate() {
                    *dst = vec_dot_q8_0_f32(self.row_slice(first + r), x);
                }
            }
            GgmlType::Q4_0 => {
                for (r, dst) in out.iter_mut().enumerate() {
                    *dst = vec_dot_q4_0_f32(self.row_slice(first + r), x);
                }
            }
            GgmlType::Q4K => {
                for (r, dst) in out.iter_mut().enumerate() {
                    *dst = vec_dot_q4_k_f32(self.row_slice(first + r), x);
                }
            }
            GgmlType::Q6K => {
                for (r, dst) in out.iter_mut().enumerate() {
                    *dst = vec_dot_q6_k_f32(self.row_slice(first + r), x);
                }
            }
            _ => unreachable!(),
        }
    }
}

fn load_f32_vec(gguf: &GgufFile, file_bytes: &[u8], name: &str) -> Result<Vec<f32>, Error> {
    let t = QuantTensor::from_gguf(gguf, file_bytes, name)?;
    let mut out = vec![0.0f32; t.cols * t.rows];
    for r in 0..t.rows {
        t.decode_row(r, &mut out[r * t.cols..(r + 1) * t.cols]);
    }
    Ok(out)
}

fn try_load_f32_vec(
    gguf: &GgufFile,
    file_bytes: &[u8],
    name: &str,
) -> Result<Option<Vec<f32>>, Error> {
    if gguf.tensors.contains_key(name) {
        load_f32_vec(gguf, file_bytes, name).map(Some)
    } else {
        Ok(None)
    }
}

fn load_f32_vec_reader<R: GgufReader + ?Sized>(
    gguf: &GgufFile,
    r: &mut R,
    name: &str,
) -> Result<Vec<f32>, Error> {
    let t = QuantTensor::from_reader(gguf, r, name)?;
    let mut out = vec![0.0f32; t.cols * t.rows];
    for r_idx in 0..t.rows {
        t.decode_row(r_idx, &mut out[r_idx * t.cols..(r_idx + 1) * t.cols]);
    }
    Ok(out)
}

fn try_load_f32_vec_reader<R: GgufReader + ?Sized>(
    gguf: &GgufFile,
    r: &mut R,
    name: &str,
) -> Result<Option<Vec<f32>>, Error> {
    if gguf.tensors.contains_key(name) {
        load_f32_vec_reader(gguf, r, name).map(Some)
    } else {
        Ok(None)
    }
}

struct LayerWeights {
    attn_norm: Vec<f32>,
    wq: QuantTensor,
    wk: QuantTensor,
    wv: QuantTensor,
    wo: QuantTensor,
    bq: Option<Vec<f32>>,
    bk: Option<Vec<f32>>,
    bv: Option<Vec<f32>>,
    ffn_norm: Vec<f32>,
    w_gate: QuantTensor,
    w_up: QuantTensor,
    w_down: QuantTensor,
}

struct RunState {
    x: Vec<f32>,
    xb: Vec<f32>,
    xb2: Vec<f32>,
    hb: Vec<f32>,
    hb2: Vec<f32>,
    q: Vec<f32>,
    k: Vec<f32>,
    v: Vec<f32>,
    att: Vec<f32>,
    logits: Vec<f32>,
    /// Key cache: `[layer][pos * kv_dim .. (pos + 1) * kv_dim]`
    key_cache: Vec<Vec<f32>>,
    /// Value cache: `[layer][pos * kv_dim .. (pos + 1) * kv_dim]`
    val_cache: Vec<Vec<f32>>,
    pool: Option<&'static Pool>,
    /// Token stored at each position of the KV cache.
    cached: Vec<u32>,
    /// Prompt tokens the last `generate` took from the cache.
    reused: usize,
    stop: Option<&'static core::sync::atomic::AtomicBool>,
    /// Prompt tokens evaluated and to evaluate.
    progress: Option<(
        &'static core::sync::atomic::AtomicUsize,
        &'static core::sync::atomic::AtomicUsize,
    )>,
    limit_hit: bool,
}

impl RunState {
    fn new(cfg: &ModelConfig) -> Self {
        let kv_dim = cfg.n_kv_heads * cfg.head_dim;
        let cache_len = cfg.max_seq_len * kv_dim;
        Self {
            x: vec![0.0; cfg.dim],
            xb: vec![0.0; cfg.dim],
            xb2: vec![0.0; cfg.dim],
            hb: vec![0.0; cfg.hidden_dim],
            hb2: vec![0.0; cfg.hidden_dim],
            q: vec![0.0; cfg.dim],
            k: vec![0.0; kv_dim],
            v: vec![0.0; kv_dim],
            att: vec![0.0; cfg.n_heads * cfg.max_seq_len],
            logits: vec![0.0; cfg.vocab_size],
            key_cache: (0..cfg.n_layers).map(|_| vec![0.0; cache_len]).collect(),
            val_cache: (0..cfg.n_layers).map(|_| vec![0.0; cache_len]).collect(),
            pool: None,
            cached: Vec::new(),
            reused: 0,
            stop: None,
            progress: None,
            limit_hit: false,
        }
    }
}

/// Progress returned by [`ModelLoader::step`].
pub enum LoadStep {
    /// Still loading (`done_layers` of `total_layers`, `percent` 0..=99).
    Progress {
        done_layers: usize,
        total_layers: usize,
        percent: u8,
    },
    /// All weights loaded; ready for inference.
    Done(Model),
}

/// Incremental layer-by-layer GGUF loader so UI apps can repaint and show `%` progress.
pub struct ModelLoader<R> {
    reader: R,
    file_len: u64,
    gguf: Option<GgufFile>,
    tokenizer: Option<Tokenizer>,
    config: Option<ModelConfig>,
    token_embd: Option<QuantTensor>,
    output_norm: Option<Vec<f32>>,
    output_weight: Option<QuantTensor>,
    layers: Vec<LayerWeights>,
    next_layer: usize,
}

impl<R: GgufReader> ModelLoader<R> {
    pub fn new(reader: R, file_len: u64) -> Self {
        Self {
            reader,
            file_len,
            gguf: None,
            tokenizer: None,
            config: None,
            token_embd: None,
            output_norm: None,
            output_weight: None,
            layers: Vec::new(),
            next_layer: 0,
        }
    }

    /// Advances loading by one stage (header -> embeddings -> 1 transformer layer per call).
    pub fn step(&mut self) -> Result<LoadStep, Error> {
        if self.gguf.is_none() {
            let gguf = GgufFile::parse_reader(&mut self.reader, self.file_len)?;
            let tokenizer = Tokenizer::from_gguf(&gguf)?;
            let config = ModelConfig::from_gguf(&gguf, tokenizer.vocab_size())?;
            let n_layers = config.n_layers;
            self.layers = Vec::with_capacity(n_layers);
            self.gguf = Some(gguf);
            self.tokenizer = Some(tokenizer);
            self.config = Some(config);
            return Ok(LoadStep::Progress {
                done_layers: 0,
                total_layers: n_layers,
                percent: 2,
            });
        }

        let gguf = self.gguf.as_ref().unwrap();
        let cfg = self.config.as_ref().unwrap();

        if self.token_embd.is_none() {
            self.token_embd = Some(QuantTensor::from_reader(
                gguf,
                &mut self.reader,
                "token_embd.weight",
            )?);
            return Ok(LoadStep::Progress {
                done_layers: 0,
                total_layers: cfg.n_layers,
                percent: 5,
            });
        }

        if self.output_norm.is_none() {
            self.output_norm = Some(load_f32_vec_reader(
                gguf,
                &mut self.reader,
                "output_norm.weight",
            )?);
            self.output_weight =
                QuantTensor::try_from_reader(gguf, &mut self.reader, "output.weight")?;
            return Ok(LoadStep::Progress {
                done_layers: 0,
                total_layers: cfg.n_layers,
                percent: 8,
            });
        }

        if self.next_layer < cfg.n_layers {
            let l = self.next_layer;
            self.layers.push(LayerWeights {
                attn_norm: load_f32_vec_reader(
                    gguf,
                    &mut self.reader,
                    &format!("blk.{l}.attn_norm.weight"),
                )?,
                wq: QuantTensor::from_reader(gguf, &mut self.reader, &format!("blk.{l}.attn_q.weight"))?,
                wk: QuantTensor::from_reader(gguf, &mut self.reader, &format!("blk.{l}.attn_k.weight"))?,
                wv: QuantTensor::from_reader(gguf, &mut self.reader, &format!("blk.{l}.attn_v.weight"))?,
                wo: QuantTensor::from_reader(
                    gguf,
                    &mut self.reader,
                    &format!("blk.{l}.attn_output.weight"),
                )?,
                bq: try_load_f32_vec_reader(gguf, &mut self.reader, &format!("blk.{l}.attn_q.bias"))?,
                bk: try_load_f32_vec_reader(gguf, &mut self.reader, &format!("blk.{l}.attn_k.bias"))?,
                bv: try_load_f32_vec_reader(gguf, &mut self.reader, &format!("blk.{l}.attn_v.bias"))?,
                ffn_norm: load_f32_vec_reader(
                    gguf,
                    &mut self.reader,
                    &format!("blk.{l}.ffn_norm.weight"),
                )?,
                w_gate: QuantTensor::from_reader(
                    gguf,
                    &mut self.reader,
                    &format!("blk.{l}.ffn_gate.weight"),
                )?,
                w_up: QuantTensor::from_reader(
                    gguf,
                    &mut self.reader,
                    &format!("blk.{l}.ffn_up.weight"),
                )?,
                w_down: QuantTensor::from_reader(
                    gguf,
                    &mut self.reader,
                    &format!("blk.{l}.ffn_down.weight"),
                )?,
            });
            self.next_layer += 1;
            let pct = 8 + ((self.next_layer * 90) / cfg.n_layers.max(1));
            return Ok(LoadStep::Progress {
                done_layers: self.next_layer,
                total_layers: cfg.n_layers,
                percent: (pct as u8).min(99),
            });
        }

        let config = self.config.take().unwrap();
        let state = RunState::new(&config);
        Ok(LoadStep::Done(Model {
            config,
            tokenizer: self.tokenizer.take().unwrap(),
            token_embd: self.token_embd.take().unwrap(),
            output_norm: self.output_norm.take().unwrap(),
            output_weight: self.output_weight.take(),
            layers: core::mem::take(&mut self.layers),
            state,
        }))
    }
}

/// Complete loaded LLM (config, tokenizer, quantized weights, KV-cache state).
pub struct Model {
    pub config: ModelConfig,
    pub tokenizer: Tokenizer,
    token_embd: QuantTensor,
    output_norm: Vec<f32>,
    output_weight: Option<QuantTensor>,
    layers: Vec<LayerWeights>,
    state: RunState,
}

impl Model {
    /// Loads a quantized GGUF model from an in-memory byte slice.
    pub fn from_gguf_bytes(file_bytes: &[u8]) -> Result<Self, Error> {
        let gguf = GgufFile::parse(file_bytes)?;
        let tokenizer = Tokenizer::from_gguf(&gguf)?;
        let config = ModelConfig::from_gguf(&gguf, tokenizer.vocab_size())?;

        let token_embd = QuantTensor::from_gguf(&gguf, file_bytes, "token_embd.weight")?;
        let output_norm = load_f32_vec(&gguf, file_bytes, "output_norm.weight")?;
        let output_weight = QuantTensor::try_from_gguf(&gguf, file_bytes, "output.weight")?;

        let mut layers = Vec::with_capacity(config.n_layers);
        for l in 0..config.n_layers {
            layers.push(LayerWeights {
                attn_norm: load_f32_vec(&gguf, file_bytes, &format!("blk.{l}.attn_norm.weight"))?,
                wq: QuantTensor::from_gguf(&gguf, file_bytes, &format!("blk.{l}.attn_q.weight"))?,
                wk: QuantTensor::from_gguf(&gguf, file_bytes, &format!("blk.{l}.attn_k.weight"))?,
                wv: QuantTensor::from_gguf(&gguf, file_bytes, &format!("blk.{l}.attn_v.weight"))?,
                wo: QuantTensor::from_gguf(
                    &gguf,
                    file_bytes,
                    &format!("blk.{l}.attn_output.weight"),
                )?,
                bq: try_load_f32_vec(&gguf, file_bytes, &format!("blk.{l}.attn_q.bias"))?,
                bk: try_load_f32_vec(&gguf, file_bytes, &format!("blk.{l}.attn_k.bias"))?,
                bv: try_load_f32_vec(&gguf, file_bytes, &format!("blk.{l}.attn_v.bias"))?,
                ffn_norm: load_f32_vec(&gguf, file_bytes, &format!("blk.{l}.ffn_norm.weight"))?,
                w_gate: QuantTensor::from_gguf(
                    &gguf,
                    file_bytes,
                    &format!("blk.{l}.ffn_gate.weight"),
                )?,
                w_up: QuantTensor::from_gguf(&gguf, file_bytes, &format!("blk.{l}.ffn_up.weight"))?,
                w_down: QuantTensor::from_gguf(
                    &gguf,
                    file_bytes,
                    &format!("blk.{l}.ffn_down.weight"),
                )?,
            });
        }

        let state = RunState::new(&config);
        Ok(Self {
            config,
            tokenizer,
            token_embd,
            output_norm,
            output_weight,
            layers,
            state,
        })
    }

    /// Streams tensors one by one from a random-access reader (`1x` peak RAM).
    pub fn from_gguf_reader<R: GgufReader + ?Sized>(
        r: &mut R,
        file_len: u64,
    ) -> Result<Self, Error> {
        let gguf = GgufFile::parse_reader(r, file_len)?;
        let tokenizer = Tokenizer::from_gguf(&gguf)?;
        let config = ModelConfig::from_gguf(&gguf, tokenizer.vocab_size())?;

        let token_embd = QuantTensor::from_reader(&gguf, r, "token_embd.weight")?;
        let output_norm = load_f32_vec_reader(&gguf, r, "output_norm.weight")?;
        let output_weight = QuantTensor::try_from_reader(&gguf, r, "output.weight")?;

        let mut layers = Vec::with_capacity(config.n_layers);
        for l in 0..config.n_layers {
            layers.push(LayerWeights {
                attn_norm: load_f32_vec_reader(&gguf, r, &format!("blk.{l}.attn_norm.weight"))?,
                wq: QuantTensor::from_reader(&gguf, r, &format!("blk.{l}.attn_q.weight"))?,
                wk: QuantTensor::from_reader(&gguf, r, &format!("blk.{l}.attn_k.weight"))?,
                wv: QuantTensor::from_reader(&gguf, r, &format!("blk.{l}.attn_v.weight"))?,
                wo: QuantTensor::from_reader(&gguf, r, &format!("blk.{l}.attn_output.weight"))?,
                bq: try_load_f32_vec_reader(&gguf, r, &format!("blk.{l}.attn_q.bias"))?,
                bk: try_load_f32_vec_reader(&gguf, r, &format!("blk.{l}.attn_k.bias"))?,
                bv: try_load_f32_vec_reader(&gguf, r, &format!("blk.{l}.attn_v.bias"))?,
                ffn_norm: load_f32_vec_reader(&gguf, r, &format!("blk.{l}.ffn_norm.weight"))?,
                w_gate: QuantTensor::from_reader(&gguf, r, &format!("blk.{l}.ffn_gate.weight"))?,
                w_up: QuantTensor::from_reader(&gguf, r, &format!("blk.{l}.ffn_up.weight"))?,
                w_down: QuantTensor::from_reader(&gguf, r, &format!("blk.{l}.ffn_down.weight"))?,
            });
        }

        let state = RunState::new(&config);
        Ok(Self {
            config,
            tokenizer,
            token_embd,
            output_norm,
            output_weight,
            layers,
            state,
        })
    }

    /// Approximate RAM footprint of loaded weights + KV cache in bytes.
    pub fn memory_bytes(&self) -> usize {
        let mut total = self.token_embd.data.len() + self.output_norm.len() * 4;
        if let Some(ow) = &self.output_weight {
            total += ow.data.len();
        }
        for l in &self.layers {
            total += l.wq.data.len()
                + l.wk.data.len()
                + l.wv.data.len()
                + l.wo.data.len()
                + l.w_gate.data.len()
                + l.w_up.data.len()
                + l.w_down.data.len()
                + (l.attn_norm.len() + l.ffn_norm.len()) * 4;
        }
        for kc in &self.state.key_cache {
            total += kc.len() * 4;
        }
        for vc in &self.state.val_cache {
            total += vc.len() * 4;
        }
        total
    }

    /// Clears the KV cache (starts a fresh conversation).
    pub fn reset_cache(&mut self) {
        self.state.cached.clear();
        self.state.reused = 0;
        for kc in &mut self.state.key_cache {
            kc.fill(0.0);
        }
        for vc in &mut self.state.val_cache {
            vc.fill(0.0);
        }
    }

    /// Runs one forward pass for `token` at sequence position `pos`, returning `logits`.
    pub fn forward(&mut self, token: u32, pos: usize) -> &[f32] {
        self.forward_inner(token, pos, true)
    }

    /// Like [`Self::forward`]; with `want_logits == false` only fills the KV cache and skips
    /// the output layer (the returned logits are then stale).
    fn forward_inner(&mut self, token: u32, pos: usize, want_logits: bool) -> &[f32] {
        let pool = self.state.pool;
        let cfg = &self.config;
        let pos = pos.min(cfg.max_seq_len - 1);
        let dim = cfg.dim;
        let kv_dim = cfg.n_kv_heads * cfg.head_dim;
        let kv_mul = cfg.n_heads / cfg.n_kv_heads;
        let head_dim = cfg.head_dim;

        // Record what the cache holds. A write past the end leaves a gap: forget it all.
        if pos <= self.state.cached.len() {
            self.state.cached.truncate(pos);
            self.state.cached.push(token);
        } else {
            self.state.cached.clear();
        }

        let tok_idx = (token as usize).min(self.token_embd.rows - 1);
        self.token_embd.decode_row(tok_idx, &mut self.state.x);

        for (l, layer) in self.layers.iter().enumerate() {
            rmsnorm(&mut self.state.xb, &self.state.x, &layer.attn_norm, cfg.rms_eps);

            layer.wq.matmul(pool, &mut self.state.q, &self.state.xb);
            layer.wk.matmul(pool, &mut self.state.k, &self.state.xb);
            layer.wv.matmul(pool, &mut self.state.v, &self.state.xb);

            if let Some(bq) = &layer.bq {
                for (q, b) in self.state.q.iter_mut().zip(bq.iter()) {
                    *q += *b;
                }
            }
            if let Some(bk) = &layer.bk {
                for (k, b) in self.state.k.iter_mut().zip(bk.iter()) {
                    *k += *b;
                }
            }
            if let Some(bv) = &layer.bv {
                for (v, b) in self.state.v.iter_mut().zip(bv.iter()) {
                    *v += *b;
                }
            }

            // RoPE rotary embeddings: Qwen2 uses split-half (i, i + head_dim/2),
            // Llama/Mistral use adjacent pairs (2i, 2i+1).
            let neox_rope = cfg.arch == "qwen2";
            apply_rope(
                &mut self.state.q,
                cfg.n_heads,
                head_dim,
                pos,
                cfg.rope_freq_base,
                neox_rope,
            );
            apply_rope(
                &mut self.state.k,
                cfg.n_kv_heads,
                head_dim,
                pos,
                cfg.rope_freq_base,
                neox_rope,
            );

            // Store K, V into KV cache
            let cache_off = pos * kv_dim;
            self.state.key_cache[l][cache_off..cache_off + kv_dim]
                .copy_from_slice(&self.state.k);
            self.state.val_cache[l][cache_off..cache_off + kv_dim]
                .copy_from_slice(&self.state.v);

            // Multi-head grouped-query attention
            let inv_sqrt_d = 1.0 / sqrtf(head_dim as f32);
            for h in 0..cfg.n_heads {
                let q_head = &self.state.q[h * head_dim..(h + 1) * head_dim];
                let kv_h = h / kv_mul;
                let att = &mut self.state.att[h * cfg.max_seq_len..h * cfg.max_seq_len + pos + 1];

                for t in 0..=pos {
                    let k_off = t * kv_dim + kv_h * head_dim;
                    let k_head = &self.state.key_cache[l][k_off..k_off + head_dim];
                    let mut score = 0.0f32;
                    for i in 0..head_dim {
                        score += q_head[i] * k_head[i];
                    }
                    att[t] = score * inv_sqrt_d;
                }

                softmax(att);

                let out_head = &mut self.state.xb[h * head_dim..(h + 1) * head_dim];
                out_head.fill(0.0);
                for t in 0..=pos {
                    let a = att[t];
                    let v_off = t * kv_dim + kv_h * head_dim;
                    let v_head = &self.state.val_cache[l][v_off..v_off + head_dim];
                    for i in 0..head_dim {
                        out_head[i] += a * v_head[i];
                    }
                }
            }

            layer.wo.matmul(pool, &mut self.state.xb2, &self.state.xb);
            for i in 0..dim {
                self.state.x[i] += self.state.xb2[i];
            }

            // SwiGLU Feed-Forward Network
            rmsnorm(&mut self.state.xb, &self.state.x, &layer.ffn_norm, cfg.rms_eps);
            layer.w_gate.matmul(pool, &mut self.state.hb, &self.state.xb);
            layer.w_up.matmul(pool, &mut self.state.hb2, &self.state.xb);
            for i in 0..cfg.hidden_dim {
                self.state.hb[i] = silu(self.state.hb[i]) * self.state.hb2[i];
            }
            layer.w_down.matmul(pool, &mut self.state.xb, &self.state.hb);
            for i in 0..dim {
                self.state.x[i] += self.state.xb[i];
            }
        }

        if want_logits {
            rmsnorm(&mut self.state.xb, &self.state.x, &self.output_norm, cfg.rms_eps);
            let lm_head = self.output_weight.as_ref().unwrap_or(&self.token_embd);
            lm_head.matmul(pool, &mut self.state.logits, &self.state.xb);
        }

        &self.state.logits
    }

    /// While [`Self::generate`] reads the prompt, `done` counts up to `total`.
    pub fn set_progress(
        &mut self,
        done: &'static core::sync::atomic::AtomicUsize,
        total: &'static core::sync::atomic::AtomicUsize,
    ) {
        self.state.progress = Some((done, total));
    }

    /// [`Self::generate`] returns early once `stop` is true (checked before every token).
    pub fn set_stop(&mut self, stop: &'static core::sync::atomic::AtomicBool) {
        self.state.stop = Some(stop);
    }

    /// True if the last [`Self::generate`] ran out of tokens before the model finished.
    pub fn limit_hit(&self) -> bool {
        self.state.limit_hit
    }

    /// Splits the large matrix products across the threads of `pool`.
    pub fn set_pool(&mut self, pool: &'static Pool) {
        self.state.pool = Some(pool);
    }

    /// Tokens held in the KV cache: the part of the context in use.
    pub fn cached_tokens(&self) -> usize {
        self.state.cached.len()
    }

    /// Prompt tokens the last [`Self::generate`] did not have to evaluate again.
    pub fn reused_tokens(&self) -> usize {
        self.state.reused
    }

    /// Generates up to `max_tokens` from `prompt`, streaming each decoded piece to `on_piece`.
    pub fn generate<F>(
        &mut self,
        prompt: &str,
        max_tokens: usize,
        sampler: &mut Sampler,
        mut on_piece: F,
    ) -> Vec<u32>
    where
        F: FnMut(&str),
    {
        // ChatML models (Qwen) take no BOS.
        let add_bos = !self.tokenizer.has_chatml();
        let prompt_tokens = self.tokenizer.encode(prompt, add_bos);
        if prompt_tokens.is_empty() {
            return Vec::new();
        }

        let mut generated = Vec::new();
        // Bytes of a UTF-8 character still incomplete.
        let mut pending: Vec<u8> = Vec::new();
        // Skip the leading tokens already in the KV cache. The last prompt token is always
        // evaluated, because its logits are needed.
        let common = self
            .state
            .cached
            .iter()
            .zip(&prompt_tokens)
            .take_while(|(a, b)| a == b)
            .count();
        let mut pos = common
            .min(prompt_tokens.len() - 1)
            .min(self.config.max_seq_len - 1);
        self.state.reused = pos;
        let first = pos;
        if let Some((done, total)) = self.state.progress {
            done.store(0, core::sync::atomic::Ordering::Release);
            total.store(
                prompt_tokens.len() - first,
                core::sync::atomic::Ordering::Release,
            );
        }
        let mut token = prompt_tokens[pos];

        let total_steps = (prompt_tokens.len() + max_tokens).min(self.config.max_seq_len);
        self.state.limit_hit = true;
        while pos < total_steps {
            if self
                .state
                .stop
                .is_some_and(|s| s.load(core::sync::atomic::Ordering::Acquire))
            {
                self.state.limit_hit = false;
                break;
            }
            let last_of_prompt = pos + 1 >= prompt_tokens.len();
            let logits = self.forward_inner(token, pos, last_of_prompt);
            let next = if pos + 1 < prompt_tokens.len() {
                prompt_tokens[pos + 1]
            } else {
                sampler.sample(logits)
            };
            pos += 1;
            if pos <= prompt_tokens.len()
                && let Some((done, _)) = self.state.progress
            {
                done.store(pos - first, core::sync::atomic::Ordering::Release);
            }

            if pos >= prompt_tokens.len() {
                if self.tokenizer.is_stop(next) {
                    self.state.limit_hit = false;
                    break;
                }
                generated.push(next);
                pending.extend_from_slice(&self.tokenizer.token_bytes(next));
                let ready = match core::str::from_utf8(&pending) {
                    Ok(_) => pending.len(),
                    // Incomplete at the end: wait for the next token.
                    Err(e) if e.error_len().is_none() => e.valid_up_to(),
                    Err(_) => pending.len(),
                };
                if ready > 0 {
                    on_piece(&alloc::string::String::from_utf8_lossy(&pending[..ready]));
                    pending.drain(..ready);
                }
            }
            token = next;
        }
        if !pending.is_empty() {
            on_piece(&alloc::string::String::from_utf8_lossy(&pending));
        }
        generated
    }
}

/// Token sampler (`argmax` when `temperature == 0.0`, otherwise `top-k` / `top-p`).
#[derive(Clone, Debug)]
pub struct Sampler {
    pub temperature: f32,
    pub top_k: usize,
    pub top_p: f32,
    rng_state: u64,
}

impl Sampler {
    pub fn greedy() -> Self {
        Self {
            temperature: 0.0,
            top_k: 1,
            top_p: 1.0,
            rng_state: 0x9e37_79b9_7f4a_7c15,
        }
    }

    pub fn new(temperature: f32, top_k: usize, top_p: f32, seed: u64) -> Self {
        Self {
            temperature,
            top_k: top_k.max(1),
            top_p: top_p.clamp(0.0, 1.0),
            rng_state: if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed },
        }
    }

    fn next_f32(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        ((x >> 40) as f32) / ((1u32 << 24) as f32)
    }

    pub fn sample(&mut self, logits: &[f32]) -> u32 {
        if self.temperature <= 0.0 || logits.len() <= 1 {
            return argmax(logits);
        }

        let mut probs: Vec<(u32, f32)> = logits
            .iter()
            .enumerate()
            .map(|(i, &v)| (i as u32, v / self.temperature))
            .collect();

        // Keep top-k candidates
        probs.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        probs.truncate(self.top_k.min(probs.len()));

        let max_l = probs[0].1;
        let mut sum = 0.0f32;
        for (_, p) in probs.iter_mut() {
            *p = crate::math::expf(*p - max_l);
            sum += *p;
        }
        let inv = 1.0 / sum;
        for (_, p) in probs.iter_mut() {
            *p *= inv;
        }

        // Top-p (nucleus) cutoff
        let mut cum = 0.0f32;
        let mut cutoff = probs.len();
        for (idx, &(_, p)) in probs.iter().enumerate() {
            cum += p;
            if cum >= self.top_p {
                cutoff = idx + 1;
                break;
            }
        }
        let slice = &probs[..cutoff];
        let total_p: f32 = slice.iter().map(|x| x.1).sum();
        let r = self.next_f32() * total_p;
        let mut acc = 0.0f32;
        for &(id, p) in slice {
            acc += p;
            if acc >= r {
                return id;
            }
        }
        slice[0].0
    }
}

pub fn argmax(logits: &[f32]) -> u32 {
    let mut best_i = 0usize;
    let mut best_v = f32::NEG_INFINITY;
    for (i, &v) in logits.iter().enumerate() {
        if v > best_v {
            best_v = v;
            best_i = i;
        }
    }
    best_i as u32
}

fn apply_rope(
    vecs: &mut [f32],
    n_heads: usize,
    head_dim: usize,
    pos: usize,
    freq_base: f32,
    neox: bool,
) {
    let half = head_dim / 2;
    for h in 0..n_heads {
        let head = &mut vecs[h * head_dim..(h + 1) * head_dim];
        if neox {
            for i in 0..half {
                let freq = 1.0 / powf(freq_base, ((2 * i) as f32) / (head_dim as f32));
                let val = (pos as f32) * freq;
                let fcr = cosf(val);
                let fci = sinf(val);
                let v0 = head[i];
                let v1 = head[i + half];
                head[i] = v0 * fcr - v1 * fci;
                head[i + half] = v0 * fci + v1 * fcr;
            }
        } else {
            for i in (0..head_dim).step_by(2) {
                let freq = 1.0 / powf(freq_base, (i as f32) / (head_dim as f32));
                let val = (pos as f32) * freq;
                let fcr = cosf(val);
                let fci = sinf(val);
                let v0 = head[i];
                let v1 = head[i + 1];
                head[i] = v0 * fcr - v1 * fci;
                head[i + 1] = v0 * fci + v1 * fcr;
            }
        }
    }
}

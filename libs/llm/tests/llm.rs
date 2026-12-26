// Dec. 208 imports
use maxos_llm::{Tokenizer};
use maxos_llm::gguf::{Error, GgufFile};
use maxos_llm::math::{cosf, dot_f32, expf, f16_to_f32, powf, rmsnorm, sinf, softmax, sqrtf};
use maxos_llm::quant::{
    BLOCK_Q4_0_BYTES, BLOCK_Q4_K_BYTES, BLOCK_Q6_K_BYTES, BLOCK_Q8_0_BYTES, GgmlType, QK_K,
    dequantize_row_q4_0, dequantize_row_q4_k, dequantize_row_q6_k, dequantize_row_q8_0,
    vec_dot_q4_0_f32, vec_dot_q4_k_f32, vec_dot_q6_k_f32, vec_dot_q8_0_f32,
};
use maxos_llm::{Model, Sampler};

fn push_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn push_kv_u32(buf: &mut Vec<u8>, k: &str, v: u32) {
    push_str(buf, k);
    buf.extend_from_slice(&4u32.to_le_bytes()); // U32
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_kv_f32(buf: &mut Vec<u8>, k: &str, v: f32) {
    push_str(buf, k);
    buf.extend_from_slice(&6u32.to_le_bytes()); // F32
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_kv_str(buf: &mut Vec<u8>, k: &str, v: &str) {
    push_str(buf, k);
    buf.extend_from_slice(&8u32.to_le_bytes()); // STRING
    push_str(buf, v);
}

fn push_kv_str_array(buf: &mut Vec<u8>, k: &str, items: &[&str]) {
    push_str(buf, k);
    buf.extend_from_slice(&9u32.to_le_bytes()); // ARRAY
    buf.extend_from_slice(&8u32.to_le_bytes()); // elem type = STRING
    buf.extend_from_slice(&(items.len() as u64).to_le_bytes());
    for s in items {
        push_str(buf, s);
    }
}

fn push_kv_f32_array(buf: &mut Vec<u8>, k: &str, items: &[f32]) {
    push_str(buf, k);
    buf.extend_from_slice(&9u32.to_le_bytes()); // ARRAY
    buf.extend_from_slice(&6u32.to_le_bytes()); // elem type = F32
    buf.extend_from_slice(&(items.len() as u64).to_le_bytes());
    for &x in items {
        buf.extend_from_slice(&x.to_le_bytes());
    }
}

fn f32_to_f16_bits(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    let mant = (b & 0x007f_ffff) >> 13;
    if exp <= 0 {
        sign
    } else if exp >= 31 {
        sign | 0x7c00
    } else {
        sign | ((exp as u16) << 10) | (mant as u16)
    }
}

fn make_q8_0_row(cols: usize, val: i8, scale: f32) -> Vec<u8> {
    let nb = cols / 32;
    let mut out = Vec::with_capacity(nb * BLOCK_Q8_0_BYTES);
    let d = f32_to_f16_bits(scale).to_le_bytes();
    for _ in 0..nb {
        out.extend_from_slice(&d);
        for _ in 0..32 {
            out.push(val as u8);
        }
    }
    out
}

fn make_q4_0_row(cols: usize, nibble: u8, scale: f32) -> Vec<u8> {
    let nb = cols / 32;
    let mut out = Vec::with_capacity(nb * BLOCK_Q4_0_BYTES);
    let d = f32_to_f16_bits(scale).to_le_bytes();
    let byte = (nibble & 0x0f) | ((nibble & 0x0f) << 4);
    for _ in 0..nb {
        out.extend_from_slice(&d);
        for _ in 0..16 {
            out.push(byte);
        }
    }
    out
}

#[test]
fn math_no_std_accuracy() {
    assert!((sqrtf(9.0) - 3.0).abs() < 1e-6);
    assert!((sqrtf(2.0) - std::f32::consts::SQRT_2).abs() < 1e-6);
    assert!((expf(0.0) - 1.0).abs() < 1e-6);
    assert!((expf(1.0) - std::f32::consts::E).abs() < 1e-5);
    assert!((expf(-2.5) - (-2.5f32).exp()).abs() < 1e-5);
    assert!((powf(10000.0, 0.5) - 100.0).abs() < 1e-3);
    for deg in [-360, -90, -30, 0, 45, 90, 180, 720] {
        let r = (deg as f32).to_radians();
        assert!((sinf(r) - r.sin()).abs() < 1e-5, "sin({deg})");
        assert!((cosf(r) - r.cos()).abs() < 1e-5, "cos({deg})");
    }
    assert!((f16_to_f32(0x3c00) - 1.0).abs() < 1e-6);
    assert!((f16_to_f32(0xc000) - (-2.0)).abs() < 1e-6);

    let a = [1.0f32, 2.0, 3.0, 4.0, 5.0];
    let b = [2.0f32, -1.0, 0.5, 4.0, 1.0];
    assert!((dot_f32(&a, &b) - 22.5).abs() < 1e-5);

    let mut sm = [1.0f32, 2.0, 3.0];
    softmax(&mut sm);
    let sum: f32 = sm.iter().sum();
    assert!((sum - 1.0).abs() < 1e-5);

    let mut norm_out = [0.0f32; 4];
    rmsnorm(&mut norm_out, &[1.0, 1.0, 1.0, 1.0], &[2.0; 4], 1e-5);
    assert!((norm_out[0] - 2.0).abs() < 1e-4);
}

#[test]
fn quant_q8_0_and_q4_0_vec_dot() {
    let q8 = make_q8_0_row(32, 4, 0.5); // each element = 2.0
    let mut deq8 = [0.0f32; 32];
    dequantize_row_q8_0(&q8, &mut deq8);
    assert!((deq8[0] - 2.0).abs() < 1e-3);
    let x = [1.5f32; 32];
    assert!((vec_dot_q8_0_f32(&q8, &x) - 96.0).abs() < 1e-2);

    let q4 = make_q4_0_row(32, 10, 0.25); // (10 - 8) * 0.25 = 0.5
    let mut deq4 = [0.0f32; 32];
    dequantize_row_q4_0(&q4, &mut deq4);
    assert!((deq4[0] - 0.5).abs() < 1e-3);
    assert!((deq4[31] - 0.5).abs() < 1e-3);
    assert!((vec_dot_q4_0_f32(&q4, &x) - 24.0).abs() < 1e-2);
}

#[test]
fn q6_k_vec_dot_random_blocks() {
    let mut seed = 0x1234_5678u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed >> 8) as u8
    };
    let mut row: Vec<u8> = (0..4 * 210).map(|_| rnd()).collect();
    for blk in row.chunks_mut(210) {
        blk[208..210].copy_from_slice(&0x2000u16.to_le_bytes()); // finite f16 scale
    }
    let x: Vec<f32> = (0..4 * 256).map(|_| (f32::from(rnd()) - 128.0) / 64.0).collect();

    let mut w = vec![0.0f32; x.len()];
    maxos_llm::quant::dequantize_row_q6_k(&row, &mut w);
    let want: f64 = w.iter().zip(&x).map(|(a, b)| f64::from(*a) * f64::from(*b)).sum();
    let got = f64::from(maxos_llm::quant::vec_dot_q6_k_f32(&row, &x));
    assert!((got - want).abs() < 1e-3 * want.abs().max(1.0), "{got} != {want}");
}

#[test]
fn quant_q4_k_and_q6_k_vec_dot_match_dequant() {
    let mut x = [0.0f32; QK_K];
    for (i, xi) in x.iter_mut().enumerate() {
        *xi = ((i as f32) - 128.0) * 0.05;
    }

    // Q4_K block: d = 0.5, dmin = 0.25, scales/qs patterned
    let mut q4k = [0u8; BLOCK_Q4_K_BYTES];
    q4k[0..2].copy_from_slice(&f32_to_f16_bits(0.5).to_le_bytes());
    q4k[2..4].copy_from_slice(&f32_to_f16_bits(0.25).to_le_bytes());
    for (i, s) in q4k[4..16].iter_mut().enumerate() {
        *s = ((i * 7 + 3) & 0x3f) as u8;
    }
    for (i, q) in q4k[16..144].iter_mut().enumerate() {
        *q = (((i * 3 + 1) & 0x0f) | (((i * 5 + 2) & 0x0f) << 4)) as u8;
    }
    let mut deq4k = [0.0f32; QK_K];
    dequantize_row_q4_k(&q4k, &mut deq4k);
    let ref4k = dot_f32(&deq4k, &x);
    let fused4k = vec_dot_q4_k_f32(&q4k, &x);
    assert!((ref4k - fused4k).abs() < 1e-2, "q4k: {ref4k} vs {fused4k}");

    // Q6_K block: d = 0.5, scales = 1..16, ql/qh patterned
    let mut q6k = [0u8; BLOCK_Q6_K_BYTES];
    for (i, q) in q6k[0..128].iter_mut().enumerate() {
        *q = ((i * 11 + 5) & 0xff) as u8;
    }
    for (i, q) in q6k[128..192].iter_mut().enumerate() {
        *q = ((i * 13 + 7) & 0xff) as u8;
    }
    for (i, s) in q6k[192..208].iter_mut().enumerate() {
        *s = ((i as i8) - 8) as u8;
    }
    q6k[208..210].copy_from_slice(&f32_to_f16_bits(0.5).to_le_bytes());
    let mut deq6k = [0.0f32; QK_K];
    dequantize_row_q6_k(&q6k, &mut deq6k);
    let ref6k = dot_f32(&deq6k, &x);
    let fused6k = vec_dot_q6_k_f32(&q6k, &x);
    assert!((ref6k - fused6k).abs() < 1e-2, "q6k: {ref6k} vs {fused6k}");
}

#[test]
fn gguf_rejects_corrupt_inputs() {
    assert_eq!(GgufFile::parse(b"").unwrap_err(), Error::Truncated);
    assert_eq!(GgufFile::parse(b"NOPE1234").unwrap_err(), Error::BadMagic);
    let mut bad_ver = Vec::from(*b"GGUF");
    bad_ver.extend_from_slice(&99u32.to_le_bytes());
    assert_eq!(
        GgufFile::parse(&bad_ver).unwrap_err(),
        Error::UnsupportedVersion(99)
    );
}

/// Builds a valid minimal 1-layer Llama GGUF v3 model in memory (`dim=32`, `Q4_0`/`Q8_0`/`F32`).
fn build_tiny_llama_gguf() -> Vec<u8> {
    let vocab = ["<unk>", "<s>", "</s>", "\u{2581}hi", "\u{2581}max", "os"];
    let scores = [0.0f32, 0.0, 0.0, 1.0, 2.0, 3.0];

    let dim = 32usize;
    let hidden_dim = 64usize;
    let n_heads = 4usize;
    let n_kv_heads = 2usize;
    let kv_dim = (dim / n_heads) * n_kv_heads; // 16

    struct TensorDef {
        name: &'static str,
        dims: Vec<u64>,
        ty: GgmlType,
        bytes: Vec<u8>,
    }

    let mut defs: Vec<TensorDef> = Vec::new();
    let f32_ones = |n: usize| -> Vec<u8> {
        let mut v = Vec::with_capacity(n * 4);
        for _ in 0..n {
            v.extend_from_slice(&1.0f32.to_le_bytes());
        }
        v
    };
    let q4_mat = |rows: usize, cols: usize, nibble: u8, scale: f32| -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..rows {
            v.extend_from_slice(&make_q4_0_row(cols, nibble, scale));
        }
        v
    };
    let q8_mat = |rows: usize, cols: usize, val: i8, scale: f32| -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..rows {
            v.extend_from_slice(&make_q8_0_row(cols, val, scale));
        }
        v
    };

    defs.push(TensorDef {
        name: "token_embd.weight",
        dims: vec![dim as u64, vocab.len() as u64],
        ty: GgmlType::Q8_0,
        bytes: q8_mat(vocab.len(), dim, 2, 0.1),
    });
    defs.push(TensorDef {
        name: "output_norm.weight",
        dims: vec![dim as u64],
        ty: GgmlType::F32,
        bytes: f32_ones(dim),
    });
    defs.push(TensorDef {
        name: "output.weight",
        dims: vec![dim as u64, vocab.len() as u64],
        ty: GgmlType::Q4_0,
        bytes: q4_mat(vocab.len(), dim, 9, 0.05),
    });
    defs.push(TensorDef {
        name: "blk.0.attn_norm.weight",
        dims: vec![dim as u64],
        ty: GgmlType::F32,
        bytes: f32_ones(dim),
    });
    defs.push(TensorDef {
        name: "blk.0.attn_q.weight",
        dims: vec![dim as u64, dim as u64],
        ty: GgmlType::Q4_0,
        bytes: q4_mat(dim, dim, 9, 0.02),
    });
    defs.push(TensorDef {
        name: "blk.0.attn_k.weight",
        dims: vec![dim as u64, kv_dim as u64],
        ty: GgmlType::Q4_0,
        bytes: q4_mat(kv_dim, dim, 9, 0.02),
    });
    defs.push(TensorDef {
        name: "blk.0.attn_v.weight",
        dims: vec![dim as u64, kv_dim as u64],
        ty: GgmlType::Q4_0,
        bytes: q4_mat(kv_dim, dim, 9, 0.02),
    });
    defs.push(TensorDef {
        name: "blk.0.attn_output.weight",
        dims: vec![dim as u64, dim as u64],
        ty: GgmlType::Q4_0,
        bytes: q4_mat(dim, dim, 9, 0.02),
    });
    defs.push(TensorDef {
        name: "blk.0.ffn_norm.weight",
        dims: vec![dim as u64],
        ty: GgmlType::F32,
        bytes: f32_ones(dim),
    });
    defs.push(TensorDef {
        name: "blk.0.ffn_gate.weight",
        dims: vec![dim as u64, hidden_dim as u64],
        ty: GgmlType::Q4_0,
        bytes: q4_mat(hidden_dim, dim, 9, 0.02),
    });
    defs.push(TensorDef {
        name: "blk.0.ffn_up.weight",
        dims: vec![dim as u64, hidden_dim as u64],
        ty: GgmlType::Q4_0,
        bytes: q4_mat(hidden_dim, dim, 9, 0.02),
    });
    defs.push(TensorDef {
        name: "blk.0.ffn_down.weight",
        dims: vec![hidden_dim as u64, dim as u64],
        ty: GgmlType::Q4_0,
        bytes: q4_mat(dim, hidden_dim, 9, 0.02),
    });

    let mut out = Vec::new();
    out.extend_from_slice(b"GGUF");
    out.extend_from_slice(&3u32.to_le_bytes()); // v3
    out.extend_from_slice(&(defs.len() as u64).to_le_bytes());
    out.extend_from_slice(&12u64.to_le_bytes()); // 12 metadata KVs

    push_kv_str(&mut out, "general.architecture", "llama");
    push_kv_u32(&mut out, "llama.embedding_length", dim as u32);
    push_kv_u32(&mut out, "llama.feed_forward_length", hidden_dim as u32);
    push_kv_u32(&mut out, "llama.block_count", 1);
    push_kv_u32(&mut out, "llama.attention.head_count", n_heads as u32);
    push_kv_u32(&mut out, "llama.attention.head_count_kv", n_kv_heads as u32);
    push_kv_u32(&mut out, "llama.context_length", 32);
    push_kv_f32(&mut out, "llama.attention.layer_norm_rms_epsilon", 1e-5);
    push_kv_u32(&mut out, "tokenizer.ggml.bos_token_id", 1);
    push_kv_u32(&mut out, "tokenizer.ggml.eos_token_id", 2);
    push_kv_str_array(&mut out, "tokenizer.ggml.tokens", &vocab);
    push_kv_f32_array(&mut out, "tokenizer.ggml.scores", &scores);

    let mut rel_offset = 0u64;
    for d in &defs {
        push_str(&mut out, d.name);
        out.extend_from_slice(&(d.dims.len() as u32).to_le_bytes());
        for &dim_v in &d.dims {
            out.extend_from_slice(&dim_v.to_le_bytes());
        }
        out.extend_from_slice(&(d.ty as u32).to_le_bytes());
        out.extend_from_slice(&rel_offset.to_le_bytes());
        let len = d.bytes.len() as u64;
        let padded = (len + 31) & !31;
        rel_offset += padded;
    }

    while out.len() % 32 != 0 {
        out.push(0);
    }
    for d in &defs {
        out.extend_from_slice(&d.bytes);
        while out.len() % 32 != 0 {
            out.push(0);
        }
    }
    out
}

#[test]
fn qwen_tokenizer_specials_and_utf8_bytes() {
    let mut out = Vec::new();
    out.extend_from_slice(b"GGUF");
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes()); // tensors
    out.extend_from_slice(&2u64.to_le_bytes()); // metadata
    let vocab = ["<|im_start|>", "bos", "eos", "<|im_end|>", "\u{c3}", "\u{b1}", "a", "\u{120}"];
    push_kv_str_array(&mut out, "tokenizer.ggml.tokens", &vocab);
    push_kv_str_array(&mut out, "tokenizer.ggml.merges", &["x y"]);
    let t = Tokenizer::from_gguf(&GgufFile::parse(&out).expect("gguf")).expect("tokenizer");

    assert!(t.has_chatml());
    assert!(t.is_stop(3));
    let ids = t.encode("<|im_start|> a\u{f1}<|im_end|>", false);
    assert_eq!(ids, [0, 7, 6, 4, 5, 3]);
    assert_eq!(t.decode(&ids[1..5]), " a\u{f1}");
}

struct Yield;

impl maxos_llm::par::Waiter for Yield {
    fn wait(&self, _: &std::sync::atomic::AtomicU32, _: u32) {
        std::thread::yield_now();
    }
    fn wake_all(&self, _: &std::sync::atomic::AtomicU32) {}
}

static POOL: maxos_llm::par::Pool = maxos_llm::par::Pool::new(&Yield);

#[test]
fn pooled_matmul_gives_the_same_logits() {
    for _ in 0..3 {
        POOL.add_worker();
        std::thread::spawn(|| POOL.worker());
    }
    POOL.set_min_work(0);
    let bytes = build_tiny_llama_gguf();
    let mut one = Model::from_gguf_bytes(&bytes).expect("gguf");
    let mut many = Model::from_gguf_bytes(&bytes).expect("gguf");
    many.set_pool(&POOL);
    for (pos, token) in [1u32, 3, 4, 5].into_iter().enumerate() {
        let want = one.forward(token, pos).to_vec();
        assert_eq!(many.forward(token, pos), want.as_slice());
    }
}

#[test]
fn kv_cache_reuse_matches_a_fresh_run() {
    let mut bytes = build_tiny_llama_gguf();
    // Turn "<s>" into the space marker (same length) to get prompts of several tokens.
    let at = bytes.windows(3).position(|w| w == b"<s>").expect("token");
    bytes[at..at + 3].copy_from_slice("\u{2581}".as_bytes());
    let run = |m: &mut Model, prompt: &str| {
        m.generate(prompt, 4, &mut Sampler::greedy(), |_| {})
    };
    let mut reused = Model::from_gguf_bytes(&bytes).expect("gguf");
    run(&mut reused, "x");

    for prompt in ["x", " ", "   ", "x"] {
        let mut fresh = Model::from_gguf_bytes(&bytes).expect("gguf");
        assert_eq!(run(&mut reused, prompt), run(&mut fresh, prompt), "{prompt:?}");
        assert!(reused.reused_tokens() > 0, "{prompt:?}");
        assert_eq!(fresh.reused_tokens(), 0);
    }
}

#[test]
fn tiny_llama_gguf_forward_and_generate() {
    let gguf_bytes = build_tiny_llama_gguf();
    let mut model = Model::from_gguf_bytes(&gguf_bytes).expect("valid tiny GGUF");

    assert_eq!(model.config.dim, 32);
    assert_eq!(model.config.n_layers, 1);
    assert_eq!(model.config.n_heads, 4);
    assert_eq!(model.config.n_kv_heads, 2);
    assert!(model.memory_bytes() > 0);

    let tokens = model.tokenizer.encode("hi", true);
    assert_eq!(tokens[0], model.tokenizer.bos_id);

    let logits = model.forward(1, 0);
    assert_eq!(logits.len(), 6);
    assert!(logits.iter().all(|v| v.is_finite()));

    let mut sampler = Sampler::greedy();
    let mut text_out = String::new();
    let generated = model.generate("hi", 4, &mut sampler, |piece| text_out.push_str(piece));
    assert!(!generated.is_empty());
    assert!(!text_out.is_empty());
}

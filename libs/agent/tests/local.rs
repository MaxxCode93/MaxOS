use maxos_agent::Role;
use maxos_agent::local::LocalEngine;

fn push_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn push_kv_u32(buf: &mut Vec<u8>, k: &str, v: u32) {
    push_str(buf, k);
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_kv_f32(buf: &mut Vec<u8>, k: &str, v: f32) {
    push_str(buf, k);
    buf.extend_from_slice(&6u32.to_le_bytes());
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_kv_str(buf: &mut Vec<u8>, k: &str, v: &str) {
    push_str(buf, k);
    buf.extend_from_slice(&8u32.to_le_bytes());
    push_str(buf, v);
}

fn push_kv_str_array(buf: &mut Vec<u8>, k: &str, items: &[&str]) {
    push_str(buf, k);
    buf.extend_from_slice(&9u32.to_le_bytes());
    buf.extend_from_slice(&8u32.to_le_bytes());
    buf.extend_from_slice(&(items.len() as u64).to_le_bytes());
    for s in items {
        push_str(buf, s);
    }
}

fn make_q8_0_row(cols: usize, val: i8, scale: f32) -> Vec<u8> {
    let mut out = Vec::new();
    let d = ((scale.to_bits() >> 16) & 0x8000) as u16 | 0x3800; // ~0.5
    for _ in 0..(cols / 32) {
        out.extend_from_slice(&d.to_le_bytes());
        out.extend(core::iter::repeat_n(val as u8, 32));
    }
    out
}

fn build_minimal_gguf() -> Vec<u8> {
    let vocab = ["<unk>", "<s>", "</s>", "\u{2581}hello", "\u{2581}world"];
    let dim = 32usize;
    let hidden_dim = 64usize;
    let n_heads = 4usize;
    let n_kv_heads = 2usize;
    let kv_dim = 16usize;

    let f32_ones = |n: usize| -> Vec<u8> {
        let mut v = Vec::with_capacity(n * 4);
        for _ in 0..n {
            v.extend_from_slice(&1.0f32.to_le_bytes());
        }
        v
    };
    let q8_mat = |rows: usize, cols: usize| -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..rows {
            v.extend_from_slice(&make_q8_0_row(cols, 1, 0.5));
        }
        v
    };

    let defs: Vec<(&str, Vec<u64>, u32, Vec<u8>)> = vec![
        ("token_embd.weight", vec![dim as u64, vocab.len() as u64], 8, q8_mat(vocab.len(), dim)),
        ("output_norm.weight", vec![dim as u64], 0, f32_ones(dim)),
        ("blk.0.attn_norm.weight", vec![dim as u64], 0, f32_ones(dim)),
        ("blk.0.attn_q.weight", vec![dim as u64, dim as u64], 8, q8_mat(dim, dim)),
        ("blk.0.attn_k.weight", vec![dim as u64, kv_dim as u64], 8, q8_mat(kv_dim, dim)),
        ("blk.0.attn_v.weight", vec![dim as u64, kv_dim as u64], 8, q8_mat(kv_dim, dim)),
        ("blk.0.attn_output.weight", vec![dim as u64, dim as u64], 8, q8_mat(dim, dim)),
        ("blk.0.ffn_norm.weight", vec![dim as u64], 0, f32_ones(dim)),
        ("blk.0.ffn_gate.weight", vec![dim as u64, hidden_dim as u64], 8, q8_mat(hidden_dim, dim)),
        ("blk.0.ffn_up.weight", vec![dim as u64, hidden_dim as u64], 8, q8_mat(hidden_dim, dim)),
        ("blk.0.ffn_down.weight", vec![hidden_dim as u64, dim as u64], 8, q8_mat(dim, hidden_dim)),
    ];

    let mut out = Vec::new();
    out.extend_from_slice(b"GGUF");
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&(defs.len() as u64).to_le_bytes());
    out.extend_from_slice(&11u64.to_le_bytes());

    push_kv_str(&mut out, "general.architecture", "llama");
    push_kv_u32(&mut out, "llama.embedding_length", dim as u32);
    push_kv_u32(&mut out, "llama.feed_forward_length", hidden_dim as u32);
    push_kv_u32(&mut out, "llama.block_count", 1);
    push_kv_u32(&mut out, "llama.attention.head_count", n_heads as u32);
    push_kv_u32(&mut out, "llama.attention.head_count_kv", n_kv_heads as u32);
    push_kv_u32(&mut out, "llama.context_length", 64);
    push_kv_f32(&mut out, "llama.attention.layer_norm_rms_epsilon", 1e-5);
    push_kv_u32(&mut out, "tokenizer.ggml.bos_token_id", 1);
    push_kv_u32(&mut out, "tokenizer.ggml.eos_token_id", 2);
    push_kv_str_array(&mut out, "tokenizer.ggml.tokens", &vocab);

    let mut rel = 0u64;
    for (name, dims, ty, bytes) in &defs {
        push_str(&mut out, name);
        out.extend_from_slice(&(dims.len() as u32).to_le_bytes());
        for &d in dims {
            out.extend_from_slice(&d.to_le_bytes());
        }
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&rel.to_le_bytes());
        rel += (bytes.len() as u64 + 31) & !31;
    }
    while out.len() % 32 != 0 {
        out.push(0);
    }
    for (_, _, _, bytes) in &defs {
        out.extend_from_slice(bytes);
        while out.len() % 32 != 0 {
            out.push(0);
        }
    }
    out
}

#[test]
fn local_engine_formats_and_generates() {
    let bytes = build_minimal_gguf();
    let mut engine = LocalEngine::from_gguf_bytes(&bytes).expect("valid gguf");
    assert!(engine.summary().contains("llama"));

    let history = vec![
        (Role::User, String::from("hello")),
        (Role::Assistant, String::from("world")),
    ];
    let formatted = LocalEngine::format_prompt(&history, "hello");
    assert!(formatted.contains("User: hello\nAssistant: world\nUser: hello\nAssistant:"));

    let mut streamed = String::new();
    let reply = engine.chat_turn(&history, "hello", 3, |p| streamed.push_str(p));
    assert_eq!(reply, streamed);
    assert!(!reply.is_empty());
}

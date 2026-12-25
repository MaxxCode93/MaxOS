//! GGML tensor data types, dequantization, and fused dot products (`Q8_0`, `Q4_0`, `F16`, `F32`).

use crate::math::{dot_f32, f16_to_f32};

pub const QK8_0: usize = 32;
pub const BLOCK_Q8_0_BYTES: usize = 2 + QK8_0; // 34 bytes: f16 scale + 32 x i8

pub const QK4_0: usize = 32;
pub const BLOCK_Q4_0_BYTES: usize = 2 + QK4_0 / 2; // 18 bytes: f16 scale + 16 x u8

/// GGML tensor element encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum GgmlType {
    F32 = 0,
    F16 = 1,
    Q4_0 = 2,
    Q4_1 = 3,
    Q5_0 = 6,
    Q5_1 = 7,
    Q8_0 = 8,
    Q8_1 = 9,
    Q2K = 10,
    Q3K = 11,
    Q4K = 12,
    Q5K = 13,
    Q6K = 14,
    Q8K = 15,
    BF16 = 30,
}

impl GgmlType {
    pub fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::F32),
            1 => Some(Self::F16),
            2 => Some(Self::Q4_0),
            3 => Some(Self::Q4_1),
            6 => Some(Self::Q5_0),
            7 => Some(Self::Q5_1),
            8 => Some(Self::Q8_0),
            9 => Some(Self::Q8_1),
            10 => Some(Self::Q2K),
            11 => Some(Self::Q3K),
            12 => Some(Self::Q4K),
            13 => Some(Self::Q5K),
            14 => Some(Self::Q6K),
            15 => Some(Self::Q8K),
            30 => Some(Self::BF16),
            _ => None,
        }
    }

    /// Number of elements per quantization block.
    pub const fn block_size(self) -> usize {
        match self {
            Self::F32 | Self::F16 | Self::BF16 => 1,
            Self::Q4_0 | Self::Q4_1 | Self::Q5_0 | Self::Q5_1 | Self::Q8_0 | Self::Q8_1 => 32,
            Self::Q2K | Self::Q3K | Self::Q4K | Self::Q5K | Self::Q6K | Self::Q8K => 256,
        }
    }

    /// Size in bytes of one quantization block.
    pub const fn type_size(self) -> usize {
        match self {
            Self::F32 => 4,
            Self::F16 | Self::BF16 => 2,
            Self::Q4_0 => BLOCK_Q4_0_BYTES,
            Self::Q4_1 => 20,
            Self::Q5_0 => 22,
            Self::Q5_1 => 24,
            Self::Q8_0 => BLOCK_Q8_0_BYTES,
            Self::Q8_1 => 36,
            Self::Q2K => 84,
            Self::Q3K => 110,
            Self::Q4K => 144,
            Self::Q5K => 176,
            Self::Q6K => 210,
            Self::Q8K => 292,
        }
    }

    /// Total byte size for `n_elements` (must be a multiple of `block_size()`).
    pub fn row_bytes(self, n_elements: usize) -> Option<usize> {
        let bs = self.block_size();
        if !n_elements.is_multiple_of(bs) {
            return None;
        }
        (n_elements / bs).checked_mul(self.type_size())
    }
}

/// Converts a `BF16` bit pattern to `f32`.
#[inline]
pub fn bf16_to_f32(b: u16) -> f32 {
    f32::from_bits((b as u32) << 16)
}

/// Dequantizes a `Q8_0` row (`n` elements, multiple of 32) into `out`.
pub fn dequantize_row_q8_0(src: &[u8], out: &mut [f32]) {
    let nb = out.len() / QK8_0;
    debug_assert_eq!(src.len(), nb * BLOCK_Q8_0_BYTES);
    for b in 0..nb {
        let blk = &src[b * BLOCK_Q8_0_BYTES..];
        let d = f16_to_f32(u16::from_le_bytes([blk[0], blk[1]]));
        let dst = &mut out[b * QK8_0..(b + 1) * QK8_0];
        for i in 0..QK8_0 {
            dst[i] = (blk[2 + i] as i8 as f32) * d;
        }
    }
}

/// Dequantizes a `Q4_0` row (`n` elements, multiple of 32) into `out`.
///
/// GGML `Q4_0` layout: low nibbles `[0..16]` map to elements `0..16`,
/// high nibbles `[0..16]` map to elements `16..32`, each offset by `-8`.
pub fn dequantize_row_q4_0(src: &[u8], out: &mut [f32]) {
    let nb = out.len() / QK4_0;
    debug_assert_eq!(src.len(), nb * BLOCK_Q4_0_BYTES);
    for b in 0..nb {
        let blk = &src[b * BLOCK_Q4_0_BYTES..];
        let d = f16_to_f32(u16::from_le_bytes([blk[0], blk[1]]));
        let dst = &mut out[b * QK4_0..(b + 1) * QK4_0];
        for i in 0..16 {
            let byte = blk[2 + i];
            let q0 = ((byte & 0x0f) as i32) - 8;
            let q1 = ((byte >> 4) as i32) - 8;
            dst[i] = (q0 as f32) * d;
            dst[i + 16] = (q1 as f32) * d;
        }
    }
}

/// Fused dot product between a `Q8_0` quantized row and an `f32` vector.
#[inline]
pub fn vec_dot_q8_0_f32(q_row: &[u8], x: &[f32]) -> f32 {
    let nb = x.len() / QK8_0;
    let mut total = 0.0f32;
    for b in 0..nb {
        let blk = &q_row[b * BLOCK_Q8_0_BYTES..];
        let d = f16_to_f32(u16::from_le_bytes([blk[0], blk[1]]));
        let xb = &x[b * QK8_0..(b + 1) * QK8_0];
        let mut sum = 0.0f32;
        for i in 0..QK8_0 {
            sum += (blk[2 + i] as i8 as f32) * xb[i];
        }
        total += d * sum;
    }
    total
}

/// Fused dot product between a `Q4_0` quantized row and an `f32` vector.
#[inline]
pub fn vec_dot_q4_0_f32(q_row: &[u8], x: &[f32]) -> f32 {
    let nb = x.len() / QK4_0;
    let mut total = 0.0f32;
    for b in 0..nb {
        let blk = &q_row[b * BLOCK_Q4_0_BYTES..];
        let d = f16_to_f32(u16::from_le_bytes([blk[0], blk[1]]));
        let xb = &x[b * QK4_0..(b + 1) * QK4_0];
        let mut sum = 0.0f32;
        for i in 0..16 {
            let byte = blk[2 + i];
            let q0 = ((byte & 0x0f) as i32) - 8;
            let q1 = ((byte >> 4) as i32) - 8;
            sum += (q0 as f32) * xb[i] + (q1 as f32) * xb[i + 16];
        }
        total += d * sum;
    }
    total
}

/// Fused dot product between an `F16` row (`n * 2` bytes) and an `f32` vector.
#[inline]
pub fn vec_dot_f16_f32(f16_row: &[u8], x: &[f32]) -> f32 {
    let mut sum = 0.0f32;
    for (i, &xi) in x.iter().enumerate() {
        let h = u16::from_le_bytes([f16_row[2 * i], f16_row[2 * i + 1]]);
        sum += f16_to_f32(h) * xi;
    }
    sum
}

/// Fused dot product between an `F32` row (`n * 4` bytes, possibly unaligned) and `x`.
#[inline]
pub fn vec_dot_f32_bytes(f32_row: &[u8], x: &[f32]) -> f32 {
    // Fast path when aligned to 4 bytes
    if (f32_row.as_ptr() as usize).is_multiple_of(4) {
        // SAFETY: length is `x.len() * 4` and pointer is 4-byte aligned.
        let floats = unsafe {
            core::slice::from_raw_parts(f32_row.as_ptr() as *const f32, x.len())
        };
        return dot_f32(floats, x);
    }
    let mut sum = 0.0f32;
    for (i, &xi) in x.iter().enumerate() {
        let v = f32::from_le_bytes([
            f32_row[4 * i],
            f32_row[4 * i + 1],
            f32_row[4 * i + 2],
            f32_row[4 * i + 3],
        ]);
        sum += v * xi;
    }
    sum
}

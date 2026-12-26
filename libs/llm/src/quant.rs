//! GGML tensor data types, dequantization, and fused dot products (`Q8_0`, `Q4_0`, `F16`, `F32`).

use crate::math::{dot_f32, f16_to_f32};

pub const QK8_0: usize = 32;
pub const BLOCK_Q8_0_BYTES: usize = 2 + QK8_0; // 34 bytes: f16 scale + 32 x i8

pub const QK4_0: usize = 32;
pub const BLOCK_Q4_0_BYTES: usize = 2 + QK4_0 / 2; // 18 bytes: f16 scale + 16 x u8

pub const QK_K: usize = 256;
pub const BLOCK_Q4_K_BYTES: usize = 144; // 2 (d) + 2 (dmin) + 12 (scales) + 128 (qs)
pub const BLOCK_Q6_K_BYTES: usize = 210; // 128 (ql) + 64 (qh) + 16 (scales) + 2 (d)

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

#[inline]
fn get_scale_min_k4(j: usize, q: &[u8]) -> (u8, u8) {
    if j < 4 {
        (q[j] & 63, q[j + 4] & 63)
    } else {
        (
            (q[j + 4] & 0x0f) | ((q[j - 4] >> 6) << 4),
            (q[j + 4] >> 4) | ((q[j] >> 6) << 4),
        )
    }
}

/// Dequantizes a `Q4_K` row (`n` elements, multiple of 256) into `out`.
pub fn dequantize_row_q4_k(src: &[u8], out: &mut [f32]) {
    let nb = out.len() / QK_K;
    debug_assert_eq!(src.len(), nb * BLOCK_Q4_K_BYTES);
    for b in 0..nb {
        let blk = &src[b * BLOCK_Q4_K_BYTES..];
        let d = f16_to_f32(u16::from_le_bytes([blk[0], blk[1]]));
        let dmin = f16_to_f32(u16::from_le_bytes([blk[2], blk[3]]));
        let scales = &blk[4..16];
        let qs = &blk[16..144];
        let dst = &mut out[b * QK_K..(b + 1) * QK_K];

        let mut is = 0usize;
        let mut q_off = 0usize;
        let mut out_off = 0usize;
        for _ in 0..4 {
            let (sc1, m1) = get_scale_min_k4(is, scales);
            let (sc2, m2) = get_scale_min_k4(is + 1, scales);
            let d1 = d * (sc1 as f32);
            let min1 = dmin * (m1 as f32);
            let d2 = d * (sc2 as f32);
            let min2 = dmin * (m2 as f32);

            for l in 0..32 {
                dst[out_off + l] = d1 * ((qs[q_off + l] & 0x0f) as f32) - min1;
            }
            for l in 0..32 {
                dst[out_off + 32 + l] = d2 * ((qs[q_off + l] >> 4) as f32) - min2;
            }
            q_off += 32;
            out_off += 64;
            is += 2;
        }
    }
}

/// Fused dot product between a `Q4_K` quantized row and an `f32` vector.
#[inline]
pub fn vec_dot_q4_k_f32(q_row: &[u8], x: &[f32]) -> f32 {
    let nb = x.len() / QK_K;
    let mut total = 0.0f32;
    for b in 0..nb {
        let blk = &q_row[b * BLOCK_Q4_K_BYTES..];
        let d = f16_to_f32(u16::from_le_bytes([blk[0], blk[1]]));
        let dmin = f16_to_f32(u16::from_le_bytes([blk[2], blk[3]]));
        let scales = &blk[4..16];
        let qs = &blk[16..144];
        let xb = &x[b * QK_K..(b + 1) * QK_K];

        let mut is = 0usize;
        let mut q_off = 0usize;
        let mut x_off = 0usize;
        for _ in 0..4 {
            let (sc1, m1) = get_scale_min_k4(is, scales);
            let (sc2, m2) = get_scale_min_k4(is + 1, scales);
            let d1 = d * (sc1 as f32);
            let min1 = dmin * (m1 as f32);
            let d2 = d * (sc2 as f32);
            let min2 = dmin * (m2 as f32);

            let mut s1 = 0.0f32;
            let mut sum_x1 = 0.0f32;
            for l in 0..32 {
                let xi = xb[x_off + l];
                s1 += ((qs[q_off + l] & 0x0f) as f32) * xi;
                sum_x1 += xi;
            }
            let mut s2 = 0.0f32;
            let mut sum_x2 = 0.0f32;
            for l in 0..32 {
                let xi = xb[x_off + 32 + l];
                s2 += ((qs[q_off + l] >> 4) as f32) * xi;
                sum_x2 += xi;
            }
            total += d1 * s1 - min1 * sum_x1 + d2 * s2 - min2 * sum_x2;
            q_off += 32;
            x_off += 64;
            is += 2;
        }
    }
    total
}

/// Dequantizes a `Q6_K` row (`n` elements, multiple of 256) into `out`.
pub fn dequantize_row_q6_k(src: &[u8], out: &mut [f32]) {
    let nb = out.len() / QK_K;
    debug_assert_eq!(src.len(), nb * BLOCK_Q6_K_BYTES);
    for b in 0..nb {
        let blk = &src[b * BLOCK_Q6_K_BYTES..];
        let ql = &blk[0..128];
        let qh = &blk[128..192];
        let scales = &blk[192..208];
        let d = f16_to_f32(u16::from_le_bytes([blk[208], blk[209]]));
        let dst = &mut out[b * QK_K..(b + 1) * QK_K];

        for half in 0..2 {
            let ql_h = &ql[half * 64..];
            let qh_h = &qh[half * 32..];
            let sc_h = &scales[half * 8..];
            let y = &mut dst[half * 128..];
            for l in 0..32 {
                let is = l / 16;
                let q1 = (((ql_h[l] & 0x0f) | ((qh_h[l] & 3) << 4)) as i32) - 32;
                let q2 = (((ql_h[l + 32] & 0x0f) | (((qh_h[l] >> 2) & 3) << 4)) as i32) - 32;
                let q3 = (((ql_h[l] >> 4) | (((qh_h[l] >> 4) & 3) << 4)) as i32) - 32;
                let q4 = (((ql_h[l + 32] >> 4) | (((qh_h[l] >> 6) & 3) << 4)) as i32) - 32;
                y[l] = d * (sc_h[is] as i8 as f32) * (q1 as f32);
                y[l + 32] = d * (sc_h[is + 2] as i8 as f32) * (q2 as f32);
                y[l + 64] = d * (sc_h[is + 4] as i8 as f32) * (q3 as f32);
                y[l + 96] = d * (sc_h[is + 6] as i8 as f32) * (q4 as f32);
            }
        }
    }
}

/// AVX2+FMA version of [`vec_dot_q6_k_f32`].
///
/// # Safety
/// Needs AVX2 and FMA, `q_row.len() >= nb * BLOCK_Q6_K_BYTES` and `x.len() >= nb * QK_K`.
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[target_feature(enable = "avx2,fma")]
unsafe fn vec_dot_q6_k_avx2(q_row: &[u8], x: &[f32], nb: usize) -> f32 {
    use core::arch::x86_64::*;

    let mut total = 0.0f32;
    for b in 0..nb {
        // SAFETY: the caller guarantees `nb` whole blocks; every offset below stays inside
        // the 210-byte block and the 256 floats of `x` that belong to it.
        unsafe {
            let blk = q_row.as_ptr().add(b * BLOCK_Q6_K_BYTES);
            let xb = x.as_ptr().add(b * QK_K);
            let d = f16_to_f32(u16::from_le_bytes([*blk.add(208), *blk.add(209)]));
            let low = _mm256_set1_epi8(0x0f);
            let high = _mm256_set1_epi8(0x30);
            let bias = _mm256_set1_epi32(32);
            let mut acc = _mm256_setzero_ps();

            for half in 0..2 {
                let a = _mm256_loadu_si256(blk.add(half * 64).cast());
                let c = _mm256_loadu_si256(blk.add(half * 64 + 32).cast());
                let h = _mm256_loadu_si256(blk.add(128 + half * 32).cast());
                let a_hi = _mm256_srli_epi16::<4>(a);
                let c_hi = _mm256_srli_epi16::<4>(c);
                // 6-bit values: low nibble from `ql`, bits 4-5 from `qh`.
                let q = [
                    _mm256_or_si256(
                        _mm256_and_si256(a, low),
                        _mm256_and_si256(_mm256_slli_epi16::<4>(h), high),
                    ),
                    _mm256_or_si256(
                        _mm256_and_si256(c, low),
                        _mm256_and_si256(_mm256_slli_epi16::<2>(h), high),
                    ),
                    _mm256_or_si256(_mm256_and_si256(a_hi, low), _mm256_and_si256(h, high)),
                    _mm256_or_si256(
                        _mm256_and_si256(c_hi, low),
                        _mm256_and_si256(_mm256_srli_epi16::<2>(h), high),
                    ),
                ];
                for (k, v) in q.iter().enumerate() {
                    let mut bytes = [0u8; 32];
                    _mm256_storeu_si256(bytes.as_mut_ptr().cast(), *v);
                    let xk = xb.add(half * 128 + k * 32);
                    for g in 0..2 {
                        let scale = *blk.add(192 + half * 8 + k * 2 + g) as i8;
                        let mut part = _mm256_setzero_ps();
                        for j in 0..2 {
                            let at = g * 16 + j * 8;
                            let wide = _mm256_cvtepu8_epi32(_mm_loadl_epi64(
                                bytes.as_ptr().add(at).cast(),
                            ));
                            let f = _mm256_cvtepi32_ps(_mm256_sub_epi32(wide, bias));
                            part = _mm256_fmadd_ps(f, _mm256_loadu_ps(xk.add(at)), part);
                        }
                        acc = _mm256_fmadd_ps(part, _mm256_set1_ps(f32::from(scale)), acc);
                    }
                }
            }

            let mut lanes = [0.0f32; 8];
            _mm256_storeu_ps(lanes.as_mut_ptr(), acc);
            total += d * lanes.iter().sum::<f32>();
        }
    }
    total
}

/// Fused dot product between a `Q6_K` quantized row and an `f32` vector.
#[inline]
pub fn vec_dot_q6_k_f32(q_row: &[u8], x: &[f32]) -> f32 {
    let nb = x.len() / QK_K;
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    if crate::math::has_avx2_fma() {
        assert!(q_row.len() >= nb * BLOCK_Q6_K_BYTES);
        // SAFETY: AVX2+FMA were detected and both slices hold `nb` whole blocks.
        return unsafe { vec_dot_q6_k_avx2(q_row, x, nb) };
    }
    let mut total = 0.0f32;
    for b in 0..nb {
        let blk = &q_row[b * BLOCK_Q6_K_BYTES..];
        let ql = &blk[0..128];
        let qh = &blk[128..192];
        let scales = &blk[192..208];
        let d = f16_to_f32(u16::from_le_bytes([blk[208], blk[209]]));
        let xb = &x[b * QK_K..(b + 1) * QK_K];

        let mut block_sum = 0.0f32;
        for half in 0..2 {
            let ql_h = &ql[half * 64..];
            let qh_h = &qh[half * 32..];
            let sc_h = &scales[half * 8..];
            let x_h = &xb[half * 128..];
            for l in 0..32 {
                let is = l / 16;
                let q1 = (((ql_h[l] & 0x0f) | ((qh_h[l] & 3) << 4)) as i32) - 32;
                let q2 = (((ql_h[l + 32] & 0x0f) | (((qh_h[l] >> 2) & 3) << 4)) as i32) - 32;
                let q3 = (((ql_h[l] >> 4) | (((qh_h[l] >> 4) & 3) << 4)) as i32) - 32;
                let q4 = (((ql_h[l + 32] >> 4) | (((qh_h[l] >> 6) & 3) << 4)) as i32) - 32;
                block_sum += (sc_h[is] as i8 as f32) * (q1 as f32) * x_h[l]
                    + (sc_h[is + 2] as i8 as f32) * (q2 as f32) * x_h[l + 32]
                    + (sc_h[is + 4] as i8 as f32) * (q3 as f32) * x_h[l + 64]
                    + (sc_h[is + 6] as i8 as f32) * (q4 as f32) * x_h[l + 96];
            }
        }
        total += d * block_sum;
    }
    total
}

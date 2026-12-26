//! Pure `no_std` floating-point math and vector primitives for LLM inference.
//!
//! No `std` or `libm` crate is required. On `x86_64`, baseline SSE2 instructions are used
//! for `sqrtf` and `dot_f32`.

/// Converts an IEEE-754 binary16 (`f16`) bit pattern to `f32`.
#[inline]
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let mant = (h & 0x03ff) as u32;

    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            // Subnormal: normalize mantissa
            let mut m = mant;
            let mut e: u32 = 127 - 15 + 1;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        // Inf or NaN
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        // Normal
        sign | ((exp + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

/// Square root of `x` (`0.0` for `x <= 0.0`).
#[inline]
pub fn sqrtf(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    {
        use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
        // SAFETY: SSE2 is baseline on x86_64; scalar sqrt_ss has no memory side effects.
        unsafe { _mm_cvtss_f32(_mm_sqrt_ss(_mm_set_ss(x))) }
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "sse2")))]
    {
        // Fast initial guess + 4 Newton-Raphson iterations
        let mut y = f32::from_bits(0x1fbd_1df5 + (x.to_bits() >> 1));
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y
    }
}

/// Fast `e^x` in `no_std` using range reduction `x = k * ln(2) + r`.
#[inline]
pub fn expf(x: f32) -> f32 {
    if x.is_nan() {
        return f32::NAN;
    }
    if x >= 88.72284 {
        return f32::INFINITY;
    }
    if x <= -103.97208 {
        return 0.0;
    }

    const LN2_HI: f32 = 0.69314575;
    const LN2_LO: f32 = 1.4286068e-6;
    const INV_LN2: f32 = 1.44269504;

    let kf = x * INV_LN2;
    let k = if kf >= 0.0 {
        (kf + 0.5) as i32
    } else {
        (kf - 0.5) as i32
    };
    let kf = k as f32;
    let r = (x - kf * LN2_HI) - kf * LN2_LO;

    // 6th-order polynomial on [-ln(2)/2, ln(2)/2]
    let p = 1.0
        + r * (1.0
            + r * (0.5
                + r * (0.16666667
                    + r * (0.041666668 + r * (0.008333334 + r * 0.0013888889)))));

    // Multiply p by 2^k
    if k >= -126 && k <= 127 {
        let scale = f32::from_bits(((k + 127) as u32) << 23);
        p * scale
    } else if k < -126 {
        // Subnormal range
        let s1 = f32::from_bits(((-126 + 127) as u32) << 23);
        let k2 = k + 126;
        if k2 < -24 {
            return 0.0;
        }
        let s2 = f32::from_bits(((k2 + 127) as u32) << 23);
        (p * s1) * s2
    } else {
        f32::INFINITY
    }
}

/// Natural logarithm `ln(x)` for `x > 0.0`.
#[inline]
pub fn lnf(x: f32) -> f32 {
    if x <= 0.0 {
        return if x == 0.0 {
            f32::NEG_INFINITY
        } else {
            f32::NAN
        };
    }
    let bits = x.to_bits();
    let e = ((bits >> 23) as i32) - 127;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000); // in [1, 2)

    // Transform m in [1, 2) -> [sqrt(0.5), sqrt(2)) for faster convergence
    let (m, e) = if m >= 1.4142135 {
        (m * 0.5, e + 1)
    } else {
        (m, e)
    };

    // ln(m) via u = (m - 1) / (m + 1)
    let u = (m - 1.0) / (m + 1.0);
    let u2 = u * u;
    let poly = u * (2.0 + u2 * (0.6666667 + u2 * (0.4 + u2 * (0.2857143 + u2 * 0.22222222))));
    const LN2: f32 = 0.69314718;
    poly + (e as f32) * LN2
}

/// Computes `base^exp` for `base > 0.0`.
#[inline]
pub fn powf(base: f32, exp: f32) -> f32 {
    if exp == 0.0 {
        return 1.0;
    }
    if base <= 0.0 {
        return 0.0;
    }
    expf(exp * lnf(base))
}

/// Reduces `x` to `[-pi/4, pi/4]` and returns `(quadrant & 3, r)`.
#[inline]
fn reduce_trig(x: f32) -> (i32, f32) {
    const FRAC_2_PI: f32 = 0.63661977; // 2 / pi
    const PI_2_HI: f32 = 1.5707963;
    const PI_2_LO: f32 = 4.371139e-8;

    let qf = x * FRAC_2_PI;
    let q = if qf >= 0.0 {
        (qf + 0.5) as i32
    } else {
        (qf - 0.5) as i32
    };
    let q_f = q as f32;
    let r = (x - q_f * PI_2_HI) - q_f * PI_2_LO;
    (q & 3, r)
}

#[inline]
fn sin_poly(r: f32) -> f32 {
    let r2 = r * r;
    r * (1.0 + r2 * (-0.16666667 + r2 * (0.008333334 - r2 * 0.0001984127)))
}

#[inline]
fn cos_poly(r: f32) -> f32 {
    let r2 = r * r;
    1.0 + r2 * (-0.5 + r2 * (0.041666668 - r2 * 0.0013888889))
}

/// Sine of `x` (radians).
#[inline]
pub fn sinf(x: f32) -> f32 {
    let (q, r) = reduce_trig(x);
    match q {
        0 => sin_poly(r),
        1 => cos_poly(r),
        2 => -sin_poly(r),
        _ => -cos_poly(r),
    }
}

/// Cosine of `x` (radians).
#[inline]
pub fn cosf(x: f32) -> f32 {
    let (q, r) = reduce_trig(x);
    match q {
        0 => cos_poly(r),
        1 => -sin_poly(r),
        2 => -cos_poly(r),
        _ => sin_poly(r),
    }
}

/// SiLU (Swish) activation: `x / (1 + e^-x)`.
#[inline]
pub fn silu(x: f32) -> f32 {
    x / (1.0 + expf(-x))
}

/// Returns `true` on `x86_64` host builds when OSXSAVE (XCR0 AVX enabled), AVX2, and FMA are present.
#[inline]
pub fn has_avx2_fma() -> bool {
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    {
        use core::sync::atomic::{AtomicU8, Ordering};
        static CACHED: AtomicU8 = AtomicU8::new(0);
        let v = CACHED.load(Ordering::Relaxed);
        if v != 0 {
            return v == 2;
        }
        // SAFETY: CPUID leaves 0, 1, 7 and XGETBV(0) when OSXSAVE=1 are safe to query.
        let supported = unsafe {
            let max_leaf = core::arch::x86_64::__cpuid(0).eax;
            if max_leaf < 7 {
                false
            } else {
                let l1 = core::arch::x86_64::__cpuid(1);
                let osxsave = (l1.ecx & (1 << 27)) != 0;
                let fma = (l1.ecx & (1 << 12)) != 0;
                let avx = (l1.ecx & (1 << 28)) != 0;
                if !(osxsave && fma && avx) {
                    false
                } else {
                    let xcr0 = core::arch::x86_64::_xgetbv(0);
                    let avx_os = (xcr0 & 0b110) == 0b110;
                    let l7 = core::arch::x86_64::__cpuid_count(7, 0);
                    let avx2 = (l7.ebx & (1 << 5)) != 0;
                    avx_os && avx2
                }
            }
        };
        CACHED.store(if supported { 2 } else { 1 }, Ordering::Relaxed);
        supported
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "sse2")))]
    {
        false
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[target_feature(enable = "avx2,fma")]
unsafe fn dot_f32_avx2_fma(a: &[f32], b: &[f32], n: usize) -> f32 {
    use core::arch::x86_64::{
        _mm256_castps256_ps128, _mm256_extractf128_ps, _mm256_fmadd_ps, _mm256_loadu_ps,
        _mm256_setzero_ps, _mm_add_ps, _mm_add_ss, _mm_cvtss_f32, _mm_movehl_ps, _mm_shuffle_ps,
    };
    let mut i = 0;
    let mut acc = _mm256_setzero_ps();
    // SAFETY: caller ensures `n <= a.len()` and `n <= b.len()`.
    unsafe {
        while i + 8 <= n {
            let va = _mm256_loadu_ps(a.as_ptr().add(i));
            let vb = _mm256_loadu_ps(b.as_ptr().add(i));
            acc = _mm256_fmadd_ps(va, vb, acc);
            i += 8;
        }
        let hi128 = _mm256_extractf128_ps(acc, 1);
        let lo128 = _mm256_castps256_ps128(acc);
        let sum4 = _mm_add_ps(lo128, hi128);
        let hi64 = _mm_movehl_ps(sum4, sum4);
        let sum2 = _mm_add_ps(sum4, hi64);
        let shuf = _mm_shuffle_ps(sum2, sum2, 1);
        let mut sum = _mm_cvtss_f32(_mm_add_ss(sum2, shuf));
        while i < n {
            sum += *a.get_unchecked(i) * *b.get_unchecked(i);
            i += 1;
        }
        sum
    }
}

/// Dot product of two equal-length `f32` slices, using AVX2+FMA (or SSE2) on `x86_64`.
#[inline]
pub fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    let n = a.len().min(b.len());
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    {
        if n >= 8 && has_avx2_fma() {
            // SAFETY: `has_avx2_fma()` verified OSXSAVE+AVX2+FMA; `n <= a.len(), b.len()`.
            return unsafe { dot_f32_avx2_fma(a, b, n) };
        }
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    {
        use core::arch::x86_64::{
            _mm_add_ps, _mm_add_ss, _mm_cvtss_f32, _mm_loadu_ps, _mm_movehl_ps, _mm_mul_ps,
            _mm_setzero_ps, _mm_shuffle_ps,
        };
        let mut i = 0;
        // SAFETY: SSE2 is baseline on x86_64; loads are bounded by `i + 4 <= n`.
        unsafe {
            let mut acc = _mm_setzero_ps();
            while i + 4 <= n {
                let va = _mm_loadu_ps(a.as_ptr().add(i));
                let vb = _mm_loadu_ps(b.as_ptr().add(i));
                acc = _mm_add_ps(acc, _mm_mul_ps(va, vb));
                i += 4;
            }
            let hi = _mm_movehl_ps(acc, acc);
            let sum2 = _mm_add_ps(acc, hi);
            let shuf = _mm_shuffle_ps(sum2, sum2, 1);
            let sum1 = _mm_add_ss(sum2, shuf);
            let mut sum = _mm_cvtss_f32(sum1);
            while i < n {
                sum += *a.get_unchecked(i) * *b.get_unchecked(i);
                i += 1;
            }
            sum
        }
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "sse2")))]
    {
        let mut sum = 0.0f32;
        for i in 0..n {
            sum += a[i] * b[i];
        }
        sum
    }
}

/// Root-Mean-Square Layer Normalization: `out[i] = (x[i] * inv_rms) * weight[i]`.
pub fn rmsnorm(out: &mut [f32], x: &[f32], weight: &[f32], eps: f32) {
    let n = x.len();
    debug_assert_eq!(out.len(), n);
    debug_assert_eq!(weight.len(), n);
    let ss = dot_f32(x, x);
    let inv_rms = 1.0 / sqrtf(ss / (n as f32) + eps);
    for i in 0..n {
        out[i] = x[i] * inv_rms * weight[i];
    }
}

/// Numerically stable in-place softmax.
pub fn softmax(x: &mut [f32]) {
    if x.is_empty() {
        return;
    }
    let mut max_val = x[0];
    for &v in &x[1..] {
        if v > max_val {
            max_val = v;
        }
    }
    let mut sum = 0.0f32;
    for v in x.iter_mut() {
        let e = expf(*v - max_val);
        *v = e;
        sum += e;
    }
    let inv = 1.0 / sum;
    for v in x.iter_mut() {
        *v *= inv;
    }
}

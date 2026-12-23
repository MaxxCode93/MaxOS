//! Pure `no_std` `f64` math helpers for `maxos-browser-lumen`.
#![allow(dead_code)]

pub(crate) trait F64Ext {
    fn floor(self) -> f64;
    fn ceil(self) -> f64;
    fn round(self) -> f64;
    fn trunc(self) -> f64;
    fn fract(self) -> f64;
    fn sqrt(self) -> f64;
    fn powi(self, n: i32) -> f64;
    fn powf(self, n: f64) -> f64;
    fn exp(self) -> f64;
    fn ln(self) -> f64;
    fn log10(self) -> f64;
    fn log2(self) -> f64;
    fn sin_cos(self) -> (f64, f64);
    fn sin(self) -> f64;
    fn cos(self) -> f64;
    fn tan(self) -> f64;
    fn atan(self) -> f64;
    fn atan2(self, other: f64) -> f64;
    fn asin(self) -> f64;
    fn acos(self) -> f64;
    fn sinh(self) -> f64;
    fn cosh(self) -> f64;
    fn tanh(self) -> f64;
    fn hypot(self, other: f64) -> f64;
    fn cbrt(self) -> f64;
    fn rem_euclid(self, rhs: f64) -> f64;
}

const INT_THRESHOLD: f64 = 4_503_599_627_370_496.0; // 2^52

impl F64Ext for f64 {
    #[inline]
    fn floor(self) -> f64 {
        if !(self.abs() < INT_THRESHOLD) {
            return self;
        }
        let t = self as i64 as f64;
        if t > self { t - 1.0 } else { t }
    }

    #[inline]
    fn ceil(self) -> f64 {
        -((-self).floor())
    }

    #[inline]
    fn round(self) -> f64 {
        if self >= 0.0 {
            (self + 0.5).floor()
        } else {
            (self - 0.5).ceil()
        }
    }

    #[inline]
    fn trunc(self) -> f64 {
        if !(self.abs() < INT_THRESHOLD) {
            return self;
        }
        self as i64 as f64
    }

    #[inline]
    fn fract(self) -> f64 {
        self - self.trunc()
    }

    #[inline]
    fn sqrt(self) -> f64 {
        if !(self > 0.0) {
            return if self == 0.0 { self } else { f64::NAN };
        }
        if self == f64::INFINITY {
            return self;
        }
        let mut y = f64::from_bits((self.to_bits() >> 1) + 0x1ff8_0000_0000_0000);
        for _ in 0..5 {
            y = 0.5 * (y + self / y);
        }
        y
    }

    #[inline]
    fn powi(self, n: i32) -> f64 {
        if n == 0 {
            return 1.0;
        }
        let mut base = self;
        let mut exp = n.unsigned_abs();
        let mut acc = 1.0f64;
        while exp > 0 {
            if exp & 1 == 1 {
                acc *= base;
            }
            exp >>= 1;
            if exp > 0 {
                base *= base;
            }
        }
        if n < 0 { 1.0 / acc } else { acc }
    }

    fn exp(self) -> f64 {
        if self.is_nan() {
            return self;
        }
        if self > 709.78 {
            return f64::INFINITY;
        }
        if self < -745.13 {
            return 0.0;
        }
        const LN2: f64 = core::f64::consts::LN_2;
        const INV_LN2: f64 = core::f64::consts::LOG2_E;
        let k = (self * INV_LN2).round();
        let r = self - k * LN2;
        let p = 1.0
            + r * (1.0
                + r * (0.5
                    + r * (1.0 / 6.0
                        + r * (1.0 / 24.0
                            + r * (1.0 / 120.0
                                + r * (1.0 / 720.0 + r * (1.0 / 5040.0 + r / 40320.0)))))));
        let ki = k as i64;
        if ki <= -1023 {
            return 0.0;
        }
        let scale = f64::from_bits(((ki + 1023).clamp(1, 2046) as u64) << 52);
        p * scale
    }

    fn ln(self) -> f64 {
        if self < 0.0 {
            return f64::NAN;
        }
        if self == 0.0 {
            return f64::NEG_INFINITY;
        }
        if !self.is_finite() {
            return self;
        }
        let bits = self.to_bits();
        let exp = ((bits >> 52) & 0x7ff) as i64 - 1023;
        let m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
        let y = (m - 1.0) / (m + 1.0);
        let y2 = y * y;
        let mut poly = 0.0;
        let mut term = y;
        for k in 0..11 {
            poly += term / (2 * k + 1) as f64;
            term *= y2;
        }
        2.0 * poly + (exp as f64) * core::f64::consts::LN_2
    }

    #[inline]
    fn log10(self) -> f64 {
        self.ln() / core::f64::consts::LN_10
    }

    #[inline]
    fn log2(self) -> f64 {
        self.ln() / core::f64::consts::LN_2
    }

    #[inline]
    fn powf(self, n: f64) -> f64 {
        if n == 0.0 {
            return 1.0;
        }
        if self == 0.0 {
            return if n > 0.0 { 0.0 } else { f64::INFINITY };
        }
        if n == (n as i32) as f64 && n.abs() < 1000.0 {
            return self.powi(n as i32);
        }
        (n * self.ln()).exp()
    }

    fn sin_cos(self) -> (f64, f64) {
        const PI: f64 = core::f64::consts::PI;
        const TAU: f64 = core::f64::consts::TAU;
        let mut x = self - TAU * (self / TAU + 0.5).floor();
        if !x.is_finite() {
            return (f64::NAN, f64::NAN);
        }
        let mut csign = 1.0;
        if x > PI / 2.0 {
            x = PI - x;
            csign = -1.0;
        } else if x < -PI / 2.0 {
            x = -PI - x;
            csign = -1.0;
        }
        let x2 = x * x;
        let s = x
            * (1.0
                + x2 * (-1.0 / 6.0
                    + x2 * (1.0 / 120.0
                        + x2 * (-1.0 / 5040.0 + x2 * (1.0 / 362880.0 - x2 / 39916800.0)))));
        let c = csign
            * (1.0
                + x2 * (-0.5
                    + x2 * (1.0 / 24.0
                        + x2 * (-1.0 / 720.0 + x2 * (1.0 / 40320.0 - x2 / 3628800.0)))));
        (s, c)
    }

    #[inline]
    fn sin(self) -> f64 {
        self.sin_cos().0
    }

    #[inline]
    fn cos(self) -> f64 {
        self.sin_cos().1
    }

    #[inline]
    fn tan(self) -> f64 {
        let (s, c) = self.sin_cos();
        s / c
    }

    fn atan(self) -> f64 {
        self.atan2(1.0)
    }

    fn atan2(self, x: f64) -> f64 {
        const PI: f64 = core::f64::consts::PI;
        const FRAC_PI_2: f64 = core::f64::consts::FRAC_PI_2;
        if self.is_nan() || x.is_nan() {
            return f64::NAN;
        }
        if x == 0.0 {
            if self > 0.0 {
                return FRAC_PI_2;
            } else if self < 0.0 {
                return -FRAC_PI_2;
            } else {
                return 0.0;
            }
        }
        let z = self / x;
        let az = z.abs();
        let a = if az <= 1.0 {
            let z2 = z * z;
            let mut sum = 0.0;
            let mut term = z;
            for k in 0..15 {
                let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
                sum += sign * term / (2 * k + 1) as f64;
                term *= z2;
            }
            sum
        } else {
            let inv = 1.0 / z;
            let inv2 = inv * inv;
            let mut sum = 0.0;
            let mut term = inv;
            for k in 0..15 {
                let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
                sum += sign * term / (2 * k + 1) as f64;
                term *= inv2;
            }
            if z > 0.0 { FRAC_PI_2 - sum } else { -FRAC_PI_2 - sum }
        };
        if x > 0.0 {
            a
        } else if self >= 0.0 {
            a + PI
        } else {
            a - PI
        }
    }

    #[inline]
    fn asin(self) -> f64 {
        if self.abs() > 1.0 {
            return f64::NAN;
        }
        (self / (1.0 - self * self).sqrt()).atan()
    }

    #[inline]
    fn acos(self) -> f64 {
        core::f64::consts::FRAC_PI_2 - self.asin()
    }

    #[inline]
    fn sinh(self) -> f64 {
        0.5 * (self.exp() - (-self).exp())
    }

    #[inline]
    fn cosh(self) -> f64 {
        0.5 * (self.exp() + (-self).exp())
    }

    #[inline]
    fn tanh(self) -> f64 {
        let ep = self.exp();
        let em = (-self).exp();
        (ep - em) / (ep + em)
    }

    #[inline]
    fn hypot(self, other: f64) -> f64 {
        (self * self + other * other).sqrt()
    }

    #[inline]
    fn cbrt(self) -> f64 {
        if self == 0.0 || !self.is_finite() {
            return self;
        }
        let s = self.signum();
        s * self.abs().powf(1.0 / 3.0)
    }

    #[inline]
    fn rem_euclid(self, rhs: f64) -> f64 {
        let r = self % rhs;
        if r < 0.0 { r + rhs.abs() } else { r }
    }
}

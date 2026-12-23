//! Pure `no_std` `f32` math helpers so ported CSS/layout code works without `std`.
#![allow(dead_code)]

pub(crate) trait F32Ext {
    fn floor(self) -> f32;
    fn ceil(self) -> f32;
    fn round(self) -> f32;
    fn trunc(self) -> f32;
    fn fract(self) -> f32;
    fn sqrt(self) -> f32;
    fn powi(self, n: i32) -> f32;
    fn powf(self, n: f32) -> f32;
    fn ln(self) -> f32;
    fn exp(self) -> f32;
    fn sin_cos(self) -> (f32, f32);
    fn sin(self) -> f32;
    fn cos(self) -> f32;
    fn tan(self) -> f32;
    fn atan2(self, other: f32) -> f32;
    fn rem_euclid(self, rhs: f32) -> f32;
    fn hypot(self, other: f32) -> f32;
}

const INT_THRESHOLD: f32 = 8_388_608.0; // 2^23

impl F32Ext for f32 {
    #[inline]
    fn floor(self) -> f32 {
        if !(self.abs() < INT_THRESHOLD) {
            return self;
        }
        let t = self as i32 as f32;
        if t > self { t - 1.0 } else { t }
    }

    #[inline]
    fn ceil(self) -> f32 {
        -((-self).floor())
    }

    #[inline]
    fn round(self) -> f32 {
        if self >= 0.0 {
            (self + 0.5).floor()
        } else {
            (self - 0.5).ceil()
        }
    }

    #[inline]
    fn trunc(self) -> f32 {
        if !(self.abs() < INT_THRESHOLD) {
            return self;
        }
        self as i32 as f32
    }

    #[inline]
    fn fract(self) -> f32 {
        self - self.trunc()
    }

    #[inline]
    fn sqrt(self) -> f32 {
        if !(self > 0.0) {
            return if self == 0.0 { 0.0 } else { f32::NAN };
        }
        if self == f32::INFINITY {
            return self;
        }
        let mut y = f32::from_bits((self.to_bits() >> 1) + 0x1fbd_1df5);
        y = 0.5 * (y + self / y);
        y = 0.5 * (y + self / y);
        y = 0.5 * (y + self / y);
        y
    }

    #[inline]
    fn powi(self, n: i32) -> f32 {
        if n == 0 {
            return 1.0;
        }
        let mut base = self;
        let mut exp = n.unsigned_abs();
        let mut acc = 1.0f32;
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

    #[inline]
    fn exp(self) -> f32 {
        // Range reduction: e^x = 2^k * e^r, |r| <= ln(2)/2
        if self > 88.7 {
            return f32::INFINITY;
        }
        if self < -87.3 {
            return 0.0;
        }
        const LN2: f32 = core::f32::consts::LN_2;
        const INV_LN2: f32 = core::f32::consts::LOG2_E;
        let k = (self * INV_LN2).round();
        let r = self - k * LN2;
        // 6th-order Taylor polynomial for e^r
        let p = 1.0 + r * (1.0 + r * (0.5 + r * (1.0 / 6.0 + r * (1.0 / 24.0 + r * (1.0 / 120.0 + r / 720.0)))));
        let ki = k as i32;
        let scale = f32::from_bits(((ki + 127).clamp(1, 254) as u32) << 23);
        p * scale
    }

    #[inline]
    fn ln(self) -> f32 {
        if self <= 0.0 {
            return if self == 0.0 { f32::NEG_INFINITY } else { f32::NAN };
        }
        if !self.is_finite() {
            return self;
        }
        let bits = self.to_bits();
        let exp = ((bits >> 23) & 0xff) as i32 - 127;
        let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000); // in [1, 2)
        // ln(m) via y = (m - 1) / (m + 1): ln(m) = 2 * (y + y^3/3 + y^5/5 + y^7/7)
        let y = (m - 1.0) / (m + 1.0);
        let y2 = y * y;
        let poly = y * (1.0 + y2 * (1.0 / 3.0 + y2 * (1.0 / 5.0 + y2 * (1.0 / 7.0 + y2 / 9.0))));
        2.0 * poly + (exp as f32) * core::f32::consts::LN_2
    }

    #[inline]
    fn powf(self, n: f32) -> f32 {
        if n == 0.0 {
            return 1.0;
        }
        if self == 0.0 {
            return if n > 0.0 { 0.0 } else { f32::INFINITY };
        }
        if n == (n as i32) as f32 && n.abs() < 1000.0 {
            return self.powi(n as i32);
        }
        (n * self.ln()).exp()
    }

    fn sin_cos(self) -> (f32, f32) {
        const PI: f32 = core::f32::consts::PI;
        const TAU: f32 = core::f32::consts::TAU;
        let mut x = self - TAU * (self / TAU + 0.5).floor();
        if !x.is_finite() {
            x = 0.0;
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
        let s = x * (1.0 + x2 * (-1.0 / 6.0 + x2 * (1.0 / 120.0 - x2 / 5040.0)));
        let c = csign * (1.0 + x2 * (-0.5 + x2 * (1.0 / 24.0 - x2 / 720.0)));
        (s, c)
    }

    #[inline]
    fn sin(self) -> f32 {
        self.sin_cos().0
    }

    #[inline]
    fn cos(self) -> f32 {
        self.sin_cos().1
    }

    #[inline]
    fn tan(self) -> f32 {
        let (s, c) = self.sin_cos();
        s / c
    }

    fn atan2(self, x: f32) -> f32 {
        const PI: f32 = core::f32::consts::PI;
        const FRAC_PI_2: f32 = core::f32::consts::FRAC_PI_2;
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
            z * (1.0 - z2 * (1.0 / 3.0 - z2 * (1.0 / 5.0 - z2 * (1.0 / 7.0 - z2 / 9.0))))
        } else {
            let inv = 1.0 / z;
            let inv2 = inv * inv;
            let base = inv * (1.0 - inv2 * (1.0 / 3.0 - inv2 * (1.0 / 5.0 - inv2 * (1.0 / 7.0 - inv2 / 9.0))));
            if z > 0.0 { FRAC_PI_2 - base } else { -FRAC_PI_2 - base }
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
    fn rem_euclid(self, rhs: f32) -> f32 {
        let r = self % rhs;
        if r < 0.0 {
            r + rhs.abs()
        } else {
            r
        }
    }

    #[inline]
    fn hypot(self, other: f32) -> f32 {
        (self * self + other * other).sqrt()
    }
}

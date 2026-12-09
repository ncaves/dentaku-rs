//! Arbitrary precision decimal that reproduces Ruby's `BigDecimal` behaviour
//! for the operations Dentaku relies on (exact `+ - *`, division rounded to
//! `max(max(prec_a, prec_b) + 16, 32)` significant digits with ROUND_HALF_UP,
//! floored modulo, `round/floor/ceil(n)` and `to_s`).

use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{Signed, Zero};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rounding {
    Floor,
    Ceil,
    HalfUp,
    Down,
}

/// value = mantissa * 10^(-scale); always normalized (no trailing zeros in
/// the mantissa, zero has scale 0), so structural equality is value equality.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Decimal {
    mantissa: BigInt,
    scale: i64,
}

pub(crate) fn pow10(n: u64) -> BigInt {
    BigInt::from(10u8).pow(n as u32)
}

pub(crate) fn digit_count(m: &BigInt) -> i64 {
    if m.is_zero() {
        1
    } else {
        m.magnitude().to_string().len() as i64
    }
}

impl Decimal {
    pub fn new(mantissa: BigInt, scale: i64) -> Self {
        let mut d = Decimal { mantissa, scale };
        d.normalize();
        d
    }

    pub fn zero() -> Self {
        Decimal {
            mantissa: BigInt::zero(),
            scale: 0,
        }
    }

    pub fn from_bigint(i: &BigInt) -> Self {
        Decimal::new(i.clone(), 0)
    }

    pub fn from_i64(i: i64) -> Self {
        Decimal::new(BigInt::from(i), 0)
    }

    /// Same digits as Ruby's `Float#to_s` (shortest round-trip representation).
    pub fn from_f64(f: f64) -> Option<Self> {
        if !f.is_finite() {
            return None;
        }
        Decimal::parse(&format!("{:e}", f))
    }

    /// `BigDecimal(float, digits)`: the float rounded to `digits` significant digits.
    pub fn from_f64_digits(f: f64, digits: usize) -> Option<Self> {
        if !f.is_finite() || digits == 0 {
            return None;
        }
        Decimal::parse(&format!("{:.*e}", digits - 1, f))
    }

    /// Parses `[+-]digits[.digits][e[+-]digits]` (also `.5`).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let (neg, body) = match s.as_bytes().first()? {
            b'-' => (true, &s[1..]),
            b'+' => (false, &s[1..]),
            _ => (false, s),
        };
        let (num, exp) = match body.find(['e', 'E']) {
            Some(i) => (&body[..i], body[i + 1..].parse::<i64>().ok()?),
            None => (body, 0i64),
        };
        let (int_part, frac_part) = match num.find('.') {
            Some(i) => (&num[..i], &num[i + 1..]),
            None => (num, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return None;
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let digits = format!("{}{}", int_part, frac_part);
        let mut m = BigInt::parse_bytes(digits.as_bytes(), 10)?;
        if neg {
            m = -m;
        }
        Some(Decimal::new(m, frac_part.len() as i64 - exp))
    }

    fn normalize(&mut self) {
        if self.mantissa.is_zero() {
            self.scale = 0;
            return;
        }
        let ten = BigInt::from(10u8);
        loop {
            let (q, r) = self.mantissa.div_rem(&ten);
            if r.is_zero() {
                self.mantissa = q;
                self.scale -= 1;
            } else {
                break;
            }
        }
    }

    pub fn mantissa(&self) -> &BigInt {
        &self.mantissa
    }

    pub fn scale(&self) -> i64 {
        self.scale
    }

    pub fn is_zero(&self) -> bool {
        self.mantissa.is_zero()
    }

    pub fn is_negative(&self) -> bool {
        self.mantissa.is_negative()
    }

    pub fn is_positive(&self) -> bool {
        self.mantissa.is_positive()
    }

    pub fn is_integer(&self) -> bool {
        self.scale <= 0
    }

    /// `BigDecimal#exponent`
    pub fn exponent(&self) -> i64 {
        if self.is_zero() {
            0
        } else {
            digit_count(&self.mantissa) - self.scale
        }
    }

    /// `BigDecimal#n_significant_digits`
    pub fn significant_digits(&self) -> i64 {
        if self.is_zero() {
            0
        } else {
            digit_count(&self.mantissa)
        }
    }

    /// `BigDecimal#precision`
    pub fn precision(&self) -> i64 {
        if self.is_zero() {
            0
        } else {
            self.exponent().max(0) + self.scale.max(0)
        }
    }

    fn aligned(&self, other: &Decimal) -> (BigInt, BigInt, i64) {
        let s = self.scale.max(other.scale);
        let a = &self.mantissa * pow10((s - self.scale) as u64);
        let b = &other.mantissa * pow10((s - other.scale) as u64);
        (a, b, s)
    }

    pub fn add(&self, other: &Decimal) -> Decimal {
        let (a, b, s) = self.aligned(other);
        Decimal::new(a + b, s)
    }

    pub fn sub(&self, other: &Decimal) -> Decimal {
        let (a, b, s) = self.aligned(other);
        Decimal::new(a - b, s)
    }

    pub fn mul(&self, other: &Decimal) -> Decimal {
        Decimal::new(&self.mantissa * &other.mantissa, self.scale + other.scale)
    }

    pub fn neg(&self) -> Decimal {
        Decimal {
            mantissa: -&self.mantissa,
            scale: self.scale,
        }
    }

    pub fn abs(&self) -> Decimal {
        Decimal {
            mantissa: self.mantissa.abs(),
            scale: self.scale,
        }
    }

    /// `BigDecimal#/` (bigdecimal >= 3.1): rounded to
    /// `max(max(precision_a, precision_b) + 16, 32)` significant digits.
    pub fn ruby_div(&self, other: &Decimal) -> Decimal {
        let ix = (self.precision().max(other.precision()) + 16).max(32);
        self.div_significant(other, ix)
    }

    /// Quotient rounded half-up to `sig` significant digits. `other` must be non zero.
    pub fn div_significant(&self, other: &Decimal, sig: i64) -> Decimal {
        if self.is_zero() {
            return Decimal::zero();
        }
        let neg = self.is_negative() != other.is_negative();
        let ma = self.mantissa.abs();
        let mb = other.mantissa.abs();
        let mut t = sig + 2 - (self.exponent() - other.exponent());
        let k = t - self.scale + other.scale;
        let (num, den) = if k >= 0 {
            (ma * pow10(k as u64), mb)
        } else {
            (ma, mb * pow10((-k) as u64))
        };
        let mut q = num / den;
        let d = digit_count(&q);
        if d > sig {
            let drop = (d - sig) as u64;
            let p = pow10(drop);
            let half = &p / 2u8;
            let (qq, rem) = q.div_rem(&p);
            q = if rem >= half { qq + 1u8 } else { qq };
            t -= drop as i64;
        }
        Decimal::new(if neg { -q } else { q }, t)
    }

    /// `BigDecimal#/` as implemented by bigdecimal 2.0 (Ruby 2.7): the
    /// quotient keeps `9 * (W - (Ea - Eb + 1))` decimals, where `E` is the
    /// exponent and `P` the precision of each operand counted in 9-digit
    /// words and `W = max(Pa + |Ea|, Pb + |Eb|) + 1`; the last digit is
    /// rounded half-up. `other` must be non zero.
    pub fn ruby_div_v2(&self, other: &Decimal) -> Decimal {
        if self.is_zero() {
            return Decimal::zero();
        }
        let (ea, pa) = self.words();
        let (eb, pb) = other.words();
        let w = (pa + ea.abs()).max(pb + eb.abs()) + 1;
        let frac = 9 * (w - (ea - eb + 1));
        // truncated quotient (long division keeps `frac` decimals)
        let neg = self.is_negative() != other.is_negative();
        let (a, b) = (self.abs(), other.abs());
        let sig = (frac + a.exponent() - b.exponent() + 3).max(3);
        let q = a
            .div_significant_trunc(&b, sig)
            .round_to_scale(frac, Rounding::Down);
        // VpInternalRound: rounds on an *estimate* of the next word,
        // BASE * leading_word(remainder) / leading_word(divisor)
        let rem = a.sub(&q.mul(&b));
        let q = if !rem.is_zero() {
            let v = BigInt::from(1_000_000_000u64) * rem.leading_word() / b.leading_word();
            if v >= BigInt::from(500_000_000u64) {
                q.add(&Decimal::new(BigInt::from(1u8), frac))
            } else {
                q
            }
        } else {
            q
        };
        if neg {
            q.neg()
        } else {
            q
        }
    }

    /// Most significant 9-digit word (aligned to the decimal point), as BigDecimal stores it.
    fn leading_word(&self) -> BigInt {
        let (e, _) = self.words();
        // the word with exponent e holds digits 10^(9(e-1)) .. 10^(9e)-1
        let shifted = self
            .abs()
            .mul(&Decimal::new(BigInt::from(1u8), 9 * (e - 1)));
        shifted.trunc_bigint() % BigInt::from(1_000_000_000u64)
    }

    /// Quotient truncated (not rounded) to `sig` significant digits.
    fn div_significant_trunc(&self, other: &Decimal, sig: i64) -> Decimal {
        if self.is_zero() {
            return Decimal::zero();
        }
        let ma = self.mantissa.abs();
        let mb = other.mantissa.abs();
        let t = sig + 2 - (self.exponent() - other.exponent());
        let k = t - self.scale + other.scale;
        let (num, den) = if k >= 0 {
            (ma * pow10(k as u64), mb)
        } else {
            (ma, mb * pow10((-k) as u64))
        };
        Decimal::new(num / den, t)
    }

    /// (exponent, precision) in BigDecimal's internal 9-digit words.
    fn words(&self) -> (i64, i64) {
        let ceil9 = |a: i64| -((-a).div_euclid(9));
        if self.is_zero() {
            return (0, 1);
        }
        let e = ceil9(self.exponent());
        let low = if self.scale > 0 {
            -ceil9(self.scale)
        } else {
            (-self.scale).div_euclid(9)
        };
        (e, e - low)
    }

    /// `BigDecimal#%` (floored modulo, sign of the divisor).
    pub fn mod_floor(&self, other: &Decimal) -> Decimal {
        let (a, b, s) = self.aligned(other);
        Decimal::new(a.mod_floor(&b), s)
    }

    /// Rounds to `n` digits after the decimal point (`n` may be negative).
    pub(crate) fn round_to_scale(&self, n: i64, mode: Rounding) -> Decimal {
        if self.scale <= n {
            return self.clone();
        }
        let p = pow10((self.scale - n) as u64);
        let m = &self.mantissa;
        let q = match mode {
            Rounding::Floor => m.div_floor(&p),
            Rounding::Ceil => -((-m).div_floor(&p)),
            Rounding::Down => m / &p,
            Rounding::HalfUp => {
                let (q, r) = m.div_rem(&p);
                if r.abs() * 2u8 >= p {
                    if m.is_negative() {
                        q - 1u8
                    } else {
                        q + 1u8
                    }
                } else {
                    q
                }
            }
        };
        Decimal::new(q, n)
    }

    pub fn powi(&self, e: u32) -> Decimal {
        Decimal::new(self.mantissa.pow(e), self.scale * e as i64)
    }

    /// Integer part, truncated toward zero (`to_i`).
    pub fn trunc_bigint(&self) -> BigInt {
        if self.scale <= 0 {
            &self.mantissa * pow10((-self.scale) as u64)
        } else {
            &self.mantissa / pow10(self.scale as u64)
        }
    }

    pub fn to_f64(&self) -> f64 {
        format!("{}e{}", self.mantissa, -self.scale)
            .parse::<f64>()
            .unwrap_or(f64::NAN)
    }

    /// Ruby's `BigDecimal#to_s`, e.g. `0.15e1`.
    pub fn to_ruby_string(&self) -> String {
        if self.is_zero() {
            return "0.0".to_string();
        }
        let sign = if self.is_negative() { "-" } else { "" };
        format!(
            "{}0.{}e{}",
            sign,
            self.mantissa.magnitude(),
            self.exponent()
        )
    }

    /// Plain notation, like Ruby's `BigDecimal#to_s('F')`, e.g. `1.5`, `3.0`.
    pub fn to_plain_string(&self) -> String {
        let sign = if self.is_negative() { "-" } else { "" };
        let digits = self.mantissa.magnitude().to_string();
        if self.scale <= 0 {
            format!("{}{}{}.0", sign, digits, "0".repeat((-self.scale) as usize))
        } else {
            let s = self.scale as usize;
            if digits.len() > s {
                format!(
                    "{}{}.{}",
                    sign,
                    &digits[..digits.len() - s],
                    &digits[digits.len() - s..]
                )
            } else {
                format!("{}0.{}{}", sign, "0".repeat(s - digits.len()), digits)
            }
        }
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let (a, b, _) = self.aligned(other);
        a.cmp(&b)
    }
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_plain_string())
    }
}

impl FromStr for Decimal {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        Decimal::parse(s).ok_or(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        Decimal::parse(s).unwrap()
    }

    #[test]
    fn parsing_and_printing() {
        assert_eq!(d("1.50").to_ruby_string(), "0.15e1");
        assert_eq!(d("-0.001").to_ruby_string(), "-0.1e-2");
        assert_eq!(d(".5").to_plain_string(), "0.5");
        assert_eq!(d("3").to_plain_string(), "3.0");
        assert_eq!(d("1e3").to_plain_string(), "1000.0");
        assert_eq!(d("1.5E-3").to_plain_string(), "0.0015");
    }

    #[test]
    fn precision() {
        assert_eq!(d("1").precision(), 1);
        assert_eq!(d("1.1").precision(), 2);
        assert_eq!(d("3.1415").precision(), 5);
        assert_eq!(d("1e20").precision(), 21);
        assert_eq!(d("1e-20").precision(), 20);
    }

    #[test]
    fn division_like_ruby() {
        assert_eq!(
            d("1").ruby_div(&d("3")).to_ruby_string(),
            format!("0.{}e0", "3".repeat(32))
        );
        assert_eq!(
            d("2").ruby_div(&d("3")).to_ruby_string(),
            format!("0.{}7e0", "6".repeat(31))
        );
        assert_eq!(d("10").ruby_div(&d("4")), d("2.5"));
        assert_eq!(d("-7").ruby_div(&d("2")), d("-3.5"));
    }

    #[test]
    fn modulo_and_rounding() {
        assert_eq!(d("15").mod_floor(&d("8")), d("7"));
        assert_eq!(d("-7").mod_floor(&d("3")), d("2"));
        assert_eq!(d("8.75").round_to_scale(1, Rounding::HalfUp), d("8.8"));
        assert_eq!(d("-1.25").round_to_scale(1, Rounding::HalfUp), d("-1.3"));
        assert_eq!(d("1.2341").round_to_scale(3, Rounding::Ceil), d("1.235"));
        assert_eq!(d("-1.2341").round_to_scale(3, Rounding::Floor), d("-1.235"));
        assert_eq!(d("1234.5").round_to_scale(-1, Rounding::Floor), d("1230"));
    }
}

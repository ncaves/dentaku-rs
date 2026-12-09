//! Numeric tower emulating Ruby's Integer / Float / BigDecimal coercions,
//! plus Dentaku's `NumericParser` and `NumericLimits`.

use std::cmp::Ordering;
use std::sync::OnceLock;

use fancy_regex::Regex;
use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive, Zero};

use crate::decimal::Decimal;
use crate::error::{Error, Result};
use crate::value::Value;

/// `Dentaku::NumericLimits::MAX_DIGITS`
pub const MAX_DIGITS: f64 = 10_000.0;
const LOG10_2: f64 = std::f64::consts::LOG10_2;

#[derive(Clone, Debug)]
pub(crate) enum Num {
    I(BigInt),
    F(f64),
    D(Decimal),
}

impl Num {
    pub fn of(v: &Value) -> Option<Num> {
        match v {
            Value::Integer(i) => Some(Num::I(i.clone())),
            Value::Float(f) => Some(Num::F(*f)),
            Value::Decimal(d) => Some(Num::D(d.clone())),
            _ => None,
        }
    }

    pub fn into_value(self) -> Value {
        match self {
            Num::I(i) => Value::Integer(i),
            Num::F(f) => Value::Float(f),
            Num::D(d) => Value::Decimal(d),
        }
    }

    pub fn to_f64(&self) -> f64 {
        match self {
            Num::I(i) => i.to_f64().unwrap_or(if i.is_negative() {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }),
            Num::F(f) => *f,
            Num::D(d) => d.to_f64(),
        }
    }

    pub fn to_decimal(&self) -> Result<Decimal> {
        match self {
            Num::I(i) => Ok(Decimal::from_bigint(i)),
            Num::F(f) => Decimal::from_f64(*f).ok_or_else(|| {
                Error::invalid_value(format!(
                    "'{}' is not a finite number",
                    crate::value::ruby_float_to_s(*f)
                ))
            }),
            Num::D(d) => Ok(d.clone()),
        }
    }

    fn is_finite(&self) -> bool {
        !matches!(self, Num::F(f) if !f.is_finite())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
}

/// `a + b`, `a - b`, `a * b` with Ruby coercion rules.
pub(crate) fn arith(op: BinOp, a: &Num, b: &Num) -> Result<Num> {
    Ok(match (a, b) {
        (Num::I(x), Num::I(y)) => Num::I(match op {
            BinOp::Add => x + y,
            BinOp::Sub => x - y,
            BinOp::Mul => x * y,
        }),
        (Num::D(_), _) | (_, Num::D(_)) => {
            let x = a.to_decimal()?;
            let y = b.to_decimal()?;
            Num::D(match op {
                BinOp::Add => x.add(&y),
                BinOp::Sub => x.sub(&y),
                BinOp::Mul => x.mul(&y),
            })
        }
        _ => {
            let x = a.to_f64();
            let y = b.to_f64();
            Num::F(match op {
                BinOp::Add => x + y,
                BinOp::Sub => x - y,
                BinOp::Mul => x * y,
            })
        }
    })
}

/// Numeric comparison (`<=>`). `None` when a NaN is involved.
pub(crate) fn cmp(a: &Num, b: &Num) -> Option<Ordering> {
    match (a, b) {
        (Num::I(x), Num::I(y)) => Some(x.cmp(y)),
        (Num::F(x), Num::F(y)) => x.partial_cmp(y),
        (Num::F(x), other) | (other, Num::F(x)) if !x.is_finite() => {
            if x.is_nan() {
                return None;
            }
            let _ = other;
            // a finite number vs +/- infinity
            let inf_first = matches!(a, Num::F(f) if !f.is_finite());
            let ord = if *x > 0.0 {
                Ordering::Greater
            } else {
                Ordering::Less
            };
            Some(if inf_first { ord } else { ord.reverse() })
        }
        _ => {
            let x = a.to_decimal().ok()?;
            let y = b.to_decimal().ok()?;
            Some(x.cmp(&y))
        }
    }
}

/// `a ** b`
pub(crate) fn pow(a: &Num, b: &Num) -> Result<Num> {
    match (a, b) {
        (Num::I(base), Num::I(e)) => {
            if !e.is_negative() {
                Ok(Num::I(int_pow(base, e)?))
            } else {
                // Ruby returns a Rational here; we use the BigDecimal division rule.
                if base.is_zero() {
                    return Err(Error::zero_division());
                }
                let denom = int_pow(base, &(-e))?;
                Ok(Num::D(
                    Decimal::from_i64(1).ruby_div(&Decimal::from_bigint(&denom)),
                ))
            }
        }
        (Num::D(base), Num::I(e)) => decimal_pow_int(base, e),
        (Num::I(_), Num::D(e)) | (Num::D(_), Num::D(e)) if e.is_integer() => {
            let base = a.to_decimal()?;
            decimal_pow_int(&base, &e.trunc_bigint())
        }
        (Num::F(_), _) | (Num::I(_), Num::F(_)) => Ok(Num::F(a.to_f64().powf(b.to_f64()))),
        _ => {
            // BigDecimal ** non-integer: computed in floating point
            let r = a.to_f64().powf(b.to_f64());
            match Decimal::from_f64(r) {
                Some(d) => Ok(Num::D(d)),
                None => Err(Error::invalid_value(format!(
                    "Result of {} ** {} is not a finite number",
                    a.clone().into_value().to_ruby_s(),
                    b.clone().into_value().to_ruby_s()
                ))),
            }
        }
    }
}

fn int_pow(base: &BigInt, e: &BigInt) -> Result<BigInt> {
    if base.is_zero() {
        return Ok(if e.is_zero() {
            BigInt::from(1)
        } else {
            BigInt::zero()
        });
    }
    if base.abs() == BigInt::from(1) {
        let odd = (e % 2u8) != BigInt::zero();
        return Ok(if base.is_negative() && odd {
            BigInt::from(-1)
        } else {
            BigInt::from(1)
        });
    }
    let e = e.to_u32().ok_or_else(Error::too_many_digits)?;
    Ok(base.pow(e))
}

fn decimal_pow_int(base: &Decimal, e: &BigInt) -> Result<Num> {
    if base.is_zero() {
        if e.is_negative() {
            return Err(Error::zero_division());
        }
        return Ok(Num::D(if e.is_zero() {
            Decimal::from_i64(1)
        } else {
            Decimal::zero()
        }));
    }
    let abs = e.abs().to_u32().ok_or_else(Error::too_many_digits)?;
    let p = base.powi(abs);
    if e.is_negative() {
        Ok(Num::D(Decimal::from_i64(1).ruby_div(&p)))
    } else {
        Ok(Num::D(p))
    }
}

/// `NumericLimits.digits`
pub(crate) fn digits(v: &Value) -> f64 {
    match v {
        Value::Integer(i) => (i.bits() as f64 * LOG10_2).ceil(),
        Value::Decimal(d) => d.exponent().max(d.significant_digits()) as f64,
        _ => 0.0,
    }
}

/// `NumericLimits.check!`
pub(crate) fn check_limits(v: &Value) -> Result<()> {
    check_digits(digits(v))
}

pub(crate) fn check_digits(count: f64) -> Result<()> {
    if count > MAX_DIGITS {
        Err(Error::too_many_digits())
    } else {
        Ok(())
    }
}

/// `NumericLimits.check_power!`
pub(crate) fn check_power(base: &Value, exponent: &Value) -> Result<()> {
    let magnitude = match base {
        Value::Integer(i) => {
            if i.is_zero() || i.abs() == BigInt::from(1) {
                return Ok(());
            }
            match i.abs().to_f64() {
                Some(f) if f.is_finite() => f.log10(),
                _ => digits(base),
            }
        }
        Value::Decimal(d) => {
            if d.is_zero() || d.abs() == Decimal::from_i64(1) {
                return Ok(());
            }
            digits(base)
        }
        _ => return Ok(()),
    };
    let exp = match Num::of(exponent) {
        Some(n) => n.to_f64().abs(),
        None => return Ok(()),
    };
    check_digits(magnitude * exp)
}

/// `NumericLimits.check_shift!`
pub(crate) fn check_shift(value: &BigInt, bits: &BigInt) -> Result<()> {
    if value.is_zero() || !bits.is_positive() {
        return Ok(());
    }
    let b = bits.to_f64().unwrap_or(f64::INFINITY);
    check_digits((value.bits() as f64 + b) * LOG10_2)
}

fn numeric_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)^-?(?:(?:(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)(?:e[+\-]?[0-9]+)?)\b|0x[0-9a-f]+\b)$",
        )
        .expect("valid regex")
    })
}

/// `NumericParser.parse_numeric_string`: decimal when it has `.`/`e`, integer otherwise.
pub(crate) fn parse_numeric_string(raw: &str) -> Option<Value> {
    if raw.contains(['.', 'e', 'E']) {
        Decimal::parse(raw).map(Value::Decimal)
    } else {
        BigInt::parse_bytes(raw.as_bytes(), 10).map(Value::Integer)
    }
}

pub(crate) fn parse_hexadecimal_string(raw: &str) -> Option<Value> {
    BigInt::parse_bytes(raw.get(2..)?.as_bytes(), 16).map(Value::Integer)
}

/// `NumericParser.parse_string`: numeric strings (incl. negative and hex) or `None`.
pub(crate) fn parse_string(raw: &str) -> Option<Value> {
    if !numeric_regex().is_match(raw).unwrap_or(false) {
        return None;
    }
    let negative = raw.starts_with('-');
    let number = if negative { &raw[1..] } else { raw };
    let value = if number.len() > 1 && (number.starts_with("0x") || number.starts_with("0X")) {
        parse_hexadecimal_string(number)?
    } else {
        parse_numeric_string(number)?
    };
    if negative {
        Some(negate(value))
    } else {
        Some(value)
    }
}

fn negate(v: Value) -> Value {
    match v {
        Value::Integer(i) => Value::Integer(-i),
        Value::Decimal(d) => Value::Decimal(d.neg()),
        Value::Float(f) => Value::Float(-f),
        other => other,
    }
}

/// `NumericParser.ensure_numeric!`
pub(crate) fn ensure_numeric(v: &Value) -> Result<Value> {
    match v {
        Value::Integer(_) | Value::Float(_) | Value::Decimal(_) => {
            check_limits(v)?;
            Ok(v.clone())
        }
        Value::String(s) => match parse_string(s) {
            Some(n) => {
                check_limits(&n)?;
                Ok(n)
            }
            None => Err(not_coercible(v)),
        },
        _ => Err(not_coercible(v)),
    }
}

fn not_coercible(v: &Value) -> Error {
    let shown = if v.truthy() {
        v.to_ruby_s()
    } else {
        v.ruby_class().to_string()
    };
    Error::incompatible(format!("'{}' is not coercible to numeric", shown))
}

/// Ruby `to_i` of an already numeric value.
pub(crate) fn to_i64(v: &Value) -> Result<i64> {
    let i = match v {
        Value::Integer(i) => i.clone(),
        Value::Decimal(d) => d.trunc_bigint(),
        Value::Float(f) => crate::value::bigint_from_f64(*f)
            .ok_or_else(|| Error::invalid_value(crate::value::ruby_float_to_s(*f)))?,
        other => return Err(not_coercible(other)),
    };
    i.to_i64().ok_or_else(Error::too_many_digits)
}

/// Generic `a <op> b` on values that are already numbers (used by functions).
pub(crate) fn add_values(a: &Value, b: &Value) -> Result<Value> {
    binop_values(BinOp::Add, a, b)
}

pub(crate) fn binop_values(op: BinOp, a: &Value, b: &Value) -> Result<Value> {
    match (Num::of(a), Num::of(b)) {
        (Some(x), Some(y)) => Ok(arith(op, &x, &y)?.into_value()),
        _ => Err(Error::incompatible(format!(
            "{} can't be coerced into {}",
            b.ruby_class(),
            a.ruby_class()
        ))),
    }
}

pub(crate) fn num_is_finite(v: &Value) -> bool {
    Num::of(v).map_or(true, |n| n.is_finite())
}

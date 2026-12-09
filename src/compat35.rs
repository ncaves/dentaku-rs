//! Semantics of dentaku 3.5.x running on Ruby 2.7 (bigdecimal 2.0), used by
//! [`crate::Dialect::Dentaku35`]. Differences with 4.x handled here:
//!
//! * `Arithmetic#cast` converts operands through their `to_s`: plain floats
//!   (`1.5`) become `BigDecimal("1.5")`, numeric strings are parsed, anything
//!   else is left alone (no numeric limits, no finiteness checks).
//! * Float operands meeting a BigDecimal are coerced with 16 significant
//!   digits (`DBL_DIG + 1`), and division follows bigdecimal 2.0's rule.
//! * `Function.numeric` only accepts plain decimal strings.
//! * `ROUNDUP`/`ROUNDDOWN` compute through floats (`10.0 ** precision`).

use std::sync::OnceLock;

use fancy_regex::Regex;
use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive, Zero};

use crate::decimal::{Decimal, Rounding};
use crate::error::{Error, ErrorKind, Result};
use crate::num::{BinOp, Num};
use crate::value::{ruby_float_to_s, Value};

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid regex"))
}

fn decimal_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^-?[0-9]*\.[0-9]+$")
}

fn integer_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^-?[0-9]+$")
}

fn format_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^-?[0-9]*(\.[0-9]+)?$")
}

fn function_numeric_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^-?[0-9]*\.?[0-9]+$")
}

fn is(re: &Regex, s: &str) -> bool {
    re.is_match(s).unwrap_or(false)
}

/// A Ruby exception that is not a `Dentaku::Error` (NoMethodError, TypeError...).
pub(crate) fn runtime(class: &str, message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Runtime(class.to_string()), message)
}

/// Ruby's `to_s` for the values `numeric` inspects.
fn to_s(v: &Value) -> String {
    v.to_ruby_s()
}

/// `Arithmetic#numeric`: `DECIMAL` strings → BigDecimal, `INTEGER` → to_i, else as is.
fn numeric_by_to_s(v: &Value) -> Value {
    let s = to_s(v);
    if is(decimal_re(), &s) {
        match Decimal::parse(&s) {
            Some(d) => Value::Decimal(d),
            None => v.clone(),
        }
    } else if is(integer_re(), &s) {
        match s.parse::<BigInt>() {
            Ok(i) => Value::Integer(i),
            Err(_) => v.clone(),
        }
    } else {
        v.clone()
    }
}

fn responds_to(v: &Value, op: &str) -> bool {
    match v {
        Value::Integer(_) | Value::Float(_) | Value::Decimal(_) => true,
        Value::String(_) => matches!(op, "+" | "*" | "%"),
        Value::Array(_) => matches!(op, "+" | "-" | "*"),
        Value::Date(_) | Value::DateTime(_) => matches!(op, "+" | "-"),
        _ => false,
    }
}

/// `Arithmetic#cast` (validate + numeric)
pub(crate) fn cast(v: &Value, op: &str, class: &str) -> Result<Value> {
    match v {
        Value::String(s) => {
            if s.is_empty() || !is(format_re(), s) {
                return Err(Error::invalid_value(format!(
                    "String input '{}' is not coercible to numeric",
                    s
                )));
            }
        }
        other => {
            if !responds_to(other, op) {
                return Err(Error::invalid_operator(class, op));
            }
        }
    }
    Ok(numeric_by_to_s(v))
}

/// `BigDecimal(val.to_s, Float::DIG + 1)` (`Arithmetic#decimal`).
pub(crate) fn decimal(v: &Value) -> Option<Decimal> {
    match v {
        Value::Integer(i) => Some(Decimal::from_bigint(i)),
        Value::Decimal(d) => Some(d.clone()),
        Value::Float(f) => Decimal::parse(&ruby_float_to_s(*f)),
        Value::String(s) => Decimal::parse(s),
        _ => None,
    }
}

/// Float coerced into a BigDecimal operation: 16 significant digits.
fn float_to_decimal(f: f64) -> Result<Decimal> {
    if f == 0.0 {
        return Ok(Decimal::zero());
    }
    Decimal::from_f64_digits(f, 16).ok_or_else(|| runtime("FloatDomainError", ruby_float_to_s(f)))
}

fn to_dec(n: &Num) -> Result<Decimal> {
    match n {
        Num::F(f) => float_to_decimal(*f),
        other => other.to_decimal(),
    }
}

/// `a + b`, `a - b`, `a * b` with Ruby 2.7 coercions.
pub(crate) fn arith(op: BinOp, a: &Value, b: &Value) -> Result<Value> {
    let (x, y) = match (Num::of(a), Num::of(b)) {
        (Some(x), Some(y)) => (x, y),
        _ => return non_numeric(op, a, b),
    };
    Ok(match (&x, &y) {
        (Num::I(p), Num::I(q)) => Value::Integer(match op {
            BinOp::Add => p + q,
            BinOp::Sub => p - q,
            BinOp::Mul => p * q,
        }),
        (Num::D(_), _) | (_, Num::D(_)) => {
            let (p, q) = (to_dec(&x)?, to_dec(&y)?);
            Value::Decimal(match op {
                BinOp::Add => p.add(&q),
                BinOp::Sub => p.sub(&q),
                BinOp::Mul => p.mul(&q),
            })
        }
        _ => {
            let (p, q) = (x.to_f64(), y.to_f64());
            Value::Float(match op {
                BinOp::Add => p + q,
                BinOp::Sub => p - q,
                BinOp::Mul => p * q,
            })
        }
    })
}

fn non_numeric(op: BinOp, a: &Value, b: &Value) -> Result<Value> {
    match (op, a, b) {
        (BinOp::Add, Value::Array(x), Value::Array(y)) => {
            let mut out = x.clone();
            out.extend(y.iter().cloned());
            Ok(Value::Array(out))
        }
        (BinOp::Sub, Value::Array(x), Value::Array(y)) => Ok(Value::Array(
            x.iter()
                .filter(|v| !y.iter().any(|w| w.ruby_eq(v)))
                .cloned()
                .collect(),
        )),
        (BinOp::Add, Value::String(x), Value::String(y)) => {
            Ok(Value::String(format!("{}{}", x, y)))
        }
        _ => Err(Error::incompatible(format!(
            "{} can't be coerced into {}",
            b.ruby_class(),
            a.ruby_class()
        ))),
    }
}

/// `left / right` and `left % right` of `Division`/`Modulo`.
pub(crate) fn div_or_mod(divide: bool, left: &Value, right: &Value, class: &str) -> Result<Value> {
    let sym = if divide { "/" } else { "%" };
    let r = cast(right, sym, class)?;
    let r = match decimal(&r) {
        Some(d) => d,
        None => {
            return Err(runtime(
                "NoMethodError",
                format!("undefined method `zero?' for {}", r.inspect()),
            ))
        }
    };
    if r.is_zero() {
        return Err(Error::zero_division());
    }
    let l = cast(left, sym, class)?;
    let l = match Num::of(&l) {
        Some(n) => to_dec(&n)?,
        None => {
            return Err(runtime(
                "NoMethodError",
                format!("undefined method `{}' for {}", sym, l.inspect()),
            ))
        }
    };
    Ok(Value::Decimal(if divide {
        l.ruby_div_v2(&r)
    } else {
        l.mod_floor(&r)
    }))
}

/// `a ** b`
pub(crate) fn pow(a: &Value, b: &Value) -> Result<Value> {
    let (x, y) = match (Num::of(a), Num::of(b)) {
        (Some(x), Some(y)) => (x, y),
        _ => {
            return Err(Error::invalid_operator(
                "Dentaku::AST::Exponentiation",
                "**",
            ))
        }
    };
    match (&x, &y) {
        (Num::I(base), Num::I(e)) if !e.is_negative() => {
            let e = e
                .to_u32()
                .ok_or_else(|| runtime("ArgumentError", "exponent too large"))?;
            Ok(Value::Integer(base.pow(e)))
        }
        (Num::I(base), Num::I(e)) => {
            // Ruby returns a Rational
            if base.is_zero() {
                return Err(runtime("ZeroDivisionError", "divided by 0"));
            }
            let e = e
                .abs()
                .to_u32()
                .ok_or_else(|| runtime("ArgumentError", "exponent too large"))?;
            Ok(Value::Decimal(
                Decimal::from_i64(1).ruby_div_v2(&Decimal::from_bigint(&base.pow(e))),
            ))
        }
        (Num::D(base), Num::I(e)) => {
            let n = e
                .abs()
                .to_u32()
                .ok_or_else(|| runtime("ArgumentError", "exponent too large"))?;
            let p = base.powi(n);
            Ok(Value::Decimal(if e.is_negative() {
                Decimal::from_i64(1).ruby_div_v2(&p)
            } else {
                p
            }))
        }
        (Num::F(_), _) | (Num::I(_), Num::F(_)) => Ok(Value::Float(x.to_f64().powf(y.to_f64()))),
        _ => {
            let r = x.to_f64().powf(y.to_f64());
            Ok(Decimal::from_f64(r)
                .map(Value::Decimal)
                .unwrap_or(Value::Float(r)))
        }
    }
}

/// `cast(x) * 0.01`
pub(crate) fn percentage(v: &Value) -> Result<Value> {
    let c = cast(v, "%", "Dentaku::AST::Percentage")?;
    arith(BinOp::Mul, &c, &Value::Float(0.01))
}

/// `cast(x) * -1`
pub(crate) fn negation(v: &Value) -> Result<Value> {
    let c = cast(v, "*", "Dentaku::AST::Negation")?;
    arith(BinOp::Mul, &c, &Value::from(-1))
}

/// `Comparator#cast`
pub(crate) fn comparator_cast(v: Value) -> Value {
    if let Value::String(s) = &v {
        if is(decimal_re(), s) || is(integer_re(), s) {
            if let Some(d) = Decimal::parse(s) {
                return if d.is_integer() {
                    Value::Integer(d.trunc_bigint())
                } else {
                    Value::Decimal(d)
                };
            }
        }
    }
    v
}

/// `Dentaku::AST::Function.numeric`
pub(crate) fn function_numeric(v: &Value) -> Result<Value> {
    match v {
        Value::Integer(_) | Value::Float(_) | Value::Decimal(_) => Ok(v.clone()),
        Value::String(s) if is(function_numeric_re(), s) => {
            if s.contains('.') {
                Decimal::parse(s)
                    .map(Value::Decimal)
                    .ok_or_else(|| not_coercible(v))
            } else {
                s.parse::<BigInt>()
                    .map(Value::Integer)
                    .map_err(|_| not_coercible(v))
            }
        }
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

/// `ROUNDUP` / `ROUNDDOWN` of dentaku 3.5:
/// `(numeric * 10.0**p).ceil / 10.0**p`, integer when `p <= 0`.
pub(crate) fn directed_rounding(numeric: &Value, precision: &Value, ceil: bool) -> Result<Value> {
    let precision = if precision.is_nil() {
        Value::from(0)
    } else {
        precision.clone()
    };
    let p = crate::num::to_i64(&function_numeric(&precision)?)?;
    let tens = 10f64.powf(p as f64);
    let x = function_numeric(numeric)?;
    let product = arith(BinOp::Mul, &x, &Value::Float(tens))?;
    let whole: BigInt = match &product {
        Value::Integer(i) => i.clone(),
        Value::Float(f) => {
            let r = if ceil { f.ceil() } else { f.floor() };
            crate::value::bigint_from_f64(r)
                .ok_or_else(|| runtime("FloatDomainError", ruby_float_to_s(*f)))?
        }
        Value::Decimal(d) => d
            .round_to_scale(
                0,
                if ceil {
                    Rounding::Ceil
                } else {
                    Rounding::Floor
                },
            )
            .trunc_bigint(),
        _ => BigInt::zero(),
    };
    let result = whole.to_f64().unwrap_or(f64::NAN) / tens;
    if p <= 0 {
        let i = crate::value::bigint_from_f64(result)
            .ok_or_else(|| runtime("FloatDomainError", ruby_float_to_s(result)))?;
        Ok(Value::Integer(i))
    } else {
        Ok(Value::Float(result))
    }
}

/// `sum / BigDecimal(n)` in `AVG`
pub(crate) fn average(sum: &Value, n: usize) -> Result<Value> {
    let total = match Num::of(sum) {
        Some(x) => to_dec(&x)?,
        None => return Err(not_coercible(sum)),
    };
    Ok(Value::Decimal(
        total.ruby_div_v2(&Decimal::from_i64(n as i64)),
    ))
}

//! Dynamic values flowing through formulas (the Ruby objects Dentaku works with).

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::fmt;

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone, Utc};
use indexmap::IndexMap;
use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive};

use crate::decimal::Decimal;
use crate::num::Num;

/// A runtime value. Numbers keep Ruby's three numeric classes, because the
/// result type matters: `Integer` op `Integer` stays an integer, anything
/// touching a `BigDecimal` becomes a decimal, floats otherwise.
#[derive(Clone, Debug)]
pub enum Value {
    Nil,
    Bool(bool),
    /// Ruby `Integer` (arbitrary precision)
    Integer(BigInt),
    /// Ruby `BigDecimal` (literals with a dot or exponent, divisions, ...)
    Decimal(Decimal),
    /// Ruby `Float` (math functions, percentages of integers, ...)
    Float(f64),
    String(String),
    Array(Vec<Value>),
    Hash(IndexMap<String, Value>),
    Date(NaiveDate),
    DateTime(DateTime<FixedOffset>),
    /// Result of `DURATION(n, unit)`
    Duration(Duration),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurationUnit {
    Year,
    Month,
    Day,
}

#[derive(Clone, Debug)]
pub struct Duration {
    pub value: Box<Value>,
    pub unit: DurationUnit,
}

impl PartialEq for Duration {
    fn eq(&self, other: &Self) -> bool {
        self.unit == other.unit && self.value.ruby_eq(&other.value)
    }
}

impl Value {
    pub fn is_nil(&self) -> bool {
        matches!(self, Value::Nil)
    }

    /// Ruby truthiness: everything except `nil` and `false`.
    pub fn truthy(&self) -> bool {
        !matches!(self, Value::Nil | Value::Bool(false))
    }

    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            Value::Integer(_) | Value::Decimal(_) | Value::Float(_)
        )
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_hash(&self) -> Option<&IndexMap<String, Value>> {
        match self {
            Value::Hash(h) => Some(h),
            _ => None,
        }
    }

    /// Numeric value as `f64` (like Ruby's `to_f`).
    pub fn as_f64(&self) -> Option<f64> {
        Num::of(self).map(|n| n.to_f64())
    }

    /// Numeric value truncated to `i64` (like Ruby's `to_i`).
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Integer(i) => i.to_i64(),
            Value::Decimal(d) => d.trunc_bigint().to_i64(),
            Value::Float(f) if f.is_finite() => Some(f.trunc() as i64),
            _ => None,
        }
    }

    pub fn as_decimal(&self) -> Option<Decimal> {
        match self {
            Value::Integer(i) => Some(Decimal::from_bigint(i)),
            Value::Decimal(d) => Some(d.clone()),
            Value::Float(f) => Decimal::from_f64(*f),
            _ => None,
        }
    }

    /// Build a hash value from `(key, value)` pairs.
    pub fn hash<K: Into<String>, V: Into<Value>>(pairs: impl IntoIterator<Item = (K, V)>) -> Value {
        Value::Hash(
            pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        )
    }

    /// Name of the equivalent Ruby class (used in error messages).
    pub fn ruby_class(&self) -> &'static str {
        match self {
            Value::Nil => "NilClass",
            Value::Bool(true) => "TrueClass",
            Value::Bool(false) => "FalseClass",
            Value::Integer(_) => "Integer",
            Value::Decimal(_) => "BigDecimal",
            Value::Float(_) => "Float",
            Value::String(_) => "String",
            Value::Array(_) => "Array",
            Value::Hash(_) => "Hash",
            Value::Date(_) => "Date",
            Value::DateTime(_) => "DateTime",
            Value::Duration(_) => "Dentaku::AST::Duration::Value",
        }
    }

    /// Ruby's `to_s` of the value (what string functions like CONCAT see).
    pub fn to_ruby_s(&self) -> String {
        match self {
            Value::Nil => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Integer(i) => i.to_string(),
            Value::Decimal(d) => d.to_ruby_string(),
            Value::Float(f) => ruby_float_to_s(*f),
            Value::String(s) => s.clone(),
            Value::Array(_) | Value::Hash(_) => self.inspect(),
            Value::Date(d) => d.format("%Y-%m-%d").to_string(),
            Value::DateTime(dt) => dt.format("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            Value::Duration(d) => format!(
                "#<Dentaku::AST::Duration::Value {} {:?}>",
                d.value.inspect(),
                d.unit
            ),
        }
    }

    /// Ruby's `inspect` of the value.
    pub fn inspect(&self) -> String {
        match self {
            Value::Nil => "nil".to_string(),
            Value::String(s) => {
                let mut out = String::with_capacity(s.len() + 2);
                out.push('"');
                for c in s.chars() {
                    match c {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\t' => out.push_str("\\t"),
                        '\r' => out.push_str("\\r"),
                        c => out.push(c),
                    }
                }
                out.push('"');
                out
            }
            Value::Array(a) => format!(
                "[{}]",
                a.iter().map(|v| v.inspect()).collect::<Vec<_>>().join(", ")
            ),
            Value::Hash(h) => {
                if h.is_empty() {
                    "{}".to_string()
                } else {
                    let items: Vec<String> = h
                        .iter()
                        .map(|(k, v)| {
                            format!("{} => {}", Value::String(k.clone()).inspect(), v.inspect())
                        })
                        .collect();
                    format!("{{{}}}", items.join(", "))
                }
            }
            Value::Date(d) => format!("#<Date: {}>", d.format("%Y-%m-%d")),
            Value::DateTime(dt) => format!("#<DateTime: {}>", dt.format("%Y-%m-%dT%H:%M:%S%:z")),
            other => other.to_ruby_s(),
        }
    }

    /// Ruby `==` semantics (`1 == 1.0`, `BigDecimal("2") == 2`, arrays and
    /// hashes compared element-wise, dates by instant).
    pub fn ruby_eq(&self, other: &Value) -> bool {
        if let (Some(a), Some(b)) = (Num::of(self), Num::of(other)) {
            return crate::num::cmp(&a, &b) == Some(Ordering::Equal);
        }
        match (self, other) {
            (Value::Nil, Value::Nil) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.ruby_eq(y))
            }
            (Value::Hash(a), Value::Hash(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| b.get(k).is_some_and(|w| v.ruby_eq(w)))
            }
            (Value::Duration(a), Value::Duration(b)) => a == b,
            _ => match (
                crate::datetime::instant(self),
                crate::datetime::instant(other),
            ) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            },
        }
    }

    /// Converts to a `serde_json::Value` (decimals become JSON numbers).
    #[cfg(feature = "json")]
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as J;
        match self {
            Value::Nil => J::Null,
            Value::Bool(b) => J::Bool(*b),
            Value::Integer(i) => match i.to_i64() {
                Some(n) => J::from(n),
                None => i
                    .to_string()
                    .parse::<serde_json::Number>()
                    .map(J::Number)
                    .unwrap_or(J::Null),
            },
            Value::Decimal(d) => d
                .to_plain_string()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(J::Number)
                .unwrap_or(J::Null),
            Value::Float(f) => serde_json::Number::from_f64(*f)
                .map(J::Number)
                .unwrap_or(J::Null),
            Value::String(s) => J::String(s.clone()),
            Value::Array(a) => J::Array(a.iter().map(|v| v.to_json()).collect()),
            Value::Hash(h) => J::Object(h.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
            Value::Date(_) | Value::DateTime(_) | Value::Duration(_) => J::String(self.to_ruby_s()),
        }
    }
}

/// Ruby's `Float#to_s`.
pub(crate) fn ruby_float_to_s(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.to_string();
    }
    let s = format!("{:e}", f);
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i64 = exp.parse().unwrap_or(0);
    let sign = if mant.starts_with('-') { "-" } else { "" };
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let decpt = exp + 1;
    if decpt > 0 && decpt <= 16 {
        let d = decpt as usize;
        if digits.len() <= d {
            format!("{}{}{}.0", sign, digits, "0".repeat(d - digits.len()))
        } else {
            format!("{}{}.{}", sign, &digits[..d], &digits[d..])
        }
    } else if decpt <= 0 && decpt > -4 {
        format!("{}0.{}{}", sign, "0".repeat((-decpt) as usize), digits)
    } else {
        let rest = if digits.len() > 1 { &digits[1..] } else { "0" };
        let e = decpt - 1;
        format!(
            "{}{}.{}e{}{:02}",
            sign,
            &digits[..1],
            rest,
            if e < 0 { "-" } else { "+" },
            e.abs()
        )
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        self.ruby_eq(other)
    }
}

/// Human friendly output: like Ruby's `to_s`, except decimals are printed in
/// plain notation (`3.5` instead of `0.35e1`) and `nil` as `nil`.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Nil => f.write_str("nil"),
            Value::Decimal(d) => f.write_str(&d.to_plain_string()),
            other => f.write_str(&other.to_ruby_s()),
        }
    }
}

macro_rules! from_int {
    ($($t:ty),*) => {
        $(impl From<$t> for Value {
            fn from(v: $t) -> Self { Value::Integer(BigInt::from(v)) }
        })*
    };
}
from_int!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Float(v)
    }
}

impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Value::Float(v as f64)
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::String(v.to_string())
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::String(v)
    }
}

impl From<&String> for Value {
    fn from(v: &String) -> Self {
        Value::String(v.clone())
    }
}

impl From<BigInt> for Value {
    fn from(v: BigInt) -> Self {
        Value::Integer(v)
    }
}

impl From<Decimal> for Value {
    fn from(v: Decimal) -> Self {
        Value::Decimal(v)
    }
}

impl From<NaiveDate> for Value {
    fn from(v: NaiveDate) -> Self {
        Value::Date(v)
    }
}

impl From<DateTime<FixedOffset>> for Value {
    fn from(v: DateTime<FixedOffset>) -> Self {
        Value::DateTime(v)
    }
}

impl From<DateTime<Utc>> for Value {
    fn from(v: DateTime<Utc>) -> Self {
        Value::DateTime(v.with_timezone(&FixedOffset::east_opt(0).expect("valid offset")))
    }
}

impl From<()> for Value {
    fn from(_: ()) -> Self {
        Value::Nil
    }
}

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(v: Vec<T>) -> Self {
        Value::Array(v.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        v.map_or(Value::Nil, Into::into)
    }
}

impl<K: Into<String>, V: Into<Value>> From<IndexMap<K, V>> for Value {
    fn from(v: IndexMap<K, V>) -> Self {
        Value::Hash(v.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
    }
}

impl<K: Into<String>, V: Into<Value>> From<HashMap<K, V>> for Value {
    fn from(v: HashMap<K, V>) -> Self {
        Value::Hash(v.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
    }
}

impl<K: Into<String>, V: Into<Value>> From<BTreeMap<K, V>> for Value {
    fn from(v: BTreeMap<K, V>) -> Self {
        Value::Hash(v.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
    }
}

#[cfg(feature = "json")]
impl From<serde_json::Value> for Value {
    fn from(v: serde_json::Value) -> Self {
        use serde_json::Value as J;
        match v {
            J::Null => Value::Nil,
            J::Bool(b) => Value::Bool(b),
            J::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Value::Integer(BigInt::from(i))
                } else if let Some(u) = n.as_u64() {
                    Value::Integer(BigInt::from(u))
                } else {
                    Value::Float(n.as_f64().unwrap_or(f64::NAN))
                }
            }
            J::String(s) => Value::String(s),
            J::Array(a) => Value::Array(a.into_iter().map(Value::from).collect()),
            J::Object(o) => Value::Hash(o.into_iter().map(|(k, v)| (k, Value::from(v))).collect()),
        }
    }
}

#[cfg(feature = "json")]
impl From<&serde_json::Value> for Value {
    fn from(v: &serde_json::Value) -> Self {
        Value::from(v.clone())
    }
}

/// Helper used by From impls that need a float -> BigInt conversion.
pub(crate) fn bigint_from_f64(f: f64) -> Option<BigInt> {
    if f.is_finite() {
        BigInt::from_f64(f.trunc())
    } else {
        None
    }
}

/// Convenience to build a local `DateTime` (like Ruby's `Time.local`).
pub fn local_datetime(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> Option<Value> {
    let naive = NaiveDate::from_ymd_opt(y, m, d)?.and_hms_opt(h, min, s)?;
    let local = chrono::Local.from_local_datetime(&naive).earliest()?;
    Some(Value::DateTime(local.fixed_offset()))
}

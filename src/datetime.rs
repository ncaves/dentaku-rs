//! Date literals and `Dentaku::DateArithmetic`.

use std::cmp::Ordering;
use std::sync::OnceLock;

use chrono::{
    DateTime, Duration as ChronoDuration, FixedOffset, Local, Months, NaiveDate, NaiveDateTime,
    Offset, TimeZone,
};
use fancy_regex::Regex;
use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive};

use crate::decimal::{Decimal, Rounding};
use crate::error::{Error, Result};
use crate::num::Num;
use crate::value::{Duration, DurationUnit, Value};

fn capture_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)([0-9]{2}(?:[0-9]{2})?)-([0-9]{1,2})-([0-9]{1,2})(?:[ |T]([0-9]{1,2}):([0-9]{1,2}):([0-9]{1,2})(\.[0-9]*)?)? ?(Z|([+\-])([0-9]{2}):?([0-9]{2}))?(?![0-9])",
        )
        .expect("valid regex")
    })
}

/// Whether a string contains something that looks like a date (`val =~ DATE_TIME_REGEXP`).
pub(crate) fn matches_datetime(s: &str) -> bool {
    capture_regex().is_match(s).unwrap_or(false)
}

/// Ruby `Time.parse(raw).to_datetime` for strings matching `DATE_TIME_REGEXP`.
/// Without an explicit zone the local time zone is used, like Ruby.
pub(crate) fn parse_time(s: &str) -> Result<DateTime<FixedOffset>> {
    let fail = || Error::invalid_value(format!("argument out of range: '{}'", s));
    let caps = capture_regex()
        .captures(s)
        .ok()
        .flatten()
        .ok_or_else(fail)?;
    let num =
        |i: usize| -> Option<u32> { caps.get(i).and_then(|m| m.as_str().parse::<u32>().ok()) };

    let year_str = caps.get(1).ok_or_else(fail)?.as_str();
    let mut year: i32 = year_str.parse().map_err(|_| fail())?;
    if year_str.len() == 2 {
        year += if year >= 69 { 1900 } else { 2000 };
    }
    let month = num(2).ok_or_else(fail)?;
    let day = num(3).ok_or_else(fail)?;
    let (hour, min, sec) = (
        num(4).unwrap_or(0),
        num(5).unwrap_or(0),
        num(6).unwrap_or(0),
    );
    let nanos: u32 = match caps.get(7) {
        Some(m) if m.as_str().len() > 1 => {
            let frac = &m.as_str()[1..];
            let mut digits: String = frac.chars().take(9).collect();
            while digits.len() < 9 {
                digits.push('0');
            }
            digits.parse().unwrap_or(0)
        }
        _ => 0,
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 24 || min > 59 || sec > 60 {
        return Err(fail());
    }
    // Ruby's Time rolls over invalid days of month (Feb 30 -> Mar 1).
    let date = NaiveDate::from_ymd_opt(year, month, 1).ok_or_else(fail)?
        + ChronoDuration::days(day as i64 - 1);
    let naive = date.and_hms_nano_opt(0, 0, 0, nanos).ok_or_else(fail)?
        + ChronoDuration::seconds(hour as i64 * 3600 + min as i64 * 60 + sec as i64);

    let offset = match caps.get(8) {
        None => None,
        Some(z) if z.as_str().eq_ignore_ascii_case("z") => Some(0),
        Some(_) => {
            let sign = if caps.get(9).map(|m| m.as_str()) == Some("-") {
                -1
            } else {
                1
            };
            let oh = num(10).unwrap_or(0) as i32;
            let om = num(11).unwrap_or(0) as i32;
            Some(sign * (oh * 3600 + om * 60))
        }
    };
    match offset {
        Some(secs) => {
            let tz = FixedOffset::east_opt(secs).ok_or_else(fail)?;
            tz.from_local_datetime(&naive).single().ok_or_else(fail)
        }
        None => local(&naive).ok_or_else(fail),
    }
}

fn local(naive: &NaiveDateTime) -> Option<DateTime<FixedOffset>> {
    let dt = Local.from_local_datetime(naive).earliest()?;
    let off = dt.offset().fix();
    Some(dt.with_timezone(&off))
}

/// Instant used for comparing dates: `Date` is midnight UTC (Ruby's `ajd`).
pub(crate) fn instant(v: &Value) -> Option<DateTime<FixedOffset>> {
    let utc = FixedOffset::east_opt(0)?;
    match v {
        Value::Date(d) => utc.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).single(),
        Value::DateTime(dt) => Some(*dt),
        _ => None,
    }
}

pub(crate) fn compare(a: &Value, b: &Value) -> Option<Ordering> {
    Some(instant(a)?.cmp(&instant(b)?))
}

/// `datetime?(val)` in `Dentaku::AST::Arithmetic`.
pub(crate) fn is_datetime(v: &Value) -> bool {
    match v {
        Value::Date(_) | Value::DateTime(_) => true,
        Value::String(s) => matches_datetime(s),
        _ => false,
    }
}

fn base(v: &Value) -> Result<Value> {
    match v {
        Value::Date(_) | Value::DateTime(_) => Ok(v.clone()),
        Value::String(s) => Ok(Value::DateTime(parse_time(s)?)),
        other => Err(Error::incompatible(format!(
            "{} is not compatible with Date",
            other.ruby_class()
        ))),
    }
}

fn not_coercible(v: &Value) -> Error {
    let shown = if v.truthy() {
        v.to_ruby_s()
    } else {
        v.ruby_class().to_string()
    };
    Error::incompatible(format!("'{}' is not coercible for date arithmetic", shown))
}

/// `DateArithmetic.new(left).add(right)`
pub(crate) fn date_add(left: &Value, right: &Value) -> Result<Value> {
    let b = base(left)?;
    match right {
        Value::Integer(_) | Value::Float(_) | Value::Decimal(_) => add_days(&b, right),
        Value::Duration(d) => change(&b, d, false),
        other => Err(not_coercible(other)),
    }
}

/// `DateArithmetic.new(left).sub(right)`
pub(crate) fn date_sub(left: &Value, right: &Value) -> Result<Value> {
    let b = base(left)?;
    match right {
        Value::Integer(_) | Value::Float(_) | Value::Decimal(_) => {
            let neg = crate::num::binop_values(crate::num::BinOp::Mul, right, &Value::from(-1))?;
            add_days(&b, &neg)
        }
        Value::Date(_) | Value::DateTime(_) => difference(&b, right),
        Value::Duration(d) => change(&b, d, true),
        Value::String(s) if matches_datetime(s) => difference(&b, &Value::DateTime(parse_time(s)?)),
        other => Err(not_coercible(other)),
    }
}

/// `a - b` for two dates: number of days (Ruby returns a Rational).
fn difference(a: &Value, b: &Value) -> Result<Value> {
    if let (Value::Date(x), Value::Date(y)) = (a, b) {
        return Ok(Value::from((*x - *y).num_days()));
    }
    let (x, y) = match (instant(a), instant(b)) {
        (Some(x), Some(y)) => (x, y),
        _ => return Err(not_coercible(b)),
    };
    let delta = x.signed_duration_since(y);
    let secs = delta.num_seconds();
    let rem = (delta - ChronoDuration::seconds(secs))
        .num_nanoseconds()
        .unwrap_or(0);
    let nanos = BigInt::from(secs) * 1_000_000_000i64 + BigInt::from(rem);
    let day = BigInt::from(86_400_000_000_000i64);
    if (&nanos % &day) == BigInt::from(0) {
        Ok(Value::Integer(nanos / day))
    } else {
        Ok(Value::Decimal(
            Decimal::from_bigint(&nanos).ruby_div(&Decimal::from_bigint(&day)),
        ))
    }
}

fn out_of_range() -> Error {
    Error::invalid_value("date out of range")
}

fn add_days(b: &Value, days: &Value) -> Result<Value> {
    let n = Num::of(days).ok_or_else(|| not_coercible(days))?;
    match b {
        Value::Date(d) => {
            let whole = match &n {
                Num::I(i) => i.clone(),
                other => other
                    .to_decimal()?
                    .round_to_scale(0, Rounding::Floor)
                    .trunc_bigint(),
            };
            let whole = whole
                .to_i64()
                .filter(|w| w.abs() < 100_000_000)
                .ok_or_else(out_of_range)?;
            d.checked_add_signed(ChronoDuration::days(whole))
                .map(Value::Date)
                .ok_or_else(out_of_range)
        }
        Value::DateTime(dt) => {
            let nanos = n
                .to_decimal()?
                .mul(&Decimal::from_i64(86_400_000_000_000))
                .trunc_bigint();
            let secs = (&nanos / 1_000_000_000i64)
                .to_i64()
                .filter(|s| s.abs() < 3_000_000_000_000)
                .ok_or_else(out_of_range)?;
            let rem = (&nanos % 1_000_000_000i64).to_i64().unwrap_or(0);
            let delta = ChronoDuration::seconds(secs) + ChronoDuration::nanoseconds(rem);
            dt.checked_add_signed(delta)
                .map(Value::DateTime)
                .ok_or_else(out_of_range)
        }
        other => Err(not_coercible(other)),
    }
}

fn change(b: &Value, d: &Duration, negative: bool) -> Result<Value> {
    let value = Num::of(&d.value).ok_or_else(|| not_coercible(&d.value))?;
    let value = if negative {
        crate::num::arith(crate::num::BinOp::Mul, &value, &Num::I(BigInt::from(-1)))?
    } else {
        value
    };
    match d.unit {
        DurationUnit::Day => add_days(b, &value.into_value()),
        DurationUnit::Month | DurationUnit::Year => {
            let n = match &value {
                Num::I(i) => i.clone(),
                other => other.to_decimal()?.trunc_bigint(),
            };
            let n = n.to_i64().ok_or_else(out_of_range)?;
            let months = if d.unit == DurationUnit::Year {
                n.checked_mul(12).ok_or_else(out_of_range)?
            } else {
                n
            };
            add_months(b, months)
        }
    }
}

fn add_months(b: &Value, months: i64) -> Result<Value> {
    let m = Months::new(u32::try_from(months.unsigned_abs()).map_err(|_| out_of_range())?);
    match b {
        Value::Date(d) => {
            let r = if months >= 0 {
                d.checked_add_months(m)
            } else {
                d.checked_sub_months(m)
            };
            r.map(Value::Date).ok_or_else(out_of_range)
        }
        Value::DateTime(dt) => {
            let r = if months >= 0 {
                dt.checked_add_months(m)
            } else {
                dt.checked_sub_months(m)
            };
            r.map(Value::DateTime).ok_or_else(out_of_range)
        }
        other => Err(not_coercible(other)),
    }
}

/// dentaku 3.5 matches the unit with unanchored regexps (`/years?/`, ...)
pub(crate) fn duration_unit_unanchored(unit: &str) -> Result<DurationUnit> {
    let u = unit.to_lowercase();
    if u.contains("year") {
        Ok(DurationUnit::Year)
    } else if u.contains("month") {
        Ok(DurationUnit::Month)
    } else if u.contains("day") {
        Ok(DurationUnit::Day)
    } else {
        Err(Error::incompatible(format!(
            "'{}' is not a valid duration unit",
            unit
        )))
    }
}

pub(crate) fn duration_unit(unit: &str) -> Result<DurationUnit> {
    match unit.to_lowercase().as_str() {
        "year" | "years" => Ok(DurationUnit::Year),
        "month" | "months" => Ok(DurationUnit::Month),
        "day" | "days" => Ok(DurationUnit::Day),
        _ => Err(Error::incompatible(format!(
            "'{}' is not a valid duration unit",
            unit
        ))),
    }
}

#[allow(dead_code)]
pub(crate) fn is_negative(v: &Num) -> bool {
    match v {
        Num::I(i) => i.is_negative(),
        Num::F(f) => *f < 0.0,
        Num::D(d) => d.is_negative(),
    }
}

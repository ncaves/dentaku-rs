//! C ABI over `dentaku` for the `dentaku_rs` Ruby gem.
//!
//! Every value crosses the boundary as JSON with type tags so Ruby's numeric
//! classes survive the trip:
//! `{"i":"12"}` Integer, `{"d":"1.5"}` BigDecimal, `{"f":1.5}` Float,
//! `{"a":[..]}` Array, `{"h":{..}}` Hash, `{"date":"2024-01-31"}` Date,
//! `{"t":"2024-01-31T10:00:00+00:00"}` DateTime, `{"dur":{"v":..,"u":"day"}}`
//! Duration; strings, booleans and null are plain JSON.
//!
//! Results are returned as `{"ok": <value>}` or `{"err": {...}}` C strings
//! that the caller must release with `dentaku_string_free`.
//!
//! Custom functions are implemented in Ruby: Rust calls the registered
//! callback with `(handle, function_id, args_json)` and expects a JSON
//! `{"ok": value}` or `{"err": {"rb": exception_id, "message": ".."}}` back.

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, NaiveDate};
use dentaku::{
    Aliases, Arity, BigInt, Calculator, CalculatorOptions, Decimal, Dialect, Duration,
    DurationUnit, Error, ErrorKind, Type, Value,
};
use indexmap::IndexMap;
use serde_json::{json, Map, Value as J};

/// `fn(handle, function_id, args_json) -> result_json` (owned by the caller)
type Callback = extern "C" fn(*mut Handle, i64, *const c_char) -> *const c_char;

static CALLBACK: AtomicUsize = AtomicUsize::new(0);

/// Marker used to carry a Ruby exception through dentaku errors.
const RB_MARKER: &str = "\u{1}rb-exception:";

pub struct Handle {
    calc: Calculator,
    /// data of the evaluations in progress (outer first): Ruby's `store(data) { }`
    /// keeps them in memory while custom functions call back into the calculator
    overlays: RefCell<Vec<Vec<(String, Value)>>>,
    depth: Cell<usize>,
}

// ------------------------------------------------------------------ values

fn decode(v: &J) -> Value {
    match v {
        J::Null => Value::Nil,
        J::Bool(b) => Value::Bool(*b),
        J::String(s) => Value::String(s.clone()),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::from(i),
            None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        },
        J::Array(a) => Value::Array(a.iter().map(decode).collect()),
        J::Object(o) => {
            let Some((k, x)) = o.iter().next() else {
                return Value::Hash(IndexMap::new());
            };
            match k.as_str() {
                "i" => x
                    .as_str()
                    .and_then(|s| s.parse::<BigInt>().ok())
                    .map_or(Value::Nil, Value::Integer),
                "d" => match x.as_str().and_then(|s| s.parse::<Decimal>().ok()) {
                    Some(d) => Value::Decimal(d),
                    None => Value::Float(match x.as_str() {
                        Some("Infinity") => f64::INFINITY,
                        Some("-Infinity") => f64::NEG_INFINITY,
                        _ => f64::NAN,
                    }),
                },
                "f" => Value::Float(match x {
                    J::Number(n) => n.as_f64().unwrap_or(f64::NAN),
                    J::String(s) if s == "Infinity" => f64::INFINITY,
                    J::String(s) if s == "-Infinity" => f64::NEG_INFINITY,
                    _ => f64::NAN,
                }),
                "a" => Value::Array(
                    x.as_array()
                        .map(|a| a.iter().map(decode).collect())
                        .unwrap_or_default(),
                ),
                "h" => Value::Hash(
                    x.as_object()
                        .map(|o| o.iter().map(|(k, v)| (k.clone(), decode(v))).collect())
                        .unwrap_or_default(),
                ),
                "date" => x
                    .as_str()
                    .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                    .map_or(Value::Nil, Value::Date),
                "t" => x
                    .as_str()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map_or(Value::Nil, Value::DateTime),
                "dur" => {
                    let unit = match x["u"].as_str() {
                        Some("year") => DurationUnit::Year,
                        Some("month") => DurationUnit::Month,
                        _ => DurationUnit::Day,
                    };
                    Value::Duration(Duration {
                        value: Box::new(decode(&x["v"])),
                        unit,
                    })
                }
                _ => Value::Hash(o.iter().map(|(k, v)| (k.clone(), decode(v))).collect()),
            }
        }
    }
}

fn encode(v: &Value) -> J {
    match v {
        Value::Nil => J::Null,
        Value::Bool(b) => J::Bool(*b),
        Value::Integer(i) => json!({ "i": i.to_string() }),
        Value::Decimal(d) => json!({ "d": d.to_plain_string() }),
        Value::Float(f) => {
            if f.is_finite() {
                json!({ "f": f })
            } else if f.is_nan() {
                json!({ "f": "NaN" })
            } else if *f > 0.0 {
                json!({ "f": "Infinity" })
            } else {
                json!({ "f": "-Infinity" })
            }
        }
        Value::String(s) => J::String(s.clone()),
        Value::Array(a) => json!({ "a": a.iter().map(encode).collect::<Vec<_>>() }),
        Value::Hash(h) => {
            let m: Map<String, J> = h.iter().map(|(k, v)| (k.clone(), encode(v))).collect();
            json!({ "h": m })
        }
        Value::Date(d) => json!({ "date": d.format("%Y-%m-%d").to_string() }),
        Value::DateTime(dt) => json!({ "t": dt.to_rfc3339() }),
        Value::Duration(d) => {
            let u = match d.unit {
                DurationUnit::Year => "year",
                DurationUnit::Month => "month",
                DurationUnit::Day => "day",
            };
            json!({ "dur": { "v": encode(&d.value), "u": u } })
        }
    }
}

fn decode_pairs(data: &J) -> Vec<(String, Value)> {
    match data {
        J::Object(o) => o.iter().map(|(k, v)| (k.clone(), decode(v))).collect(),
        _ => Vec::new(),
    }
}

fn encode_error(e: &Error) -> J {
    if let Some(rest) = e.message().strip_prefix(RB_MARKER) {
        let id: i64 = rest
            .split(':')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        return json!({ "rb": id });
    }
    let (class, reason) = match e.kind() {
        ErrorKind::UnboundVariable(_) => ("Dentaku::UnboundVariableError", None),
        ErrorKind::Parse(r) => ("Dentaku::ParseError", Some(format!("{:?}", r))),
        ErrorKind::Tokenizer(r) => ("Dentaku::TokenizerError", Some(format!("{:?}", r))),
        ErrorKind::Argument(r) => ("Dentaku::ArgumentError", Some(format!("{:?}", r))),
        ErrorKind::ZeroDivision => ("Dentaku::ZeroDivisionError", None),
        ErrorKind::MathDomain(_) => ("Dentaku::MathDomainError", None),
        ErrorKind::Cyclic => ("TSort::Cyclic", None),
        ErrorKind::Runtime(c) => (c.as_str(), None),
        _ => ("StandardError", None),
    };
    let function = match e.kind() {
        ErrorKind::MathDomain(f) => Some(f.clone()),
        _ => None,
    };
    json!({
        "class": class,
        "message": e.message(),
        "reason": reason.map(snake_case),
        "unbound": e.unbound_variables(),
        "function": function,
    })
}

fn snake_case(s: String) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

// --------------------------------------------------------------- plumbing

fn to_c(v: J) -> *mut c_char {
    CString::new(v.to_string())
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

fn ok(v: &Value) -> *mut c_char {
    to_c(json!({ "ok": encode(v) }))
}

fn err(e: &Error) -> *mut c_char {
    to_c(json!({ "err": encode_error(e) }))
}

/// # Safety
/// `p` must be null or a valid NUL terminated string.
unsafe fn read(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    CStr::from_ptr(p).to_string_lossy().into_owned()
}

fn parse(p: *const c_char) -> J {
    // SAFETY: callers pass NUL terminated strings created by Ruby
    let s = unsafe { read(p) };
    serde_json::from_str(&s).unwrap_or(J::Null)
}

fn guard<F: FnOnce() -> *mut c_char>(f: F) -> *mut c_char {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(p) => p,
        Err(_) => to_c(
            json!({ "err": { "class": "RuntimeError", "message": "dentaku_rs: internal panic" } }),
        ),
    }
}

fn type_of(name: &str) -> Type {
    match name {
        "numeric" => Type::Numeric,
        "integer" => Type::Integer,
        "string" => Type::String,
        "logical" | "boolean" => Type::Logical,
        "datetime" => Type::DateTime,
        "duration" => Type::Duration,
        "array" => Type::Array,
        "list" => Type::List,
        other => Type::Other(other.to_string()),
    }
}

// --------------------------------------------------------------------- API

/// Sets the function Rust calls to run Ruby implemented functions.
#[no_mangle]
pub extern "C" fn dentaku_set_callback(cb: Callback) {
    CALLBACK.store(cb as usize, Ordering::SeqCst);
}

/// `options`: `{"dialect":"3.5"|"4.2","case_sensitive":bool,"nested_data_support":bool,
/// "raw_date_literals":bool,"aliases":{"round":["rnd"]}}`
#[no_mangle]
pub extern "C" fn dentaku_calc_new(options: *const c_char) -> *mut Handle {
    let o = parse(options);
    let aliases: Option<Aliases> = o["aliases"].as_object().map(|m| {
        m.iter()
            .map(|(k, v)| {
                let list = v.as_array().map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                });
                (k.clone(), list.unwrap_or_default())
            })
            .collect()
    });
    let options = CalculatorOptions {
        case_sensitive: o["case_sensitive"].as_bool().unwrap_or(false),
        aliases,
        nested_data_support: o["nested_data_support"].as_bool().unwrap_or(true),
        raw_date_literals: o["raw_date_literals"].as_bool().unwrap_or(true),
        cache_ast: true,
        dialect: if o["dialect"].as_str() == Some("3.5") {
            Dialect::Dentaku35
        } else {
            Dialect::Dentaku42
        },
    };
    Box::into_raw(Box::new(Handle {
        calc: Calculator::with_options(options),
        overlays: RefCell::new(Vec::new()),
        depth: Cell::new(0),
    }))
}

/// # Safety
/// `h` must come from `dentaku_calc_new` and not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn dentaku_calc_free(h: *mut Handle) {
    if !h.is_null() {
        drop(Box::from_raw(h));
    }
}

/// # Safety
/// `s` must be a string returned by this library.
#[no_mangle]
pub unsafe extern "C" fn dentaku_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

/// `calculator.store(data)`; returns `{"ok":null}` or an error.
///
/// # Safety
/// `h` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn dentaku_calc_store(h: *mut Handle, data: *const c_char) -> *mut c_char {
    guard(|| {
        let handle = &mut *h;
        if handle.depth.get() > 0 {
            return to_c(
                json!({ "err": { "class": "RuntimeError", "message": "store during evaluation" } }),
            );
        }
        handle.calc.store(&decode_pairs(&parse(data)));
        to_c(json!({ "ok": null }))
    })
}

/// # Safety
/// `h` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn dentaku_calc_clear(h: *mut Handle) {
    let handle = &mut *h;
    if handle.depth.get() == 0 {
        handle.calc.clear();
    }
}

/// `evaluate!` (strict = 1) or `evaluate` (strict = 0, permissive mode).
///
/// # Safety
/// `h` must be a live handle; `expr` and `data` NUL terminated strings.
#[no_mangle]
pub unsafe extern "C" fn dentaku_calc_evaluate(
    h: *mut Handle,
    expr: *const c_char,
    data: *const c_char,
    strict: i32,
) -> *mut c_char {
    guard(|| {
        let handle = &*h;
        let expr = read(expr);
        let own = decode_pairs(&parse(data));
        // nested calls (from custom functions) still see the outer data
        let mut pairs: Vec<(String, Value)> =
            handle.overlays.borrow().iter().flatten().cloned().collect();
        pairs.extend(own.iter().cloned());
        handle.overlays.borrow_mut().push(own);
        handle.depth.set(handle.depth.get() + 1);
        let result = if strict != 0 {
            handle.calc.evaluate_strict(&expr, &pairs)
        } else {
            handle.calc.try_evaluate(&expr, &pairs)
        };
        handle.depth.set(handle.depth.get() - 1);
        handle.overlays.borrow_mut().pop();
        match result {
            Ok(v) => ok(&v),
            Err(e) => err(&e),
        }
    })
}

/// `calculator.dependencies(expr, data)` → `{"ok":{"a":["x","y"]}}`
///
/// # Safety
/// `h` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn dentaku_calc_dependencies(
    h: *mut Handle,
    expr: *const c_char,
    data: *const c_char,
) -> *mut c_char {
    guard(|| {
        let handle = &*h;
        match handle
            .calc
            .dependencies(&read(expr), &decode_pairs(&parse(data)))
        {
            Ok(deps) => to_c(json!({ "ok": { "a": deps } })),
            Err(e) => err(&e),
        }
    })
}

/// `calculator.solve!(hash)` (strict = 1) / `solve` (strict = 0); expressions
/// is `{"name": "formula"}`. Permissive results map failed names to errors.
///
/// # Safety
/// `h` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn dentaku_calc_solve(
    h: *mut Handle,
    exprs: *const c_char,
    strict: i32,
) -> *mut c_char {
    guard(|| {
        let handle = &*h;
        let exprs: Vec<(String, String)> = match parse(exprs) {
            J::Object(o) => o
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                .collect(),
            _ => Vec::new(),
        };
        if strict != 0 {
            match handle.calc.solve_strict(exprs) {
                Ok(r) => {
                    let m: Map<String, J> = r.iter().map(|(k, v)| (k.clone(), encode(v))).collect();
                    to_c(json!({ "ok": m }))
                }
                Err(e) => err(&e),
            }
        } else {
            let r = handle.calc.solve(exprs);
            let m: Map<String, J> = r
                .iter()
                .map(|(k, v)| {
                    let v = match v {
                        Ok(v) => json!({ "ok": encode(v) }),
                        Err(e) => json!({ "err": encode_error(e) }),
                    };
                    (k.clone(), v)
                })
                .collect();
            to_c(json!({ "ok": m }))
        }
    })
}

/// Registers a Ruby implemented function:
/// `{"name":"f","type":"numeric","min":1,"max":2|null,"arity":1|null,"id":123,"volatile":false}`
///
/// # Safety
/// `h` must be a live handle.
#[no_mangle]
pub unsafe extern "C" fn dentaku_calc_add_function(
    h: *mut Handle,
    spec: *const c_char,
) -> *mut c_char {
    guard(|| {
        let handle = &mut *h;
        let s = parse(spec);
        let name = s["name"].as_str().unwrap_or_default().to_string();
        let ty = type_of(s["type"].as_str().unwrap_or("numeric"));
        let min = s["min"].as_u64().unwrap_or(0) as usize;
        let arity = match (s["arity"].as_u64(), s["max"].as_u64()) {
            (Some(a), _) => Arity::Exact(a as usize),
            (None, Some(max)) => Arity::Range(min, max as usize),
            (None, None) => Arity::AtLeast(min),
        };
        let id = s["id"].as_i64().unwrap_or(0);
        let handle_addr = h as usize;
        let f = move |args: &[Value]| -> Result<Value, Error> { call_ruby(handle_addr, id, args) };
        if s["volatile"].as_bool().unwrap_or(false) {
            handle.calc.add_volatile_function(&name, ty, arity, f);
        } else {
            handle.calc.add_function(&name, ty, arity, f);
        }
        to_c(json!({ "ok": null }))
    })
}

fn call_ruby(handle_addr: usize, id: i64, args: &[Value]) -> Result<Value, Error> {
    let cb = CALLBACK.load(Ordering::SeqCst);
    if cb == 0 {
        return Err(Error::custom("dentaku_rs: no Ruby callback registered"));
    }
    // SAFETY: the address was stored from a `Callback` in dentaku_set_callback
    let cb: Callback = unsafe { std::mem::transmute::<usize, Callback>(cb) };
    let payload = CString::new(J::Array(args.iter().map(encode).collect()).to_string())
        .map_err(|_| Error::custom("dentaku_rs: invalid arguments"))?;
    let out = cb(handle_addr as *mut Handle, id, payload.as_ptr());
    // SAFETY: Ruby returns a NUL terminated string it keeps alive until the next call
    let reply: J = serde_json::from_str(&unsafe { read(out) }).unwrap_or(J::Null);
    if let Some(v) = reply.get("ok") {
        return Ok(decode(v));
    }
    let e = &reply["err"];
    let rb = e["rb"].as_i64().unwrap_or(0);
    let message = e["message"].as_str().unwrap_or("error in custom function");
    Err(Error::custom(format!("{}{}:{}", RB_MARKER, rb, message)))
}

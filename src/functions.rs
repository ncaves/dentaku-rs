//! Function registry and every built-in function of the gem
//! (`lib/dentaku/ast/functions/*`), with the same arities and semantics.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, OnceLock, RwLock};

use indexmap::IndexMap;
use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{Signed, Zero};

use crate::ast::{Entry, Node, Scope, Type};
use crate::decimal::{pow10, Decimal, Rounding};
use crate::error::{uniq, ArgumentReason, Error, ParseReason, Result};
use crate::num::{self, ensure_numeric, BinOp, Num};
use crate::value::{Duration, Value};

/// Signature of user supplied functions: receives the evaluated arguments.
pub type CustomFn = Arc<dyn Fn(&[Value]) -> std::result::Result<Value, Error> + Send + Sync>;

/// Accepted number of arguments of a custom function (Ruby derives it from the lambda).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arity {
    /// `->(a, b) { }`
    Exact(usize),
    /// `->(a, b = 1) { }`: `min` required, up to `max`
    Range(usize, usize),
    /// `->(a, *rest) { }`: at least `min`
    AtLeast(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MathFn {
    Atan2,
    Cos,
    Sin,
    Tan,
    Acos,
    Asin,
    Atan,
    Cosh,
    Sinh,
    Tanh,
    Acosh,
    Asinh,
    Atanh,
    Exp,
    Log,
    Log2,
    Log10,
    Sqrt,
    Cbrt,
    Frexp,
    Ldexp,
    Hypot,
    Erf,
    Erfc,
    Gamma,
    Lgamma,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Builtin {
    Abs,
    And,
    Avg,
    Intercept,
    Max,
    Min,
    Mul,
    Not,
    Or,
    Round,
    RoundDown,
    RoundUp,
    Sum,
    Switch,
    All,
    Any,
    Count,
    Duration,
    Filter,
    If,
    Map,
    Pluck,
    Reduce,
    Xor,
    Left,
    Right,
    Mid,
    Len,
    Find,
    Substitute,
    Concat,
    Contains,
    Math(MathFn),
}

pub(crate) enum FnKind {
    Builtin(Builtin),
    Custom(CustomFn),
}

/// A registered function (built-in or custom).
pub struct FunctionDef {
    pub(crate) name: String,
    pub(crate) kind: FnKind,
    pub(crate) ty: Option<Type>,
    pub(crate) arity: Option<usize>,
    pub(crate) min: usize,
    /// `None` = unlimited
    pub(crate) max: Option<usize>,
    pub(crate) volatile: bool,
}

impl fmt::Debug for FunctionDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FunctionDef")
            .field("name", &self.name)
            .field("type", &self.ty)
            .field("min", &self.min)
            .field("max", &self.max)
            .field("volatile", &self.volatile)
            .finish()
    }
}

impl FunctionDef {
    pub(crate) fn custom(
        name: &str,
        ty: Type,
        arity: Arity,
        volatile: bool,
        f: CustomFn,
    ) -> FunctionDef {
        let (arity, min, max) = match arity {
            Arity::Exact(n) => (Some(n), n, Some(n)),
            Arity::Range(a, b) => (None, a, Some(b)),
            Arity::AtLeast(a) => (None, a, None),
        };
        FunctionDef {
            name: name.to_lowercase(),
            kind: FnKind::Custom(f),
            ty: Some(ty),
            arity,
            min,
            max,
            volatile,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Ruby class name used in parser error messages.
    pub(crate) fn class_name(&self) -> String {
        match &self.kind {
            FnKind::Builtin(Builtin::Math(_)) => {
                format!("Dentaku::AST::RubyMath::{}", capitalize(&self.name))
            }
            FnKind::Builtin(
                Builtin::Left
                | Builtin::Right
                | Builtin::Mid
                | Builtin::Len
                | Builtin::Find
                | Builtin::Substitute
                | Builtin::Concat
                | Builtin::Contains,
            ) => format!("Dentaku::AST::StringFunctions::{}", capitalize(&self.name)),
            FnKind::Builtin(
                Builtin::All
                | Builtin::Any
                | Builtin::Count
                | Builtin::Duration
                | Builtin::Filter
                | Builtin::If
                | Builtin::Map
                | Builtin::Pluck
                | Builtin::Reduce
                | Builtin::Xor,
            ) => format!("Dentaku::AST::{}", capitalize(&self.name)),
            _ => format!("Dentaku::AST::Function::{}", capitalize(&self.name)),
        }
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
        None => String::new(),
    }
}

const INF: Option<usize> = None;

/// (name, kind, return type, arity, min params, max params)
type BuiltinSpec = (
    &'static str,
    Builtin,
    Option<Type>,
    Option<usize>,
    usize,
    Option<usize>,
);

fn builtin_table() -> Vec<BuiltinSpec> {
    use Builtin as B;
    use MathFn as M;
    let n = Some(Type::Numeric);
    let l = Some(Type::Logical);
    let s = Some(Type::String);
    let mut t = vec![
        // registered lambdas: (name, kind, type, arity, min, max)
        ("abs", B::Abs, n.clone(), Some(1), 1, Some(1)),
        ("and", B::And, l.clone(), None, 0, INF),
        ("avg", B::Avg, n.clone(), None, 0, INF),
        ("intercept", B::Intercept, Some(Type::List), None, 0, INF),
        ("max", B::Max, n.clone(), None, 0, INF),
        ("min", B::Min, n.clone(), None, 0, INF),
        ("mul", B::Mul, n.clone(), None, 0, INF),
        ("not", B::Not, l.clone(), Some(1), 1, Some(1)),
        ("or", B::Or, l.clone(), None, 0, INF),
        ("round", B::Round, n.clone(), None, 1, Some(2)),
        ("rounddown", B::RoundDown, n.clone(), None, 1, Some(2)),
        ("roundup", B::RoundUp, n.clone(), None, 1, Some(2)),
        ("sum", B::Sum, n.clone(), None, 0, INF),
        ("switch", B::Switch, l.clone(), None, 0, INF),
        // function classes
        ("all", B::All, None, None, 3, Some(3)),
        ("any", B::Any, None, None, 3, Some(3)),
        ("count", B::Count, None, None, 0, INF),
        (
            "duration",
            B::Duration,
            Some(Type::Duration),
            None,
            2,
            Some(2),
        ),
        ("filter", B::Filter, None, None, 3, Some(3)),
        ("if", B::If, None, None, 3, Some(3)),
        ("map", B::Map, None, None, 3, Some(3)),
        ("pluck", B::Pluck, None, None, 2, Some(3)),
        ("reduce", B::Reduce, None, None, 4, Some(5)),
        ("xor", B::Xor, None, None, 1, INF),
        ("left", B::Left, s.clone(), None, 2, Some(2)),
        ("right", B::Right, s.clone(), None, 2, Some(2)),
        ("mid", B::Mid, s.clone(), None, 3, Some(3)),
        ("len", B::Len, n.clone(), None, 1, Some(1)),
        ("find", B::Find, n.clone(), None, 2, Some(2)),
        ("substitute", B::Substitute, s.clone(), None, 3, Some(3)),
        ("concat", B::Concat, s.clone(), None, 1, INF),
        ("contains", B::Contains, l.clone(), None, 2, Some(2)),
    ];
    let math: [(&'static str, MathFn, usize); 26] = [
        ("atan2", M::Atan2, 2),
        ("cos", M::Cos, 1),
        ("sin", M::Sin, 1),
        ("tan", M::Tan, 1),
        ("acos", M::Acos, 1),
        ("asin", M::Asin, 1),
        ("atan", M::Atan, 1),
        ("cosh", M::Cosh, 1),
        ("sinh", M::Sinh, 1),
        ("tanh", M::Tanh, 1),
        ("acosh", M::Acosh, 1),
        ("asinh", M::Asinh, 1),
        ("atanh", M::Atanh, 1),
        ("exp", M::Exp, 1),
        ("log", M::Log, 0), // Math.log has arity -1
        ("log2", M::Log2, 1),
        ("log10", M::Log10, 1),
        ("sqrt", M::Sqrt, 1),
        ("cbrt", M::Cbrt, 1),
        ("frexp", M::Frexp, 1),
        ("ldexp", M::Ldexp, 2),
        ("hypot", M::Hypot, 2),
        ("erf", M::Erf, 1),
        ("erfc", M::Erfc, 1),
        ("gamma", M::Gamma, 1),
        ("lgamma", M::Lgamma, 1),
    ];
    for (name, m, arity) in math {
        if arity == 0 {
            t.push((name, B::Math(m), n.clone(), None, 0, INF));
        } else {
            t.push((name, B::Math(m), n.clone(), Some(arity), arity, Some(arity)));
        }
    }
    t
}

pub(crate) fn builtins() -> &'static HashMap<String, Arc<FunctionDef>> {
    static B: OnceLock<HashMap<String, Arc<FunctionDef>>> = OnceLock::new();
    B.get_or_init(|| {
        builtin_table()
            .into_iter()
            .map(|(name, b, ty, arity, min, max)| {
                let def = FunctionDef {
                    name: name.to_string(),
                    kind: FnKind::Builtin(b),
                    ty,
                    arity,
                    min,
                    max,
                    volatile: false,
                };
                (name.to_string(), Arc::new(def))
            })
            .collect()
    })
}

/// `Dentaku::Calculator.add_function` (process wide registry).
pub(crate) fn global_registry() -> &'static RwLock<HashMap<String, Arc<FunctionDef>>> {
    static G: OnceLock<RwLock<HashMap<String, Arc<FunctionDef>>>> = OnceLock::new();
    G.get_or_init(|| RwLock::new(HashMap::new()))
}

// ------------------------------------------------------------------- parsing

/// Builds a function node, applying the constructor validations of the gem.
pub(crate) fn build(def: Arc<FunctionDef>, args: Vec<Node>) -> Result<Node> {
    if let FnKind::Builtin(b) = &def.kind {
        let name = def.name.to_uppercase();
        let is_ident = |i: usize| matches!(args.get(i), Some(Node::Identifier(_)));
        match b {
            Builtin::All | Builtin::Any | Builtin::Filter | Builtin::Map | Builtin::Pluck => {
                if !is_ident(1) {
                    return Err(Error::parse(
                        ParseReason::NodeInvalid,
                        format!("{}() requires second argument to be an identifier", name),
                    ));
                }
            }
            Builtin::Reduce => {
                if !is_ident(1) {
                    return Err(Error::parse(
                        ParseReason::NodeInvalid,
                        format!("{}() requires second argument to be an identifier", name),
                    ));
                }
                if !is_ident(2) {
                    return Err(Error::parse(
                        ParseReason::NodeInvalid,
                        format!("{}() requires third argument to be an identifier", name),
                    ));
                }
            }
            Builtin::If if args.len() != 3 => {
                return Err(Error::parse(
                    ParseReason::NodeInvalid,
                    "wrong number of arguments for IF",
                ));
            }
            _ => {}
        }
    }
    Ok(Node::Function { def, args })
}

pub(crate) fn node_type(def: &FunctionDef, args: &[Node]) -> Option<Type> {
    match &def.kind {
        FnKind::Builtin(Builtin::If) => args.get(1).and_then(Node::node_type),
        FnKind::Builtin(Builtin::Math(MathFn::Frexp | MathFn::Lgamma)) => Some(Type::Array),
        _ => def.ty.clone(),
    }
}

fn identifier_name(node: Option<&Node>) -> Option<&str> {
    match node {
        Some(Node::Identifier(n)) => Some(n),
        _ => None,
    }
}

pub(crate) fn dependencies(def: &FunctionDef, args: &[Node], scope: &Scope<'_>) -> Vec<String> {
    let all = || {
        args.iter()
            .flat_map(|a| a.dependencies(scope))
            .collect::<Vec<_>>()
    };
    let b = match &def.kind {
        FnKind::Builtin(b) => *b,
        FnKind::Custom(_) => return all(),
    };
    match b {
        Builtin::If => {
            // 3.5 always evaluates the predicate (no purity check)
            if !scope.v35 && (scope.static_mode || !args[0].is_pure()) {
                return uniq(all());
            }
            match args[0].value(scope) {
                Ok(v) if v.truthy() => args[1].dependencies(scope),
                Ok(_) => args[2].dependencies(scope),
                Err(_) => uniq(all()),
            }
        }
        Builtin::All | Builtin::Any | Builtin::Filter | Builtin::Map | Builtin::Pluck => {
            let item = identifier_name(args.get(1)).unwrap_or_default();
            let prefix = format!("{}.", item);
            let mut deps = args[0].dependencies(scope);
            if let Some(expr) = args.get(2) {
                deps.extend(
                    expr.dependencies(scope)
                        .into_iter()
                        .filter(|d| d != item && !d.starts_with(&prefix)),
                );
            }
            deps
        }
        Builtin::Reduce => {
            let memo = identifier_name(args.get(1)).unwrap_or_default();
            let item = identifier_name(args.get(2)).unwrap_or_default();
            let (mp, ip) = (format!("{}.", memo), format!("{}.", item));
            let mut deps = args[0].dependencies(scope);
            deps.extend(
                args[3].dependencies(scope).into_iter().filter(|d| {
                    d != memo && !d.starts_with(&mp) && d != item && !d.starts_with(&ip)
                }),
            );
            if let Some(init) = args.get(4) {
                deps.extend(init.dependencies(scope));
            }
            deps
        }
        Builtin::Duration => args
            .first()
            .map_or_else(Vec::new, |a| a.dependencies(scope)),
        _ => all(),
    }
}

// ---------------------------------------------------------------- evaluation

fn eval_all(args: &[Node], scope: &Scope<'_>) -> Result<Vec<Value>> {
    args.iter().map(|a| a.value(scope)).collect()
}

pub(crate) fn call(def: &FunctionDef, args: &[Node], scope: &Scope<'_>) -> Result<Value> {
    match &def.kind {
        FnKind::Custom(f) => {
            let values = eval_all(args, scope)?;
            (f.as_ref())(&values)
        }
        FnKind::Builtin(b) => call_builtin(*b, args, scope),
    }
}

/// Ruby's `Array(value)`
fn to_array(v: Value) -> Vec<Value> {
    match v {
        Value::Nil => vec![],
        Value::Array(a) => a,
        Value::Hash(h) => h
            .into_iter()
            .map(|(k, v)| Value::Array(vec![Value::String(k), v]))
            .collect(),
        other => vec![other],
    }
}

/// `Array#flatten`
fn flatten(values: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::with_capacity(values.len());
    for v in values {
        match v {
            Value::Array(a) => out.extend(flatten(a)),
            other => out.push(other),
        }
    }
    out
}

/// `FlatHash.from_hash_with_intermediates(name => value)`
pub(crate) fn flatten_into(prefix: &str, value: &Value, out: &mut IndexMap<String, Entry>) {
    out.insert(prefix.to_string(), Entry::Value(value.clone()));
    if let Value::Hash(h) = value {
        for (k, v) in h {
            flatten_into(&format!("{}.{}", prefix, k), v, out);
        }
    }
}

fn item_context(pairs: &[(&str, &Value)]) -> IndexMap<String, Entry> {
    let mut ctx = IndexMap::new();
    for (name, value) in pairs {
        flatten_into(name, value, &mut ctx);
    }
    ctx
}

/// `Enum#mapped_value`: errors become nil unless evaluating strictly.
fn mapped_value(expr: &Node, scope: &Scope<'_>, ctx: &IndexMap<String, Entry>) -> Result<Value> {
    let child = scope.child(ctx);
    match expr.value(&child) {
        Ok(v) => Ok(v),
        Err(e) if scope.strict => Err(e),
        Err(_) => Ok(Value::Nil),
    }
}

fn logical_arg(function: &str, v: &Value) -> Result<bool> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Nil => Ok(false),
        other => Err(Error::incompatible(format!(
            "{}() requires logical arguments, but got {}",
            function,
            other.ruby_class()
        ))),
    }
}

/// `ensure_numeric!` (4.x) or `Function.numeric` (3.5)
fn numeric_fn(v35: bool) -> fn(&Value) -> Result<Value> {
    if v35 {
        crate::compat35::function_numeric
    } else {
        ensure_numeric
    }
}

fn length_arg(v: &Value, v35: bool) -> Result<i64> {
    num::to_i64(&numeric_fn(v35)(v)?)
}

fn negative_argument(function: &str, what: &str) -> Error {
    Error::invalid_value(format!("{}() requires {} to be positive", function, what))
}

/// Ruby `str[start, len]` on characters.
fn substr(s: &str, start: i64, len: i64) -> Option<String> {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len() as i64;
    let start = if start < 0 { start + n } else { start };
    if start < 0 || start > n || len < 0 {
        return None;
    }
    let end = (start + len).min(n);
    Some(chars[start as usize..end as usize].iter().collect())
}

fn call_builtin(b: Builtin, args: &[Node], scope: &Scope<'_>) -> Result<Value> {
    match b {
        Builtin::If => {
            if args[0].value(scope)?.truthy() {
                args[1].value(scope)
            } else {
                args[2].value(scope)
            }
        }
        Builtin::Count => {
            if args.len() == 1 {
                match args[0].value(scope)? {
                    Value::String(s) => return Ok(Value::from(s.chars().count())),
                    Value::Array(a) => return Ok(Value::from(a.len())),
                    Value::Hash(h) => return Ok(Value::from(h.len())),
                    _ => {}
                }
            }
            Ok(Value::from(args.len()))
        }
        Builtin::Duration => {
            let value = args[0].value(scope)?;
            let unit = identifier_name(args.get(1)).ok_or_else(|| {
                Error::incompatible(
                    "DURATION() requires the unit to be an identifier (day, month, year)",
                )
            })?;
            Ok(Value::Duration(Duration {
                value: Box::new(value),
                unit: if scope.v35 {
                    crate::datetime::duration_unit_unanchored(unit)?
                } else {
                    crate::datetime::duration_unit(unit)?
                },
            }))
        }
        Builtin::Xor if scope.v35 => {
            let mut count = 0usize;
            for a in args {
                if logical_arg("XOR", &a.value(scope)?)? {
                    count += 1;
                    if count > 1 {
                        break;
                    }
                }
            }
            Ok(Value::Bool(count == 1))
        }
        Builtin::Xor => {
            let mut count = 0usize;
            for a in args {
                if logical_arg("XOR", &a.value(scope)?)? {
                    count += 1;
                }
            }
            Ok(Value::Bool(count % 2 == 1))
        }
        Builtin::Map | Builtin::Any | Builtin::All | Builtin::Filter => {
            let collection = to_array(args[0].value(scope)?);
            let item = identifier_name(args.get(1)).unwrap_or_default();
            let expr = &args[2];
            match b {
                Builtin::Map => {
                    let mut out = Vec::with_capacity(collection.len());
                    for v in &collection {
                        out.push(mapped_value(expr, scope, &item_context(&[(item, v)]))?);
                    }
                    Ok(Value::Array(out))
                }
                Builtin::Any => {
                    for v in &collection {
                        if mapped_value(expr, scope, &item_context(&[(item, v)]))?.truthy() {
                            return Ok(Value::Bool(true));
                        }
                    }
                    Ok(Value::Bool(false))
                }
                Builtin::All => {
                    for v in &collection {
                        if !mapped_value(expr, scope, &item_context(&[(item, v)]))?.truthy() {
                            return Ok(Value::Bool(false));
                        }
                    }
                    Ok(Value::Bool(true))
                }
                _ => {
                    let mut out = Vec::new();
                    for v in collection {
                        let ctx = item_context(&[(item, &v)]);
                        let child = scope.child(&ctx);
                        if expr.value(&child)?.truthy() {
                            out.push(v);
                        }
                    }
                    Ok(Value::Array(out))
                }
            }
        }
        Builtin::Pluck => {
            let collection = to_array(args[0].value(scope)?);
            if !collection.iter().all(|e| matches!(e, Value::Hash(_))) {
                return Err(Error::incompatible(
                    "PLUCK() requires first argument to be an array of hashes",
                ));
            }
            let path = identifier_name(args.get(1)).unwrap_or_default();
            let mut out = Vec::with_capacity(collection.len());
            for h in collection {
                let default = match args.get(2) {
                    Some(d) => d.value(scope)?,
                    None => Value::Nil,
                };
                if let Value::Hash(h) = h {
                    out.push(h.get(path).cloned().unwrap_or(default));
                }
            }
            Ok(Value::Array(out))
        }
        Builtin::Reduce => {
            let collection = to_array(args[0].value(scope)?);
            let memo_name = identifier_name(args.get(1)).unwrap_or_default();
            let item_name = identifier_name(args.get(2)).unwrap_or_default();
            let expr = &args[3];
            let mut memo = match args.get(4) {
                Some(init) => init.value(scope)?,
                None => Value::Nil,
            };
            for item in &collection {
                let ctx = item_context(&[(memo_name, &memo), (item_name, item)]);
                let child = scope.child(&ctx);
                memo = expr.value(&child)?;
            }
            Ok(memo)
        }
        Builtin::Left
        | Builtin::Right
        | Builtin::Mid
        | Builtin::Len
        | Builtin::Find
        | Builtin::Substitute => string_function(b, args, scope),
        Builtin::Concat => {
            let mut out = String::new();
            for a in args {
                out.push_str(&a.value(scope)?.to_ruby_s());
            }
            Ok(Value::String(out))
        }
        Builtin::Contains => {
            let needle = args[0].value(scope)?.to_ruby_s();
            let haystack = args[1].value(scope)?.to_ruby_s();
            Ok(Value::Bool(haystack.contains(&needle)))
        }
        Builtin::Math(m) => {
            let values = eval_all(args, scope)?;
            call_math(m, &values, scope.v35)
        }
        // registered lambdas: every argument is evaluated first
        _ => {
            let values = eval_all(args, scope)?;
            call_lambda(b, values, scope.v35)
        }
    }
}

fn string_function(b: Builtin, args: &[Node], scope: &Scope<'_>) -> Result<Value> {
    match b {
        Builtin::Left => {
            let s = args[0].value(scope)?.to_ruby_s();
            let len = length_arg(&args[1].value(scope)?, scope.v35)?;
            if len < 0 {
                return Err(negative_argument("LEFT", "length"));
            }
            Ok(Value::String(substr(&s, 0, len).unwrap_or_default()))
        }
        Builtin::Right => {
            let s = args[0].value(scope)?.to_ruby_s();
            let len = length_arg(&args[1].value(scope)?, scope.v35)?;
            if len < 0 {
                return Err(negative_argument("RIGHT", "length"));
            }
            Ok(Value::String(substr(&s, -len, len).unwrap_or(s)))
        }
        Builtin::Mid => {
            let s = args[0].value(scope)?.to_ruby_s();
            let offset = length_arg(&args[1].value(scope)?, scope.v35)?;
            if offset < 0 {
                return Err(negative_argument("MID", "offset"));
            }
            let len = length_arg(&args[2].value(scope)?, scope.v35)?;
            if len < 0 {
                return Err(negative_argument("MID", "length"));
            }
            Ok(Value::String(
                substr(&s, offset - 1, len).unwrap_or_default(),
            ))
        }
        Builtin::Len => Ok(Value::from(
            args[0].value(scope)?.to_ruby_s().chars().count(),
        )),
        Builtin::Find => {
            let needle = args[0].value(scope)?.to_ruby_s();
            let haystack = args[1].value(scope)?.to_ruby_s();
            Ok(match haystack.find(&needle) {
                Some(byte) => Value::from(haystack[..byte].chars().count() + 1),
                None => Value::Nil,
            })
        }
        Builtin::Substitute => {
            let original = args[0].value(scope)?.to_ruby_s();
            let search = args[1].value(scope)?.to_ruby_s();
            let replacement = args[2].value(scope)?.to_ruby_s();
            Ok(Value::String(ruby_sub(&original, &search, &replacement)))
        }
        _ => unreachable!(),
    }
}

/// `String#sub(string, replacement)`: first occurrence, with `\0`/`\&`, `\\`,
/// `` \` `` and `\'` expanded in the replacement like Ruby does.
fn ruby_sub(original: &str, search: &str, replacement: &str) -> String {
    let start = match original.find(search) {
        Some(i) => i,
        None => return original.to_string(),
    };
    let end = start + search.len();
    let (pre, post) = (&original[..start], &original[end..]);
    let mut rep = String::new();
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            rep.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('0') | Some('&') => {
                chars.next();
                rep.push_str(search);
            }
            Some('`') => {
                chars.next();
                rep.push_str(pre);
            }
            Some('\'') => {
                chars.next();
                rep.push_str(post);
            }
            Some('\\') => {
                chars.next();
                rep.push('\\');
            }
            Some(d) if d.is_ascii_digit() => {
                chars.next();
            }
            _ => rep.push('\\'),
        }
    }
    format!("{}{}{}", pre, rep, post)
}

fn call_lambda(b: Builtin, args: Vec<Value>, v35: bool) -> Result<Value> {
    let ensure_numeric = numeric_fn(v35);
    let add = |a: &Value, b: &Value| {
        if v35 {
            crate::compat35::arith(BinOp::Add, a, b)
        } else {
            num::add_values(a, b)
        }
    };
    match b {
        Builtin::Abs => {
            let n = ensure_numeric(args.first().unwrap_or(&Value::Nil))?;
            Ok(match n {
                Value::Integer(i) => Value::Integer(i.abs()),
                Value::Decimal(d) => Value::Decimal(d.abs()),
                Value::Float(f) => Value::Float(f.abs()),
                other => other,
            })
        }
        Builtin::And | Builtin::Or => {
            let name = if b == Builtin::And { "AND" } else { "OR" };
            if args.is_empty() {
                return Err(Error::too_few_arguments(name, 0));
            }
            for a in &args {
                let t = logical_arg(name, a)?;
                if b == Builtin::And && !t {
                    return Ok(Value::Bool(false));
                }
                if b == Builtin::Or && t {
                    return Ok(Value::Bool(true));
                }
            }
            Ok(Value::Bool(b == Builtin::And))
        }
        Builtin::Not => Ok(Value::Bool(!args.first().is_some_and(Value::truthy))),
        Builtin::Sum | Builtin::Mul | Builtin::Avg => {
            let name = match b {
                Builtin::Sum => "SUM",
                Builtin::Mul => "MUL",
                _ => "AVG",
            };
            if args.is_empty() {
                return Err(Error::too_few_arguments(name, 0));
            }
            let flat = flatten(args);
            if b == Builtin::Avg && flat.is_empty() {
                return Err(Error::too_few_arguments(name, 0));
            }
            let numbers = flat
                .iter()
                .map(ensure_numeric)
                .collect::<Result<Vec<_>>>()?;
            match b {
                Builtin::Mul => {
                    let mut product = Value::from(1);
                    for n in &numbers {
                        if v35 {
                            product = crate::compat35::arith(BinOp::Mul, &product, n)?;
                        } else {
                            product = num::binop_values(BinOp::Mul, &product, n)?;
                            num::check_limits(&product)?;
                        }
                    }
                    Ok(product)
                }
                _ => {
                    let mut sum = Value::from(0);
                    for n in &numbers {
                        sum = add(&sum, n)?;
                    }
                    if b == Builtin::Sum {
                        return Ok(sum);
                    }
                    if v35 {
                        return crate::compat35::average(&sum, numbers.len());
                    }
                    let total = Num::of(&sum).expect("numeric").to_decimal()?;
                    Ok(Value::Decimal(
                        total.ruby_div(&Decimal::from_i64(numbers.len() as i64)),
                    ))
                }
            }
        }
        Builtin::Max | Builtin::Min => {
            let numbers = flatten(args)
                .iter()
                .map(ensure_numeric)
                .collect::<Result<Vec<_>>>()?;
            let mut best: Option<Value> = None;
            for n in numbers {
                best = match best {
                    None => Some(n),
                    Some(cur) => {
                        let ord = num::cmp(
                            &Num::of(&n).expect("numeric"),
                            &Num::of(&cur).expect("numeric"),
                        )
                        .ok_or_else(|| {
                            Error::incompatible("comparison of Float with Float failed")
                        })?;
                        let better = if b == Builtin::Max {
                            ord.is_gt()
                        } else {
                            ord.is_lt()
                        };
                        Some(if better { n } else { cur })
                    }
                };
            }
            Ok(best.unwrap_or(Value::Nil))
        }
        Builtin::Round => {
            let n = ensure_numeric(args.first().unwrap_or(&Value::Nil))?;
            let places = match args.get(1) {
                None | Some(Value::Nil) => 0,
                Some(p) => num::to_i64(&ensure_numeric(p)?)?,
            };
            round(&n, places)
        }
        Builtin::RoundDown | Builtin::RoundUp => {
            let precision = args.get(1).cloned().unwrap_or(Value::from(0));
            if v35 {
                return crate::compat35::directed_rounding(
                    args.first().unwrap_or(&Value::Nil),
                    &precision,
                    b == Builtin::RoundUp,
                );
            }
            directed_rounding(
                args.first().unwrap_or(&Value::Nil),
                &precision,
                b == Builtin::RoundUp,
            )
        }
        Builtin::Switch => {
            let mut rest = args;
            if rest.is_empty() {
                return Ok(Value::Nil);
            }
            let value = rest.remove(0);
            let default = if rest.len() % 2 == 1 {
                rest.pop()
            } else {
                None
            };
            let mut i = 0;
            while i < rest.len() {
                if rest[i].ruby_eq(&value) {
                    return Ok(rest.get(i + 1).cloned().unwrap_or(Value::Nil));
                }
                i += 2;
            }
            Ok(default.unwrap_or(Value::Nil))
        }
        Builtin::Intercept => intercept(args),
        _ => unreachable!("not a lambda builtin"),
    }
}

// ------------------------------------------------------------------ rounding

/// `Numeric#round(places)`
fn round(n: &Value, places: i64) -> Result<Value> {
    Ok(match n {
        Value::Integer(i) => {
            if places >= 0 {
                Value::Integer(i.clone())
            } else {
                Value::Integer(int_round_half_up(i, places))
            }
        }
        Value::Decimal(d) => Value::Decimal(d.round_to_scale(places, Rounding::HalfUp)),
        Value::Float(f) => {
            if places > 0 {
                Value::Float(float_round(*f, places))
            } else if places == 0 {
                Value::Integer(float_to_int(f.round())?)
            } else {
                Value::Integer(int_round_half_up(&float_to_int(f.trunc())?, places))
            }
        }
        other => other.clone(),
    })
}

fn float_to_int(f: f64) -> Result<BigInt> {
    crate::value::bigint_from_f64(f)
        .ok_or_else(|| Error::invalid_value(crate::value::ruby_float_to_s(f)))
}

fn int_round_half_up(i: &BigInt, places: i64) -> BigInt {
    let p = pow10((-places) as u64);
    let (q, r) = i.abs().div_rem(&p);
    let q = if &r * 2u8 >= p { q + 1u8 } else { q };
    let v = q * &p;
    if i.is_negative() {
        -v
    } else {
        v
    }
}

/// Ruby's `Float#round(ndigits)` for `ndigits > 0` (`round_half_up` in float.c).
fn float_round(x: f64, ndigits: i64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let (_, binexp) = libm::frexp(x);
    let float_dig: i64 = 17;
    let binexp = binexp as i64;
    let overflow = ndigits
        >= float_dig
            - if binexp > 0 {
                binexp / 4
            } else {
                binexp / 3 - 1
            };
    if overflow {
        return x;
    }
    let underflow = ndigits
        < -(if binexp > 0 {
            binexp / 3 + 1
        } else {
            binexp / 4
        });
    if x > 0.0 && underflow {
        return 0.0;
    }
    if ndigits > 14 {
        return Decimal::from_f64(x)
            .map_or(x, |d| d.round_to_scale(ndigits, Rounding::HalfUp).to_f64());
    }
    let s = 10f64.powi(ndigits as i32);
    round_half_up(x, s) / s
}

fn round_half_up(x: f64, s: f64) -> f64 {
    let xs = x * s;
    let mut f = xs.round();
    if s == 1.0 {
        return f;
    }
    if x > 0.0 {
        if (f + 0.5) / s <= x {
            f += 1.0;
        }
    } else if (f - 0.5) / s >= x {
        f -= 1.0;
    }
    f
}

/// `Dentaku::DirectedRounding.call`
fn directed_rounding(numeric: &Value, precision: &Value, ceil: bool) -> Result<Value> {
    let precision = if precision.is_nil() {
        Value::from(0)
    } else {
        precision.clone()
    };
    let precision = num::to_i64(&ensure_numeric(&precision)?)?;
    let n = ensure_numeric(numeric)?;
    let exponent = match &n {
        Value::Integer(i) => Decimal::from_bigint(i).exponent(),
        Value::Float(f) => Decimal::from_f64(*f).map_or(0, |d| d.exponent()),
        Value::Decimal(d) => d.exponent(),
        _ => 0,
    };
    if precision < 0 && -precision > exponent {
        return beyond_digits(&n, precision, ceil);
    }
    let mode = if ceil {
        Rounding::Ceil
    } else {
        Rounding::Floor
    };
    let result = match &n {
        Value::Integer(i) => {
            if precision >= 0 {
                Value::Integer(i.clone())
            } else {
                Value::Integer(
                    Decimal::from_bigint(i)
                        .round_to_scale(precision, mode)
                        .trunc_bigint(),
                )
            }
        }
        Value::Float(f) => {
            let d = Decimal::from_f64(*f)
                .ok_or_else(|| Error::invalid_value(crate::value::ruby_float_to_s(*f)))?;
            Value::Float(d.round_to_scale(precision, mode).to_f64())
        }
        Value::Decimal(d) => Value::Decimal(d.round_to_scale(precision, mode)),
        other => other.clone(),
    };
    if precision <= 0 {
        Ok(Value::Integer(match &result {
            Value::Integer(i) => i.clone(),
            Value::Float(f) => float_to_int(*f)?,
            Value::Decimal(d) => d.trunc_bigint(),
            _ => BigInt::zero(),
        }))
    } else {
        Ok(result)
    }
}

fn beyond_digits(n: &Value, precision: i64, ceil: bool) -> Result<Value> {
    let (positive, negative) = match n {
        Value::Integer(i) => (i.is_positive(), i.is_negative()),
        Value::Float(f) => (*f > 0.0, *f < 0.0),
        Value::Decimal(d) => (d.is_positive(), d.is_negative()),
        _ => (false, false),
    };
    let away_from_zero = if ceil { positive } else { negative };
    if !away_from_zero {
        return Ok(Value::from(0));
    }
    num::check_digits((1 - precision) as f64)?;
    let p = pow10((-precision) as u64);
    Ok(Value::Integer(if positive { p } else { -p }))
}

// ----------------------------------------------------------------- intercept

fn intercept(args: Vec<Value>) -> Result<Value> {
    if args.len() != 2 {
        return Err(Error::argument(
            ArgumentReason::WrongNumberOfArguments,
            "INTERCEPT() requires exactly two arrays of numbers",
        ));
    }
    let (xs, ys) = match (&args[0], &args[1]) {
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => (x, y),
        _ => {
            return Err(Error::invalid_value(
                "INTERCEPT() requires arrays of equal length",
            ))
        }
    };
    let xs = xs
        .iter()
        .map(|v| ensure_numeric(v).map(|n| n.as_f64().unwrap_or(f64::NAN)))
        .collect::<Result<Vec<_>>>()?;
    let ys = ys
        .iter()
        .map(|v| ensure_numeric(v).map(|n| n.as_f64().unwrap_or(f64::NAN)))
        .collect::<Result<Vec<_>>>()?;
    let n = xs.len() as f64;
    let x_avg = xs.iter().sum::<f64>() / n;
    let y_avg = ys.iter().sum::<f64>() / n;
    let xy_sum: f64 = xs
        .iter()
        .zip(&ys)
        .map(|(x, y)| (x_avg - x) * (y_avg - y))
        .sum();
    let x_square_sum: f64 = xs.iter().map(|x| (x_avg - x).powi(2)).sum();
    let slope = xy_sum / x_square_sum;
    let intercept = xs.iter().zip(&ys).map(|(x, y)| y - slope * x).sum::<f64>() / n;
    Decimal::from_f64_digits(intercept, 16)
        .map(Value::Decimal)
        .ok_or_else(|| {
            Error::invalid_value(format!(
                "{} is not a valid BigDecimal",
                crate::value::ruby_float_to_s(intercept)
            ))
        })
}

// ---------------------------------------------------------------------- math

fn math_name(m: MathFn) -> &'static str {
    builtin_table()
        .into_iter()
        .find(|(_, b, ..)| *b == Builtin::Math(m))
        .map(|(n, ..)| n)
        .unwrap_or("math")
}

fn call_math(m: MathFn, values: &[Value], v35: bool) -> Result<Value> {
    let ensure_numeric = numeric_fn(v35);
    let numbers = values
        .iter()
        .map(ensure_numeric)
        .collect::<Result<Vec<_>>>()?;
    let xs: Vec<f64> = numbers
        .iter()
        .map(|n| n.as_f64().unwrap_or(f64::NAN))
        .collect();
    let name = math_name(m);
    let domain = || Error::math_domain(name, &numbers);
    let x = xs.first().copied().unwrap_or(f64::NAN);
    let y = xs.get(1).copied().unwrap_or(f64::NAN);
    let r = match m {
        MathFn::Atan2 => x.atan2(y),
        MathFn::Cos => x.cos(),
        MathFn::Sin => x.sin(),
        MathFn::Tan => x.tan(),
        MathFn::Acos | MathFn::Asin => {
            if !(-1.0..=1.0).contains(&x) {
                return Err(domain());
            }
            if m == MathFn::Acos {
                x.acos()
            } else {
                x.asin()
            }
        }
        MathFn::Atan => x.atan(),
        MathFn::Cosh => x.cosh(),
        MathFn::Sinh => x.sinh(),
        MathFn::Tanh => x.tanh(),
        MathFn::Acosh => {
            if x < 1.0 {
                return Err(domain());
            }
            x.acosh()
        }
        MathFn::Asinh => x.asinh(),
        MathFn::Atanh => {
            if !(-1.0..=1.0).contains(&x) {
                return Err(domain());
            }
            x.atanh()
        }
        MathFn::Exp => x.exp(),
        MathFn::Log => match xs.len() {
            1 => {
                if x < 0.0 {
                    return Err(domain());
                }
                x.ln()
            }
            2 => {
                if x < 0.0 || y < 0.0 {
                    return Err(domain());
                }
                x.ln() / y.ln()
            }
            n => {
                return Err(Error::argument(
                    ArgumentReason::WrongNumberOfArguments,
                    format!("wrong number of arguments (given {}, expected 1..2)", n),
                ))
            }
        },
        MathFn::Log2 | MathFn::Log10 => {
            if x < 0.0 {
                return Err(domain());
            }
            if m == MathFn::Log2 {
                x.log2()
            } else {
                x.log10()
            }
        }
        MathFn::Sqrt => {
            if x < 0.0 {
                return Err(domain());
            }
            x.sqrt()
        }
        MathFn::Cbrt => x.cbrt(),
        MathFn::Frexp => {
            let (frac, exp) = libm::frexp(x);
            return Ok(Value::Array(vec![Value::Float(frac), Value::from(exp)]));
        }
        MathFn::Ldexp => libm::ldexp(x, if y.is_finite() { y.trunc() as i32 } else { 0 }),
        MathFn::Hypot => x.hypot(y),
        MathFn::Erf => libm::erf(x),
        MathFn::Erfc => libm::erfc(x),
        MathFn::Gamma => {
            if x == f64::NEG_INFINITY || (x < 0.0 && x.fract() == 0.0) {
                return Err(domain());
            }
            libm::tgamma(x)
        }
        MathFn::Lgamma => {
            if x == f64::NEG_INFINITY {
                return Err(domain());
            }
            let (v, sign) = libm::lgamma_r(x);
            return Ok(Value::Array(vec![
                Value::Float(v),
                Value::from(if sign < 0 { -1 } else { 1 }),
            ]));
        }
    };
    Ok(Value::Float(r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruby_float_round() {
        assert_eq!(float_round(2.675, 2), 2.68);
        assert_eq!(float_round(1.2349, 3), 1.235);
        assert_eq!(float_round(-1.25, 1), -1.3);
    }

    #[test]
    fn sub_like_ruby() {
        assert_eq!(ruby_sub("hello world", "o", "0"), "hell0 world");
        assert_eq!(ruby_sub("abc", "b", "\\0\\0"), "abbc");
    }
}

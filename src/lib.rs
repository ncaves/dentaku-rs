//! # dentaku
//!
//! A Rust port of the [dentaku](https://github.com/rubysolo/dentaku) Ruby gem
//! (v4.2.1) by Solomon White and contributors, released under the MIT License.
//! The formula language, tokenizer, parser, evaluation rules, built-in
//! functions and parity tests all come from the original gem; this crate
//! re-implements them in Rust. It parses and evaluates the **same formulas** with the **same
//! semantics** (operator precedence, Integer/BigDecimal/Float arithmetic,
//! short-circuiting, built-in functions, CASE statements, nested data, ...).
//!
//! ```
//! use dentaku::{data, Calculator, Value};
//!
//! let calc = Calculator::new();
//! assert_eq!(calc.evaluate("kiwi + 5", &data! { "kiwi" => 2 }), Value::from(7));
//! assert_eq!(calc.evaluate("IF(x > 1, 'big', 'small')", &[("x", 3)]), Value::from("big"));
//! assert_eq!(calc.evaluate_strict("ROUND(7 / 3, 2)", &()).unwrap().to_string(), "2.33");
//! ```
//!
//! | Ruby                                   | Rust                                           |
//! |----------------------------------------|------------------------------------------------|
//! | `Dentaku::Calculator.new`              | [`Calculator::new`]                            |
//! | `calc.evaluate(expr, x: 1)`            | `calc.evaluate(expr, &data!{"x" => 1})`        |
//! | `calc.evaluate!(expr, x: 1)`           | `calc.evaluate_strict(expr, &data!{"x" => 1})` |
//! | `calc.evaluate(expr) { \|e, err\| }`   | `calc.evaluate_with(expr, &(), \|e, err\| ..)` |
//! | `calc.store(x: 1)`                     | `calc.store(&data!{"x" => 1})`                 |
//! | `calc.store_formula(:a, "b * 2")`      | `calc.store_formula("a", "b * 2")`             |
//! | `calc.solve(a: "b + 1", b: "2")`       | `calc.solve([("a", "b + 1"), ("b", "2")])`     |
//! | `calc.solve!(...)`                     | `calc.solve_strict(...)`                       |
//! | `calc.dependencies(expr, data)`        | `calc.dependencies(expr, &data)`               |
//! | `calc.identifiers(expr)`               | `calc.identifiers(expr)`                       |
//! | `calc.add_function(:f, :numeric, ->)`  | `calc.add_function("f", Type::Numeric, Arity::Exact(1), \|args\| ..)` |
//! | `Dentaku(expr, data)`                  | [`evaluate`]                                   |

mod ast;
mod calculator;
mod compat35;
mod datetime;
mod decimal;
mod error;
mod functions;
mod num;
mod parser;
mod tokenizer;
mod value;

use std::cell::RefCell;

pub use ast::{Entry, Node, Type};
pub use calculator::{
    add_global_function, set_aliases, Aliases, Bindings, Calculator, CalculatorOptions, Dialect,
};
pub use decimal::Decimal;
pub use error::{ArgumentReason, Error, ErrorKind, ParseReason, TokenizerReason};
pub use functions::Arity;
pub use indexmap::IndexMap;
pub use num_bigint::BigInt;
pub use value::{local_datetime, Duration, DurationUnit, Value};

/// Builds evaluation data: `data! { "x" => 1, "name" => "abc", "nested" => data!{ "a" => 1 } }`.
#[macro_export]
macro_rules! data {
    () => { $crate::IndexMap::<String, $crate::Value>::new() };
    ($($k:expr => $v:expr),+ $(,)?) => {{
        let mut m = $crate::IndexMap::<String, $crate::Value>::new();
        $( m.insert(($k).to_string(), $crate::Value::from($v)); )+
        m
    }};
}

thread_local! {
    static DEFAULT_CALCULATOR: RefCell<Calculator> = RefCell::new(Calculator::new());
}

/// `Dentaku(expression, data)` / `Dentaku.evaluate`: `Value::Nil` on error.
pub fn evaluate<B: Bindings + ?Sized>(expression: &str, data: &B) -> Value {
    DEFAULT_CALCULATOR.with(|c| c.borrow().evaluate(expression, data))
}

/// `Dentaku!(expression, data)` / `Dentaku.evaluate!`
pub fn evaluate_strict<B: Bindings + ?Sized>(expression: &str, data: &B) -> Result<Value, Error> {
    DEFAULT_CALCULATOR.with(|c| c.borrow().evaluate_strict(expression, data))
}

//! `Dialect::Dentaku35` against results produced by the real dentaku 3.5.6 gem
//! on Ruby 2.7 (see scripts/gen_dentaku35_fixtures.rb).

#![cfg(feature = "json")]

use dentaku::{
    BigInt, Calculator, CalculatorOptions, Decimal, Dialect, ErrorKind, IndexMap, Value,
};
use serde_json::Value as J;

fn decode(v: &J) -> Value {
    match v {
        J::Null => Value::Nil,
        J::Bool(b) => Value::Bool(*b),
        J::String(s) => Value::String(s.clone()),
        J::Number(n) => Value::Float(n.as_f64().unwrap()),
        J::Array(_) => panic!("untagged array"),
        J::Object(o) => {
            let (k, x) = o.iter().next().unwrap();
            match k.as_str() {
                "i" => Value::Integer(x.as_str().unwrap().parse::<BigInt>().unwrap()),
                "d" => Value::Decimal(x.as_str().unwrap().parse::<Decimal>().unwrap()),
                "f" => Value::Float(x.as_f64().unwrap()),
                "a" => Value::Array(x.as_array().unwrap().iter().map(decode).collect()),
                "h" => Value::Hash(
                    x.as_object()
                        .unwrap()
                        .iter()
                        .map(|(k, v)| (k.clone(), decode(v)))
                        .collect(),
                ),
                // Ruby Rational (a/b): we return a BigDecimal of the same value
                "r" => {
                    let s = x.as_str().unwrap();
                    let (a, b) = s.split_once('/').unwrap_or((s, "1"));
                    let (a, b): (f64, f64) = (a.parse().unwrap(), b.parse().unwrap());
                    Value::Float(a / b)
                }
                other => panic!("unknown tag {}", other),
            }
        }
    }
}

fn error_class(kind: &ErrorKind) -> String {
    match kind {
        ErrorKind::UnboundVariable(_) => "Dentaku::UnboundVariableError".into(),
        ErrorKind::Parse(_) => "Dentaku::ParseError".into(),
        ErrorKind::Tokenizer(_) => "Dentaku::TokenizerError".into(),
        ErrorKind::Argument(_) => "Dentaku::ArgumentError".into(),
        ErrorKind::ZeroDivision => "Dentaku::ZeroDivisionError".into(),
        ErrorKind::MathDomain(_) => "Dentaku::MathDomainError".into(),
        ErrorKind::Runtime(class) => class.clone(),
        other => format!("{:?}", other),
    }
}

fn same_type(a: &Value, b: &Value) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

#[test]
fn matches_dentaku_3_5_6_on_ruby_2_7() {
    let fixture: J = serde_json::from_str(include_str!("fixtures/dentaku35.json")).unwrap();
    let data: IndexMap<String, Value> = fixture["data"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), decode(v)))
        .collect();
    let calc = Calculator::with_options(CalculatorOptions {
        dialect: Dialect::Dentaku35,
        ..Default::default()
    });

    let mut failures = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let expr = case["e"].as_str().unwrap();
        let got = calc.evaluate_strict(expr, &data);
        match (case.get("err"), got) {
            (Some(err), Err(e)) => {
                let class = error_class(e.kind());
                if class != err.as_str().unwrap() {
                    failures.push(format!(
                        "{}: ruby raised {} but rust raised {} ({})",
                        expr, err, class, e
                    ));
                }
            }
            (Some(err), Ok(v)) => failures.push(format!(
                "{}: ruby raised {} but rust returned {:?}",
                expr, err, v
            )),
            (None, Err(e)) => failures.push(format!(
                "{}: ruby returned {} but rust raised {:?}",
                expr, case["r"], e
            )),
            (None, Ok(v)) => {
                let rational = case["r"].get("r").is_some();
                let expected = decode(&case["r"]);
                let ok = if rational {
                    (v.as_f64().unwrap() - expected.as_f64().unwrap()).abs() < 1e-12
                } else {
                    expected == v
                        && (same_type(&expected, &v) || matches!(expected, Value::Array(_)))
                };
                if !ok {
                    failures.push(format!("{}: ruby={:?} rust={:?}", expr, expected, v));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn bigdecimal_2_division_precision() {
    // 350 / 30 on Ruby 2.7 (bigdecimal 2.0) keeps 18 decimals
    let calc = Calculator::with_options(CalculatorOptions {
        dialect: Dialect::Dentaku35,
        ..Default::default()
    });
    assert_eq!(
        calc.evaluate_strict("350 / 30", &()).unwrap().to_string(),
        "11.666666666666666667"
    );
}

//! Expectations ported from the Ruby gem's spec suite (spec/calculator_spec.rb,
//! spec/builtin_functions_spec.rb, ...). Equality is Ruby's `==`, so `eq(1)`
//! also matches `BigDecimal("1")` and `1.0`, exactly like RSpec's `eq`.

use dentaku::{data, Arity, Calculator, CalculatorOptions, ErrorKind, IndexMap, Type, Value};

fn ev(expr: &str) -> Value {
    Calculator::new().evaluate(expr, &())
}

fn ev_with<B: dentaku::Bindings + ?Sized>(expr: &str, data: &B) -> Value {
    Calculator::new().evaluate(expr, data)
}

fn strict(expr: &str) -> Result<Value, dentaku::Error> {
    Calculator::new().evaluate_strict(expr, &())
}

fn dec(s: &str) -> Value {
    Value::Decimal(s.parse().unwrap())
}

fn arr(v: Vec<i64>) -> Value {
    Value::from(v)
}

#[test]
fn arithmetic() {
    assert_eq!(ev("7+3"), Value::from(10));
    assert_eq!(ev("2 -1"), Value::from(1));
    assert_eq!(ev("-1 + 2"), Value::from(1));
    assert_eq!(ev("1 - 2"), Value::from(-1));
    assert_eq!(ev("1 - - 2"), Value::from(3));
    assert_eq!(ev("-1 - - 2"), Value::from(1));
    assert_eq!(ev("1 - - - 2"), Value::from(-1));
    assert_eq!(ev("(-1 + 2)"), Value::from(1));
    assert_eq!(ev("-(1 + 2)"), Value::from(-3));
    assert_eq!(ev("2 ^ - 1"), Value::from(0.5));
    assert_eq!(ev("2 ^ -(3 - 2)"), Value::from(0.5));
    assert_eq!(ev("(2 + 3) - 1"), Value::from(4));
    assert_eq!(ev("(-2 + 3) - 1"), Value::from(0));
    assert_eq!(ev("(-2 - 3) - 1"), Value::from(-6));
    assert_eq!(ev("1353+91-1-3322-22"), Value::from(-1901));
    assert_eq!(ev("1 + -(2 ^ 2)"), Value::from(-3));
    assert_eq!(ev_with("3 + -num", &[("num", 2)]), Value::from(1));
    assert_eq!(ev_with("-num + 3", &[("num", 2)]), Value::from(1));
    assert_eq!(ev("10 ^ 2"), Value::from(100));
    assert_eq!(ev("0 * 10 ^ -5"), Value::from(0));
    assert_eq!(ev("3 + 0 * -3"), Value::from(3));
    assert_eq!(ev("3 + 0 / -3"), Value::from(3));
    assert_eq!(ev("0.253/0.253"), Value::from(1));
    assert_eq!(ev_with("0.253/d", &[("d", 0.253)]), Value::from(1));
    assert_eq!(
        ev_with("x * y", &[("x", ".123"), ("y", "100")]),
        Value::from(12.3)
    );
    assert_eq!(ev_with("a/b", &[("a", "10"), ("b", "2")]), Value::from(5));
    assert_eq!(ev("1 << 3"), Value::from(8));
    assert_eq!(ev("0xFF >> 6"), Value::from(3));
    assert_eq!(ev("15 % 8"), Value::from(7));
    assert_eq!(ev("15 % (4 * 2)"), Value::from(7));
    assert_eq!(ev("5+3"), Value::from(8));
    assert_eq!(ev("(1+1+1)/3*100"), Value::from(100));
    assert_eq!(ev_with("-negative", &[("negative", -1)]), Value::from(1));
    assert_eq!(ev_with("-negative", &[("negative", "-1")]), Value::from(1));
    assert_eq!(
        ev_with("-negative - 1", &[("negative", "-1")]),
        Value::from(0)
    );
    assert_eq!(
        ev_with("-(negative) - 1", &[("negative", "1")]),
        Value::from(-2)
    );
    assert_eq!(ev_with("foo * 1.5", &[("foo", 2)]), Value::from(3));
    assert_eq!(ev("2 + 3 * 4"), Value::from(14));
    assert_eq!(ev("2 ^ 3 ^ 2"), Value::from(64)); // left associative, like the gem
}

#[test]
fn result_types_follow_ruby() {
    assert!(matches!(ev("7 + 3"), Value::Integer(_)));
    assert!(matches!(ev("10 / 4"), Value::Decimal(_)));
    assert_eq!(ev("10 / 4"), dec("2.5"));
    assert_eq!(ev("1 / 3").to_string(), format!("0.{}", "3".repeat(32)));
    assert!(matches!(ev("1.5 * 2"), Value::Decimal(_)));
    assert!(matches!(ev("SQRT(4)"), Value::Float(_)));
    assert_eq!(ev("CONCAT('x', 1.5)"), Value::from("x0.15e1"));
}

#[test]
fn percentages() {
    let v = ev("60% * 1").as_f64().unwrap();
    assert!((v - 0.6).abs() < 1e-12);
    assert_eq!(ev("50% + 50%"), Value::from(1.0));
}

#[test]
fn variables_and_identifiers() {
    assert_eq!(ev_with("pears * 2", &[("pears", 5)]), Value::from(10));
    assert_eq!(ev_with("foo * 2", &[("FOO", 4)]), Value::from(8));
    assert_eq!(ev_with("1foo * 2", &[("1foo", 2)]), Value::from(4));
    assert_eq!(
        ev_with("`foo1 bar` * 2", &[("foo1 bar", 2)]),
        Value::from(4)
    );
    assert_eq!(
        ev_with("`foo1-bar` * 2", &[("foo1-bar", 4)]),
        Value::from(8)
    );

    let mut calc = Calculator::new();
    calc.store(&data! { "monkeys" => 3 });
    assert_eq!(calc.evaluate("monkeys / 1.5", &()), Value::from(2));
}

#[test]
fn nested_data_and_access() {
    let mut calc = Calculator::new();
    calc.store(&data! { "a" => data! { "basket" => data! { "of" => "apples" } }, "b" => 2 });
    assert_eq!(
        calc.evaluate_strict("a.basket.of", &()).unwrap(),
        Value::from("apples")
    );
    assert_eq!(
        calc.evaluate_strict("`a.basket.of`", &()).unwrap(),
        Value::from("apples")
    );
    assert_eq!(calc.evaluate_strict("b", &()).unwrap(), Value::from(2));

    let c = Calculator::new();
    let d = data! { "a" => vec![1, 2, 3] };
    assert_eq!(c.evaluate_strict("a[0]", &d).unwrap(), Value::from(1));
    assert_eq!(
        c.evaluate_strict("a[x+1]", &data! { "a" => vec![1, 2, 3], "x" => 1 })
            .unwrap(),
        Value::from(3)
    );
    assert_eq!(
        c.evaluate_strict("a[1]", &[("a", "abc")]).unwrap(),
        Value::from("b")
    );
    assert_eq!(
        c.evaluate_strict("{1,2,3}", &()).unwrap(),
        arr(vec![1, 2, 3])
    );
    let items = data! { "items" => vec![Value::hash([("name", "x")])] };
    assert_eq!(
        c.evaluate_strict("items[0].name", &items).unwrap(),
        Value::from("x")
    );
}

#[test]
fn logic() {
    assert_eq!(ev_with("IF(a,1,0)", &[("a", Value::Nil)]), Value::from(0));
    assert_eq!(ev("IF(null, 1, 2)"), Value::from(2));
    assert_eq!(
        ev_with("if(foo < 8, 10, 20)", &[("foo", 2)]),
        Value::from(10)
    );
    assert_eq!(
        ev_with("if (foo < 8, 10, 20)", &[("foo", 9)]),
        Value::from(20)
    );
    assert_eq!(ev("if (-1 < 5, -1, 5)"), Value::from(-1));
    assert_eq!(ev("if (-1 = -1, -1, 5)"), Value::from(-1));
    let c = Calculator::new();
    assert_eq!(
        c.evaluate_strict("a OR b", &[("a", true)]).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("a OR b", &[("b", true)]).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("a AND b", &[("a", false)]).unwrap(),
        Value::from(false)
    );
    assert_eq!(
        c.evaluate_strict("true XOR false", &()).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("1 > 2 XOR 3 < 4", &()).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("true XOR true OR true", &()).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("true OR true XOR true", &()).unwrap(),
        Value::from(false)
    );
    assert_eq!(
        c.evaluate_strict("XOR(true, false, true)", &()).unwrap(),
        Value::from(false)
    );
    assert_eq!(
        c.evaluate_strict("XOR (true, false)", &()).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("NOT true", &()).unwrap(),
        Value::from(false)
    );
    assert_eq!(
        c.evaluate_strict("NOT NOT true", &()).unwrap(),
        Value::from(true)
    );
    assert_eq!(c.evaluate_strict("!true", &()).unwrap(), Value::from(false));
    assert_eq!(
        c.evaluate_strict("!!a", &[("a", true)]).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("!(1 > 2)", &()).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("a != 1", &[("a", 2)]).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("NOT a > 5", &[("a", 3)]).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("!a = b", &[("a", 1), ("b", 1)]).unwrap(),
        Value::from(false)
    );
    assert_eq!(
        c.evaluate_strict("NOT a AND b", &[("a", true), ("b", true)])
            .unwrap(),
        Value::from(false)
    );
    assert_eq!(
        c.evaluate_strict("NOT a OR b", &[("a", true), ("b", true)])
            .unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("NOT(false)", &()).unwrap(),
        Value::from(true)
    );
}

#[test]
fn rounding() {
    assert_eq!(ev("round(8.2)"), Value::from(8));
    assert_eq!(ev("round(8.8)"), Value::from(9));
    assert_eq!(ev("round(8.75, 1)"), dec("8.8"));
    assert_eq!(
        ev_with("ROUND(apples * 0.93)", &[("apples", 10)]),
        Value::from(9)
    );
    assert_eq!(ev("round(-1.23, 1)"), dec("-1.2"));
    assert_eq!(ev("round (5.1)"), Value::from(5));
    assert_eq!(ev("abs(-2.2)"), Value::from(2.2));
    assert_eq!(ev("abs(5)"), Value::from(5));
    assert_eq!(ev_with("ABS(x * -1)", &[("x", 10)]), Value::from(10));

    assert_eq!(ev("roundup(1.234)"), Value::from(2));
    assert_eq!(ev("roundup(1.234, 2)"), Value::from(1.24));
    assert_eq!(ev_with("roundup(x, 1)", &[("x", 0.7)]), Value::from(0.7));
    assert_eq!(ev_with("roundup(x, 2)", &[("x", 0.07)]), Value::from(0.07));
    assert_eq!(ev("roundup(1.2341, 3)"), dec("1.235"));
    assert_eq!(
        ev_with("roundup(x, 3)", &[("x", 1.2341)]),
        Value::from(1.235)
    );
    assert_eq!(
        ev_with("roundup(x, -1)", &[("x", 1234.5)]),
        Value::from(1240)
    );
    assert_eq!(ev("roundup(7, -2)"), Value::from(100));
    assert_eq!(ev_with("roundup(x, -3)", &[("x", 7.5)]), Value::from(1000));
    assert_eq!(ev("roundup(-7, -2)"), Value::from(0));
    assert_eq!(ev("roundup(0, -2)"), Value::from(0));
    assert_eq!(strict("roundup(-7, -1000000000)").unwrap(), Value::from(0));

    assert_eq!(ev("rounddown(1.234)"), Value::from(1));
    assert_eq!(ev("rounddown(1.234, 2)"), Value::from(1.23));
    assert_eq!(
        ev_with("rounddown(x, 2)", &[("x", 0.29)]),
        Value::from(0.29)
    );
    assert_eq!(
        ev_with("rounddown(x, 2)", &[("x", 1.15)]),
        Value::from(1.15)
    );
    assert_eq!(ev("rounddown(1.2349, 3)"), dec("1.234"));
    assert_eq!(
        ev_with("rounddown(x, -1)", &[("x", 1234.5)]),
        Value::from(1230)
    );
    assert_eq!(ev("rounddown(7, -2)"), Value::from(0));
    assert_eq!(ev("rounddown(-7, -2)"), Value::from(-100));
    assert_eq!(
        ev_with("rounddown(x, -3)", &[("x", -7.5)]),
        Value::from(-1000)
    );
}

#[test]
fn aggregate_functions() {
    assert_eq!(ev("SUM(1, 2, 3)"), Value::from(6));
    assert_eq!(ev("SUM({1, 2}, 3)"), Value::from(6));
    assert_eq!(ev("AVG(1, 2, 3)"), Value::from(2));
    assert_eq!(ev("MAX(1, 2.5, 2)"), Value::from(2.5));
    assert_eq!(ev("MIN(3, 1, 2)"), Value::from(1));
    assert_eq!(ev("MUL(2, 3, 4)"), Value::from(24));
    assert_eq!(ev("COUNT({1, 2, 3})"), Value::from(3));
    assert_eq!(ev("COUNT(1, 2)"), Value::from(2));
    assert_eq!(
        ev("SWITCH(2, 1, 'one', 2, 'two', 'other')"),
        Value::from("two")
    );
    assert_eq!(
        ev("SWITCH(9, 1, 'one', 2, 'two', 'other')"),
        Value::from("other")
    );
    assert_eq!(ev("AND(true, true)"), Value::from(true));
    assert_eq!(ev("OR(false, true)"), Value::from(true));
}

#[test]
fn enumerable_functions() {
    let c = Calculator::new();
    let xs = data! { "xs" => vec![1, 2, 3, 4] };
    assert_eq!(
        c.evaluate_strict("map(xs, x, x * 2)", &xs).unwrap(),
        arr(vec![2, 4, 6, 8])
    );
    assert_eq!(
        c.evaluate_strict("map({1,2,3,4}, x, x * 2)", &()).unwrap(),
        arr(vec![2, 4, 6, 8])
    );
    assert_eq!(
        c.evaluate_strict("filter(xs, x, x > 2)", &xs).unwrap(),
        arr(vec![3, 4])
    );
    assert_eq!(
        c.evaluate_strict("any(xs, x, x > 3)", &xs).unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("all(xs, x, x > 3)", &xs).unwrap(),
        Value::from(false)
    );
    assert_eq!(
        c.evaluate_strict("reduce(xs, sum, x, sum + x, 0)", &xs)
            .unwrap(),
        Value::from(10)
    );
    let users = data! { "users" => vec![Value::hash([("age", 30)]), Value::hash([("age", 40)])] };
    assert_eq!(
        c.evaluate_strict("pluck(users, age)", &users).unwrap(),
        arr(vec![30, 40])
    );
    assert_eq!(
        c.evaluate_strict("map(users, u, u.age + 1)", &users)
            .unwrap(),
        arr(vec![31, 41])
    );
    assert_eq!(
        c.evaluate_strict("sum(map(users, u, u.age))", &users)
            .unwrap(),
        Value::from(70)
    );
}

#[test]
fn string_functions() {
    assert_eq!(ev("LEFT('ABCD', 2)"), Value::from("AB"));
    assert_eq!(ev("RIGHT('ABCD', 2)"), Value::from("CD"));
    assert_eq!(ev("RIGHT('AB', 5)"), Value::from("AB"));
    assert_eq!(ev("MID('ABCDEFG', 4, 3)"), Value::from("DEF"));
    assert_eq!(ev("LEN('ABCD')"), Value::from(4));
    assert_eq!(ev("FIND('BC', 'ABCD')"), Value::from(2));
    assert_eq!(ev("FIND('Z', 'ABCD')"), Value::Nil);
    assert_eq!(ev("SUBSTITUTE('ABCD', 'BC', 'XY')"), Value::from("AXYD"));
    assert_eq!(ev("CONCAT('a', 'b', 1)"), Value::from("ab1"));
    assert_eq!(ev("CONTAINS('b', 'abc')"), Value::from(true));
    assert_eq!(ev("'abc' = 'abc'"), Value::from(true));
}

#[test]
fn case_statements() {
    let formula = "
      CASE fruit
      WHEN 'apple'
        THEN 1 * quantity
      WHEN 'banana'
        THEN 2 * quantity
      ELSE
        3 * quantity
      END";
    let c = Calculator::new();
    let apple = data! { "quantity" => 3, "fruit" => "apple" };
    let banana = data! { "quantity" => 3, "fruit" => "banana" };
    let kiwi = data! { "quantity" => 3, "fruit" => "kiwi" };
    assert_eq!(c.evaluate(formula, &apple), Value::from(3));
    assert_eq!(c.evaluate(formula, &banana), Value::from(6));
    assert_eq!(
        c.evaluate(&format!("2 + {}", formula), &apple),
        Value::from(5)
    );
    assert_eq!(
        c.evaluate(&format!("2 + {}", formula), &kiwi),
        Value::from(11)
    );
    assert_eq!(
        c.evaluate(&format!("{} + 2", formula), &banana),
        Value::from(8)
    );

    let complex_when = "CASE number WHEN (2 * 2) THEN 1 WHEN (2 * 3) THEN 2 END";
    assert_eq!(c.evaluate(complex_when, &[("number", 4)]), Value::from(1));
    assert_eq!(c.evaluate(complex_when, &[("number", 6)]), Value::from(2));

    let err = c
        .evaluate_strict("CASE number WHEN 42 THEN 1 END", &[("number", 2)])
        .unwrap_err();
    assert_eq!(err.message(), "No block matched the switch value '2'");

    assert_eq!(
        c.evaluate_strict(
            "CASE x WHEN 1 THEN NOT a ELSE !b END",
            &data! { "x" => 2, "a" => true, "b" => false }
        )
        .unwrap(),
        Value::from(true)
    );
    assert_eq!(
        c.evaluate_strict("CASE x WHEN 1 THEN -1 ELSE -2 END", &[("x", 1)])
            .unwrap(),
        Value::from(-1)
    );
    assert_eq!(
        c.evaluate_strict("CASE x WHEN -1 THEN 2 END", &[("x", -1)])
            .unwrap(),
        Value::from(2)
    );
    assert_eq!(
        c.evaluate_strict("CASE -x WHEN -1 THEN 2 END", &[("x", 1)])
            .unwrap(),
        Value::from(2)
    );

    let nested = "CASE fruit WHEN 'apple' THEN 1 * quantity WHEN 'banana' THEN CASE quantity WHEN 1 THEN 2 WHEN 10 THEN CASE type WHEN 'organic' THEN 5 END END END";
    let d = data! { "fruit" => "banana", "quantity" => 10, "type" => "organic" };
    assert_eq!(c.evaluate(nested, &d), Value::from(5));
}

#[test]
fn dates() {
    let c = Calculator::new();
    assert_eq!(
        c.evaluate_strict("2020-01-01 - 2019-12-31", &()).unwrap(),
        Value::from(1)
    );
    let raw = Calculator::with_options(CalculatorOptions {
        raw_date_literals: false,
        ..Default::default()
    });
    assert_eq!(
        raw.evaluate_strict("2020-01-01", &()).unwrap(),
        Value::from(2018)
    );

    let value = dentaku::local_datetime(2023, 7, 13, 10, 42, 11).unwrap();
    let d = data! { "value" => value.clone() };
    // DateTime >> keeps the original UTC offset (as Ruby does), so compare wall-clock time
    let wall = |e: &str| match c.evaluate_strict(e, &d).unwrap() {
        Value::DateTime(dt) => dt.format("%Y-%m-%dT%H:%M:%S").to_string(),
        other => panic!("not a datetime: {:?}", other),
    };
    assert_eq!(wall("value + duration(1, month)"), "2023-08-13T10:42:11");
    assert_eq!(wall("value - duration(1, day)"), "2023-07-12T10:42:11");
    assert_eq!(wall("value - duration(1, year)"), "2022-07-13T10:42:11");
    assert_eq!(wall("value - duration(2, days)"), "2023-07-11T10:42:11");
    assert_eq!(
        c.evaluate_strict("value > 2023-01-01", &d).unwrap(),
        Value::from(true)
    );
}

#[test]
fn errors() {
    let c = Calculator::new();
    let e = c.evaluate_strict("x + 1", &()).unwrap_err();
    assert_eq!(e.unbound_variables().to_vec(), vec!["x".to_string()]);
    assert_eq!(c.evaluate("x + 1", &()), Value::Nil);
    assert_eq!(
        *c.evaluate_strict("1 / 0", &()).unwrap_err().kind(),
        ErrorKind::ZeroDivision
    );
    assert!(matches!(
        c.evaluate_strict("'abc' + 1", &()).unwrap_err().kind(),
        ErrorKind::Parse(_)
    ));
    assert!(matches!(
        c.evaluate_strict("(1 + 2", &()).unwrap_err().kind(),
        ErrorKind::Tokenizer(_)
    ));
    assert!(matches!(
        c.evaluate_strict("FOO(1)", &()).unwrap_err().kind(),
        ErrorKind::Parse(_)
    ));
    let mut got = None;
    c.evaluate_with("1 / 0", &(), |expr, err| {
        got = Some((expr.to_string(), err.message().to_string()));
        Value::from(-1)
    });
    assert_eq!(got.unwrap().0, "1 / 0");
}

#[test]
fn dependencies_and_identifiers() {
    let c = Calculator::new();
    assert_eq!(c.dependencies("x + y", &()).unwrap(), vec!["x", "y"]);
    assert_eq!(c.dependencies("x + y", &[("x", 1)]).unwrap(), vec!["y"]);
    assert_eq!(c.dependencies("IF(true, x, y)", &()).unwrap(), vec!["x"]);
    assert_eq!(c.identifiers("IF(true, x, y)").unwrap(), vec!["x", "y"]);
    assert_eq!(
        c.dependencies("map(items, i, i.price * qty)", &()).unwrap(),
        vec!["items", "qty"]
    );
}

#[test]
fn solve() {
    let mut c = Calculator::new();
    c.store(&[("apples", 3)]);
    let r = c
        .solve_strict([
            ("weekly_fruit_budget", "weekly_apple_budget + pear * 4"),
            ("weekly_apple_budget", "apples * 7"),
            ("pear", "1"),
        ])
        .unwrap();
    assert_eq!(r["weekly_apple_budget"], Value::from(21));
    assert_eq!(r["weekly_fruit_budget"], Value::from(25));
    assert_eq!(r.keys().next().unwrap(), "weekly_fruit_budget");

    let r = c.solve([("a", "b + 1"), ("b", "1 / 0")]);
    assert!(r["a"].is_err());
    assert!(r["b"].is_err());

    let cyclic = c.solve_strict([("a", "b + 1"), ("b", "a + 1")]);
    assert_eq!(*cyclic.unwrap_err().kind(), ErrorKind::Cyclic);
}

#[test]
fn custom_functions_and_aliases() {
    let mut c = Calculator::new();
    c.add_function("double", Type::Numeric, Arity::Exact(1), |args| {
        dentaku::evaluate_strict("x * 2", &[("x", args[0].clone())])
    });
    c.add_function("greet", Type::String, Arity::AtLeast(0), |args| {
        Ok(Value::from(format!(
            "hola {}",
            args.iter()
                .map(|a| a.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        )))
    });
    assert_eq!(
        c.evaluate_strict("DOUBLE(21)", &()).unwrap(),
        Value::from(42)
    );
    assert_eq!(
        c.evaluate_strict("greet('ana', 'bo')", &()).unwrap(),
        Value::from("hola ana bo")
    );

    let mut aliases = IndexMap::new();
    aliases.insert("round".to_string(), vec!["redondear".to_string()]);
    let c = Calculator::with_options(CalculatorOptions {
        aliases: Some(aliases),
        ..Default::default()
    });
    assert_eq!(
        c.evaluate_strict("REDONDEAR(1.26, 1)", &()).unwrap(),
        dec("1.3")
    );
}

#[test]
fn stored_formulas() {
    let mut c = Calculator::new();
    c.store_formula("area", "length * width").unwrap();
    assert_eq!(
        c.evaluate_strict("area", &[("length", 5), ("width", 5)])
            .unwrap(),
        Value::from(25)
    );
}

#[test]
fn module_level_helpers() {
    assert_eq!(dentaku::evaluate("1 + 1", &()), Value::from(2));
    assert_eq!(
        dentaku::evaluate_strict("kiwi + 5", &data! { "kiwi" => 2 }).unwrap(),
        Value::from(7)
    );
}

#[cfg(feature = "json")]
#[test]
fn json_data() {
    let data: serde_json::Value =
        serde_json::json!({ "precio": 100, "descuento": 0.15, "cliente": { "vip": true } });
    let c = Calculator::new();
    let v = c
        .evaluate_strict("IF(cliente.vip, precio * (1 - descuento), precio)", &data)
        .unwrap();
    assert!((v.as_f64().unwrap() - 85.0).abs() < 1e-9);
}

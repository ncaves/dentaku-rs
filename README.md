# dentaku (Rust)

> **Créditos:** este proyecto es un port a Rust de **[dentaku](https://github.com/rubysolo/dentaku)**,
> la gema Ruby creada por [Solomon White (@rubysolo)](https://github.com/rubysolo) y sus
> [contribuidores](https://github.com/rubysolo/dentaku/graphs/contributors).
> Todo el diseño del lenguaje de fórmulas, el tokenizer, el parser, las reglas de evaluación,
> las funciones built-in y los casos de prueba provienen de ese trabajo; este repo solo los
> reimplementa en Rust. Si usas Ruby, usa la gema original. ¡Gracias a sus autores!

Port a Rust de la gema Ruby [dentaku](https://github.com/rubysolo/dentaku) **v4.2.1**.
Acepta exactamente la misma sintaxis de fórmulas y reproduce su semántica:

- Mismo tokenizer (mismas regex, mismo orden de scanners, case-insensitive, comentarios `/* */`, aliases).
- Mismo parser (algoritmo de pilas de `Dentaku::Parser`): precedencia, asociatividad (`2^3^2 = 64`),
  `%` como módulo o porcentaje (`50%`), `CASE ... WHEN ... THEN ... ELSE ... END` anidados, `{1,2}`, `a[0]`, `a[0].campo`.
- Misma aritmética: `Integer` / `BigDecimal` / `Float` como en Ruby
  (`10 / 4` → BigDecimal `2.5`, división con la precisión de BigDecimal ≥ 3.1, `7 + 3` → Integer, `SQRT` → Float).
- Mismas validaciones en parseo (`'abc' + 1` → `ParseError`) y errores en ejecución.
- Short-circuit de `AND`/`OR`/`IF`/`CASE` también en el análisis de dependencias.
- Todas las funciones built-in: `IF NOT AND OR XOR SWITCH ROUND ROUNDUP ROUNDDOWN ABS SUM AVG MIN MAX MUL COUNT
  INTERCEPT MAP FILTER ANY ALL PLUCK REDUCE DURATION LEFT RIGHT MID LEN FIND SUBSTITUTE CONCAT CONTAINS`
  y las de `Math` (`SQRT LOG LOG10 LOG2 EXP SIN COS ... GAMMA ERF HYPOT ...`).
- Datos anidados (`cliente.vip`), fechas (`2024-01-15 + DURATION(1, month)`), variables case-insensitive.

## Dialecto dentaku 3.5 (Ruby 2.7)

Por defecto se emula dentaku **4.2**. Para reproducir **dentaku 3.5.x sobre Ruby 2.7** (bigdecimal 2.0) exactamente:

```rust
use dentaku::{Calculator, CalculatorOptions, Dialect};
let calc = Calculator::with_options(CalculatorOptions { dialect: Dialect::Dentaku35, ..Default::default() });
```

Replica el tokenizer/parser 3.5 (sin `NOT`/`!`/`xor` como operadores ni `.miembro`), el `cast` por `to_s`
(los floats pasan a BigDecimal), la coerción Float→BigDecimal a 16 dígitos, la precisión de división de
bigdecimal 2.0, `ROUNDUP`/`ROUNDDOWN` vía floats, `XOR` = exactamente uno, `nil[...]` → `NoMethodError`
(`ErrorKind::Runtime`), dependencias sin short-circuit y la ausencia de `MUL`. Verificado contra la gema real
(`tests/dentaku35.rs`, generado con `scripts/gen_dentaku35_fixtures.rb`).

## Uso

```rust
use dentaku::{data, Calculator, Value, Type, Arity};

let mut calc = Calculator::new();

// evaluate (devuelve Value::Nil si hay error, como en Ruby)
let v = calc.evaluate("IF(ventas > 100, ventas * 10%, 0)", &data! { "ventas" => 250 });

// evaluate! -> Result
let v = calc.evaluate_strict("ROUND(sueldo / 30 * dias, 2)", &data! { "sueldo" => 1000, "dias" => 7 })?;

// datos desde JSON
let json: serde_json::Value = serde_json::from_str(r#"{"cliente": {"vip": true}, "precio": 100}"#)?;
let v = calc.evaluate_strict("IF(cliente.vip, precio * 0.9, precio)", &json)?;

// funciones propias (calculator.add_function(:doble, :numeric, ->(x) { x * 2 }))
calc.add_function("doble", Type::Numeric, Arity::Exact(1), |args| {
    dentaku::evaluate_strict("x * 2", &[("x", args[0].clone())])
});

// memoria, fórmulas guardadas, solve / solve!
calc.store(&data! { "manzanas" => 3 });
calc.store_formula("total", "manzanas * precio")?;
let r = calc.solve_strict([("a", "b + 1"), ("b", "manzanas * 2")])?;
```

| Ruby | Rust |
|------|------|
| `Dentaku::Calculator.new(case_sensitive: true)` | `Calculator::with_options(CalculatorOptions { case_sensitive: true, ..Default::default() })` |
| `calc.evaluate(expr, x: 1)` | `calc.evaluate(expr, &data!{"x" => 1})` |
| `calc.evaluate!(expr, x: 1)` | `calc.evaluate_strict(expr, &data!{"x" => 1})` |
| `calc.evaluate(expr) { \|expr, err\| ... }` | `calc.evaluate_with(expr, &(), \|expr, err\| ...)` |
| `calc.store(x: 1)` / `calc.store_formula(:a, "...")` | `calc.store(&data!{"x" => 1})` / `calc.store_formula("a", "...")` |
| `calc.solve(...)` / `calc.solve!(...)` | `calc.solve([...])` / `calc.solve_strict([...])` |
| `calc.dependencies(expr)` / `calc.identifiers(expr)` | `calc.dependencies(expr, &())` / `calc.identifiers(expr)` |
| `Dentaku::Calculator.add_function(...)` | `dentaku::add_global_function(...)` |
| `Dentaku.aliases = {round: ['redondear']}` | `dentaku::set_aliases(...)` o `CalculatorOptions { aliases: Some(..) }` |
| `Dentaku('1 + 1')` | `dentaku::evaluate("1 + 1", &())` |

`Value` conserva el tipo Ruby: `Integer(BigInt)`, `Decimal` (BigDecimal), `Float`, `String`, `Bool`, `Nil`,
`Array`, `Hash`, `Date`, `DateTime`, `Duration`. `==` entre valores sigue la semántica de Ruby (`1 == 1.0`).
`Display` imprime decimales en notación plana (`2.5`); `to_ruby_s()` da el `to_s` de Ruby (`0.25e1`).

## Gema Ruby (`dentaku_rs`): usar el motor Rust desde Rails

El repo también es una gema que **reemplaza `Dentaku::Calculator`** por la versión Rust, sin tocar el
resto de dentaku (AST, `FunctionRegistry`, clases de error), así el código existente no cambia:

```ruby
# Gemfile (requiere Rust/cargo en la máquina que hace `bundle install`)
gem "dentaku"   # se mantiene: AST, errores, validaciones
gem "dentaku_rs", git: "https://github.com/ncaves/dentaku-rs", require: "dentaku_rs/replace"
```

```ruby
calc = Dentaku::Calculator.new            # => DentakuRs::Calculator (Rust)
calc.add_function(:doble, :numeric, ->(x) { x * 2 })   # las funciones propias se ejecutan en Ruby
calc.store(precio: 100)
calc.evaluate!("doble(precio) * 1.5")     # => 0.3e3 (BigDecimal, igual que dentaku)
Dentaku::RubyCalculator                   # la calculadora Ruby original sigue disponible
```

- El dialecto se elige solo según la versión de dentaku instalada (3.5.x → `Dialect::Dentaku35`);
  se puede forzar con `DentakuRs.dialect = "4.2"` o `Dentaku::Calculator.new(dialect: "3.5")`.
- Devuelve los mismos tipos (`Integer`, `BigDecimal`, `Float`, `Date`/`DateTime`) y lanza las mismas
  excepciones (`Dentaku::UnboundVariableError`, `Dentaku::ParseError`, ..., y las de Ruby como `NoMethodError`).
- `ast`, `store_formula` y lo no portado se delegan a la calculadora Ruby original.
- Usa `fiddle` (stdlib) sobre `libdentaku_ffi` (crate `ffi/`): no necesita compilar C ni `libclang`.
- Tests: `cargo build --release -p dentaku_ffi && ruby -Ilib test/dentaku_rs_test.rb`.

## Diferencias conocidas con la gema

- `Integer ** -n` devuelve un `Decimal` (Ruby devuelve `Rational`); `fecha - fecha` devuelve días como
  `Integer`/`Decimal` (Ruby: `Rational`). Los valores numéricos son iguales.
- `BigDecimal ** no-entero` y las funciones de `Math` se calculan en `f64` (Ruby usa más dígitos en el primer caso).
- Las claves de hashes siempre son `String` (Ruby distingue `:sym` de `"str"` en `h["clave"]`).
- `solve` devuelve `Result` por clave en vez de `:undefined`; un error de parseo en `solve` se reporta en esa clave.
- No portado: `humanize`/visitors, `callback` de `add_function`, valores `Proc` (lambdas) en los datos,
  cachés de identificadores/orden de dependencias (sí hay caché de AST: `CalculatorOptions { cache_ast: true }`).

## Tests

`cargo test` corre los tests de paridad (`tests/parity.rs`) portados de los specs de la gema.

## Licencia

MIT. Incluye el aviso de copyright de la gema original (© 2012 Solomon White), de la que este
proyecto es una obra derivada. Ver [LICENSE](LICENSE).

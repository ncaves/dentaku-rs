# frozen_string_literal: true

# Generates tests/fixtures/dentaku35.json: synthetic formulas evaluated by the
# real dentaku 3.5.6 gem on Ruby 2.7, used by tests/dentaku35.rs to check
# Dialect::Dentaku35 result by result.
#
#   gem install dentaku -v 3.5.6
#   ruby scripts/gen_dentaku35_fixtures.rb > tests/fixtures/dentaku35.json
require "json"
require "bigdecimal"
require "dentaku"

abort "needs dentaku 3.5.x (got #{Dentaku::VERSION})" unless Dentaku::VERSION.start_with?("3.5")

def enc(v)
  case v
  when Integer then { "i" => v.to_s }
  when BigDecimal then { "d" => v.to_s("F") }
  when Float then { "f" => v.finite? ? v : v.to_s }
  when String, true, false, nil then v
  when Array then { "a" => v.map { |x| enc(x) } }
  when Hash then { "h" => v.each_with_object({}) { |(k, x), h| h[k.to_s] = enc(x) } }
  when Rational then { "r" => v.to_s }
  else { "o" => v.class.name }
  end
end

DATA = {
  "f1" => 4.71, "f2" => 3.6166666666666667, "f3" => 0.285, "f4" => 1.0e-05, "f5" => 0.1, "f6" => 0.2,
  "i1" => 350, "i2" => 30, "i3" => 7, "neg" => -1234.5, "zero" => 0,
  "s_num" => "12.50", "s_int" => "42", "s_txt" => "hola", "s_exp" => "1e3",
  "t" => true, "f" => false, "nada" => nil,
  "arr" => [1, 2.5, "3"], "empty" => [], "items" => [{ "monto" => 10.5 }, { "monto" => 2 }],
  "h" => { "a" => 1, "b" => { "c" => 2.25 } },
}.freeze

FORMULAS = [
  # arithmetic and casting through to_s
  "f1 * f2", "f3 * 100", "ROUND(f3 * 100)", "f5 + f6", "(f5 + f6) * 10", "f4 * 2", "f4 + f1",
  "i1 / i2", "i1 / 7", "1 / 3", "2 / 3", "10 / 4", "f1 / f2", "neg / 3", "1234567.89 / 12",
  "i1 % i3", "f1 % 2", "2 ^ 10", "2 ^ -1", "1.5 ^ 2", "f5 ^ 2", "-i1", "- f1", "50%", "f1 * 10%",
  "s_num * 2", "s_int + 1", "s_num + s_int", "i1 - s_num", "s_txt + 1", "s_exp * 2",
  # comparisons
  "f1 > 4.7", "s_num = 12.5", "s_int = 42", "s_txt = 'hola'", "i1 >= i2", "nada = nada", "f5 + f6 = 0.3",
  # logic (3.5: no NOT/! operators, no xor operator)
  "t and f", "t or nada", "f and x_unbound", "t AND i1 > 1", "NOT(f)", "XOR(t, f)", "XOR(t, t)", "XOR(t, t, t)",
  "AND(t, t)", "OR(f, nada)", "NOT t", "!t", "t xor f",
  # functions
  "IF(i1 > i2, f1, f2)", "IF(f, x_unbound, 1)", "ROUND(f1 * f2, 2)", "ROUND(2.675, 2)", "ROUND(neg)",
  "ROUNDUP(f1 * f2, 2)", "ROUNDUP(1.234)", "ROUNDUP(7, -2)", "ROUNDDOWN(f1 * f2, 1)", "ROUNDDOWN(-7.5)",
  "ROUNDDOWN(1234.5, -1)", "ROUNDUP(f3, 2)", "SUM(f1, f2, i1)", "SUM(arr)", "AVG(f1, f2, i3)", "AVG(i1, i2)",
  "MAX(f1, i3, f2)", "MIN(arr)", "MUL(f1, 2, f5)", "ABS(neg)", "COUNT(arr)", "COUNT(1, 2, 3)",
  "SWITCH(i3, 1, 'uno', 7, 'siete', 'otro')", "SQRT(i1)", "LOG(i1)", "LOG10(1000)",
  "LEFT(s_txt, 2)", "RIGHT(s_txt, 3)", "MID(s_txt, 2, 2)", "LEN(s_txt)", "CONCAT(s_txt, f1, i1)",
  "FIND('l', s_txt)", "SUBSTITUTE(s_txt, 'o', '0')", "CONTAINS('ol', s_txt)",
  "MAP(items, it, it.monto * 2)", "SUM(MAP(items, it, it.monto * 1.19))", "FILTER(arr, x, x > 1)",
  "PLUCK(items, monto)", "ANY(items, it, it.monto > 10)", "ALL(items, it, it.monto > 10)",
  "REDUCE(arr, acc, x, acc + x, 0)",
  # access (3.5: nil[...] raises)
  "arr[1]", "arr[1] * 2", "empty[0]", "empty[0]['x']", "h.b.c * 2", "h['a']",
  # case
  "CASE i3 WHEN 7 THEN 'siete' ELSE 'otro' END", "CASE i3 WHEN 1 THEN 1 END",
  "CASE -i3 WHEN -7 THEN 1 ELSE 2 END", "CASE i3 + 1 WHEN 8 THEN 1 ELSE 2 END",
  # errors
  "x_unbound + 1", "i1 / zero", "1 +", "FOO(1)", "(1 + 2", "SQRT(-1)",
].freeze

calc = Dentaku::Calculator.new
cases = FORMULAS.map do |formula|
  result = begin
    { "r" => enc(calc.evaluate!(formula, DATA)) }
  rescue StandardError => e
    { "err" => e.class.name }
  end
  { "e" => formula }.merge(result)
end

puts JSON.pretty_generate("dentaku" => Dentaku::VERSION, "ruby" => RUBY_VERSION,
                          "bigdecimal" => BigDecimal::VERSION,
                          "data" => DATA.transform_values { |v| enc(v) }, "cases" => cases)

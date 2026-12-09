# frozen_string_literal: true

# ruby -Ilib test/dentaku_rs_test.rb   (needs `cargo build --release -p dentaku_ffi`)
require "minitest/autorun"
require "bigdecimal"
require "dentaku_rs/replace"

class DentakuRsTest < Minitest::Test
  FIXTURE = JSON.parse(File.read(File.expand_path("../tests/fixtures/dentaku35.json", __dir__)))

  def calc
    @calc ||= Dentaku::Calculator.new
  end

  def test_replaces_the_calculator
    assert_equal DentakuRs::Calculator, Dentaku::Calculator
    assert_equal 4, Dentaku("2 + 2")
    assert_kind_of Dentaku::AST::Node, calc.ast("1 + 2")
  end

  def test_ruby_types_round_trip
    assert_equal 6, calc.evaluate!("1 + x * 2.5", x: 2)
    assert_instance_of BigDecimal, calc.evaluate!("1 + x * 2.5", x: 2)
    assert_instance_of Integer, calc.evaluate!("7 + 3")
    assert_instance_of Float, calc.evaluate!("SQRT(4)")
    assert_equal [1, BigDecimal("2.5")], calc.evaluate!("{1, x}", x: 2.5)
    assert_equal({ "a" => 1 }, calc.evaluate!("h", h: { a: 1 }))
  end

  def test_errors_use_dentaku_classes
    error = assert_raises(Dentaku::UnboundVariableError) { calc.evaluate!("x + 1") }
    assert_equal ["x"], error.unbound_variables
    assert_raises(Dentaku::ZeroDivisionError) { calc.evaluate!("1 / 0") }
    assert_raises(Dentaku::ParseError) { calc.evaluate!("FOO(1)") }
    assert_raises(Dentaku::TokenizerError) { calc.evaluate!("(1 + 2") }
    assert_nil calc.evaluate("x + 1")
    assert_equal :handled, calc.evaluate("x + 1") { :handled }
  end

  def test_custom_functions_run_in_ruby
    calc.add_function(:doble, :numeric, ->(x) { x * 2 })
    calc.add_function(:boom, :numeric, ->(_x) { raise KeyError, "boom" })
    calc.add_function(:nested, :numeric, ->(code) { calc.evaluate(code) })
    assert_equal 43, calc.evaluate!("doble(21) + 1")
    assert_raises(KeyError) { calc.evaluate!("boom(1)") }
    calc.store(base: 10)
    assert_equal 11, calc.evaluate!("nested('base + 1')")
  end

  def test_store_and_nested_data
    calc.store(precio: 100, cliente: { vip: true })
    assert_equal 90, calc.evaluate!("IF(cliente.vip, precio * 0.9, precio)")
    assert_equal 100, calc.evaluate!("precio", cliente: { vip: false })
    calc.clear
    assert calc.empty?
  end

  def test_matches_dentaku_3_5_fixtures
    skip "fixtures are for dialect 3.5" unless DentakuRs.dialect == "3.5"

    data = FIXTURE["data"].transform_values { |v| DentakuRs::Codec.decode(v) }
    FIXTURE["cases"].each do |c|
      if c["err"]
        error = assert_raises(StandardError, c["e"]) { calc.evaluate!(c["e"], data) }
        assert_equal c["err"], error.class.name, c["e"]
      elsif c["r"].is_a?(Hash) && c["r"].key?("r")
        assert_in_delta Rational(c["r"]["r"]).to_f, calc.evaluate!(c["e"], data).to_f, 1e-12, c["e"]
      else
        expected = DentakuRs::Codec.decode(c["r"])
        got = calc.evaluate!(c["e"], data)
        expected.nil? ? assert_nil(got, c["e"]) : assert_equal(expected, got, c["e"])
        assert_equal expected.class, got.class, c["e"] unless expected.is_a?(Array)
      end
    end
  end
end

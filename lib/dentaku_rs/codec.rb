# frozen_string_literal: true

require "bigdecimal"
require "bigdecimal/util"
require "date"
require "json"

module DentakuRs
  # Ruby objects <-> type tagged JSON understood by ffi/src/lib.rs
  module Codec
    module_function

    def encode(value)
      case value
      when Integer then { "i" => value.to_s }
      when BigDecimal then { "d" => value.finite? ? value.to_s("F") : value.to_s }
      when Float then { "f" => value.finite? ? value : value.to_s }
      when Rational then { "d" => value.to_d(30).to_s("F") }
      when String then value
      when Symbol then value.to_s
      when true, false, nil then value
      when Array then { "a" => value.map { |v| encode(v) } }
      when Hash then { "h" => encode_hash(value) }
      when DateTime then { "t" => value.iso8601(9) }
      when Time then { "t" => value.to_datetime.iso8601(9) }
      when Date then { "date" => value.iso8601 }
      else
        if duration?(value)
          { "dur" => { "v" => encode(value.value), "u" => value.unit.to_s } }
        elsif value.respond_to?(:to_d)
          { "d" => value.to_d.to_s("F") }
        else
          value.to_s
        end
      end
    end

    def encode_hash(hash)
      hash.each_with_object({}) { |(k, v), h| h[k.to_s] = encode(v) }
    end

    def decode(json)
      case json
      when Hash
        key, val = json.first
        case key
        when "i" then Integer(val)
        when "d" then BigDecimal(val)
        when "f" then float(val)
        when "a" then val.map { |v| decode(v) }
        when "h" then val.transform_values { |v| decode(v) }
        when "date" then Date.iso8601(val)
        when "t" then DateTime.iso8601(val)
        when "dur" then duration(decode(val["v"]), val["u"])
        else json
        end
      else json
      end
    end

    def float(val)
      case val
      when "NaN" then Float::NAN
      when "Infinity" then Float::INFINITY
      when "-Infinity" then -Float::INFINITY
      else val.to_f
      end
    end

    def duration?(value)
      defined?(Dentaku::AST::Duration::Value) && value.is_a?(Dentaku::AST::Duration::Value)
    end

    def duration(value, unit)
      return { "value" => value, "unit" => unit } unless defined?(Dentaku::AST::Duration::Value)

      Dentaku::AST::Duration::Value.new(value, unit)
    end
  end
end

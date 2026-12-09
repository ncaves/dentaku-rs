# frozen_string_literal: true

# Makes Dentaku::Calculator the Rust backed calculator. The rest of the dentaku
# gem (AST classes, FunctionRegistry, error classes) is left untouched, and the
# original calculator stays available as Dentaku::RubyCalculator.
#
#   gem "dentaku_rs", git: "https://github.com/ncaves/dentaku-rs", require: "dentaku_rs/replace"
require "dentaku"
require_relative "../dentaku_rs"

module Dentaku
  unless const_defined?(:RubyCalculator, false)
    RubyCalculator = Calculator
    remove_const(:Calculator)
    Calculator = DentakuRs::Calculator
  end
end

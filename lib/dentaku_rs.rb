# frozen_string_literal: true

require "dentaku"
require "json"
require_relative "dentaku_rs/version"
require_relative "dentaku_rs/native"
require_relative "dentaku_rs/codec"

# Rust backed Dentaku::Calculator. See README ("Ruby gem").
#
#   require "dentaku_rs"
#   DentakuRs::Calculator.new.evaluate!("1 + x", x: 2) # => 3
#
#   require "dentaku_rs/replace"   # Dentaku::Calculator now runs in Rust
module DentakuRs
  @functions = {}
  @next_function_id = 0
  @global_functions = {}

  class << self
    attr_reader :global_functions
    attr_writer :dialect

    # "3.5" (dentaku 3.5.x on Ruby 2.7) or "4.2"; defaults to the installed gem
    def dialect
      @dialect ||= Dentaku::VERSION.start_with?("3.") ? "3.5" : "4.2"
    end

    def register_function(body)
      @next_function_id += 1
      @functions[@next_function_id] = body
      @next_function_id
    end

    def function(id)
      @functions.fetch(id)
    end

    # min/max/arity of a Ruby callable, like Dentaku::AST::FunctionRegistry
    def arity_of(body)
      params = body.respond_to?(:parameters) ? body.parameters : []
      arity = body.respond_to?(:arity) ? body.arity : -1
      rest = params.any? { |type, _| type == :rest }
      {
        "arity" => arity.negative? ? nil : arity,
        "min" => params.count { |type, _| type == :req },
        "max" => rest ? nil : params.count,
      }
    end

    # Ruby exceptions raised inside custom functions travel through Rust as ids.
    def exceptions
      Thread.current[:dentaku_rs_exceptions] ||= {}
    end

    def depth
      Thread.current[:dentaku_rs_depth] || 0
    end

    def clear_exceptions
      exceptions.clear
    end

    def build_error(err)
      return exceptions.delete(err["rb"]) || RuntimeError.new("dentaku_rs: lost exception") if err.key?("rb")

      message = err["message"].to_s
      reason = err["reason"]&.to_sym
      case err["class"]
      when "Dentaku::UnboundVariableError"
        Dentaku::UnboundVariableError.new(err["unbound"] || []).exception(message)
      when "Dentaku::ParseError" then reasoned(Dentaku::ParseError, reason, message)
      when "Dentaku::TokenizerError" then reasoned(Dentaku::TokenizerError, reason, message)
      when "Dentaku::ArgumentError" then reasoned(Dentaku::ArgumentError, reason, message)
      when "Dentaku::ZeroDivisionError" then Dentaku::ZeroDivisionError.new
      when "Dentaku::MathDomainError" then Dentaku::MathDomainError.new(err["function"], [])
      else
        klass = begin
          Object.const_get(err["class"].to_s)
        rescue NameError
          RuntimeError
        end
        klass = RuntimeError unless klass.is_a?(Class) && klass <= Exception
        klass.new(message)
      end
    end

    private

    def reasoned(klass, reason, message)
      error = klass.respond_to?(:for) && reason ? klass.for(reason) : klass.allocate
      error.exception(message)
    rescue ::ArgumentError
      klass.allocate.exception(message)
    end
  end

  # Rust -> Ruby: run a custom function, reply with tagged JSON.
  CALLBACK = Fiddle::Closure::BlockCaller.new(
    Fiddle::TYPE_VOIDP, [Fiddle::TYPE_VOIDP, Fiddle::TYPE_LONG_LONG, Fiddle::TYPE_VOIDP]
  ) do |_handle, id, args_ptr|
    Thread.current[:dentaku_rs_depth] = DentakuRs.depth + 1
    reply = begin
      args = JSON.parse(Fiddle::Pointer.new(args_ptr).to_s.force_encoding(Encoding::UTF_8)).map { |a| Codec.decode(a) }
      JSON.generate("ok" => Codec.encode(DentakuRs.function(id).call(*args)))
    rescue Exception => e # rubocop:disable Lint/RescueException -- re-raised on the Ruby side
      key = e.object_id
      DentakuRs.exceptions[key] = e
      JSON.generate("err" => { "rb" => key, "message" => e.message.to_s })
    ensure
      Thread.current[:dentaku_rs_depth] = DentakuRs.depth - 1
    end
    # keep the buffer alive until Rust copies it
    Thread.current[:dentaku_rs_reply] = "#{reply}\0"
    Fiddle::Pointer[Thread.current[:dentaku_rs_reply]].to_i
  end
  Native.dentaku_set_callback(CALLBACK)
end

require_relative "dentaku_rs/calculator"

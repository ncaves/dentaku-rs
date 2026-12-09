# frozen_string_literal: true

require "json"

module DentakuRs
  # Same API as Dentaku::Calculator; formulas are parsed and evaluated in Rust.
  class Calculator
    DENTAKU_ERRORS = [Dentaku::Error, Dentaku::ArgumentError, Dentaku::ZeroDivisionError].freeze

    attr_reader :aliases, :case_sensitive, :nested_data_support, :raw_date_literals, :memory, :dialect

    class << self
      # Dentaku::Calculator.add_function: available to every calculator
      def add_function(name, type, body, callback = nil)
        DentakuRs.global_functions[name.to_s.downcase] = [name, type, body, callback]
        Dentaku::AST::FunctionRegistry.default.register(name, type, body, callback) if defined?(Dentaku::AST::FunctionRegistry)
      end

      def add_functions(functions)
        functions.each { |(name, type, body, callback)| add_function(name, type, body, callback) }
      end

      def finalizer(ptr)
        proc { Native.dentaku_calc_free(ptr) }
      end
    end

    def initialize(options = {})
      options = options.dup
      @case_sensitive = options.delete(:case_sensitive) ? true : false
      @aliases = options.delete(:aliases) || (Dentaku.respond_to?(:aliases) ? Dentaku.aliases : {}) || {}
      @nested_data_support = options.key?(:nested_data_support) ? options.delete(:nested_data_support) : true
      @raw_date_literals = options.key?(:raw_date_literals) ? options.delete(:raw_date_literals) : true
      @dialect = (options.delete(:dialect) || DentakuRs.dialect).to_s
      @memory = {}
      @functions = []
      @ptr = Native.dentaku_calc_new(JSON.generate(
        "dialect" => @dialect,
        "case_sensitive" => @case_sensitive,
        "nested_data_support" => @nested_data_support,
        "raw_date_literals" => @raw_date_literals,
        "aliases" => @aliases.each_with_object({}) { |(k, v), h| h[k.to_s] = Array(v).map(&:to_s) },
      ))
      ObjectSpace.define_finalizer(self, self.class.finalizer(@ptr))
      DentakuRs.global_functions.each_value { |args| add_function(*args) }
    end

    # -------------------------------------------------------------- functions

    def add_function(name, type, body, callback = nil)
      id = DentakuRs.register_function(body)
      spec = { "name" => name.to_s, "type" => type.to_s, "id" => id }.merge(DentakuRs.arity_of(body))
      check(Native.take(Native.dentaku_calc_add_function(@ptr, JSON.generate(spec))))
      @functions << [name, type, body, callback]
      @ruby_calculator&.add_function(name, type, body, callback)
      self
    end

    def add_functions(functions)
      functions.each { |(name, type, body, callback)| add_function(name, type, body, callback) }
      self
    end

    # ----------------------------------------------------------------- memory

    def store(key_or_hash, value = nil)
      hash = value.nil? ? key_or_hash : { key_or_hash => value }
      if block_given?
        restore = @memory.dup
        begin
          store(hash)
          return yield
        ensure
          clear
          store(restore) unless restore.empty?
        end
      end
      check(Native.take(Native.dentaku_calc_store(@ptr, JSON.generate(Codec.encode_hash(hash)))))
      hash.each { |k, v| @memory[standardize(k)] = v }
      self
    end
    alias bind store

    def store_formula(key, formula)
      store(key, ruby_calculator.ast(formula))
    end

    def clear
      Native.dentaku_calc_clear(@ptr)
      @memory = {}
      self
    end

    def empty?
      @memory.empty?
    end

    # ------------------------------------------------------------- evaluation

    def evaluate!(expression, data = {}, &block)
      return expression.map { |e| evaluate!(e, data, &block) } if expression.is_a?(Array)

      run(expression, data, strict: true)
    end

    def evaluate(expression, data = {}, &block)
      return expression.map { |e| evaluate(e, data, &block) } if expression.is_a?(Array)

      run(expression, data, strict: false)
    rescue *DENTAKU_ERRORS => e
      block&.call(expression, e)
    end

    def dependencies(expression, context = {})
      return expression.flat_map { |e| dependencies(e, context) } if expression.is_a?(Array)

      json = Native.take(Native.dentaku_calc_dependencies(@ptr, expression.to_s, JSON.generate(Codec.encode_hash(context || {}))))
      Codec.decode(check(json))
    end

    def solve!(expression_hash)
      exprs = expression_hash.each_with_object({}) { |(k, v), h| h[k.to_s] = v.to_s }
      result = check(Native.take(Native.dentaku_calc_solve(@ptr, JSON.generate(exprs), 1)))
      expression_hash.keys.each_with_object({}) { |k, h| h[k] = Codec.decode(result[k.to_s]) }
    end

    def solve(expression_hash, &block)
      exprs = expression_hash.each_with_object({}) { |(k, v), h| h[k.to_s] = v.to_s }
      result = check(Native.take(Native.dentaku_calc_solve(@ptr, JSON.generate(exprs), 0)))
      expression_hash.keys.each_with_object({}) do |k, h|
        r = result[k.to_s]
        h[k] = if r.key?("ok")
                 Codec.decode(r["ok"])
               else
                 error = DentakuRs.build_error(r["err"])
                 block ? block.call(error) : :undefined
               end
      end
    end

    # AST objects (and anything else not ported) come from the Ruby gem.
    def ast(expression)
      ruby_calculator.ast(expression)
    end

    def load_cache(*); end

    def clear_cache(*); end

    def disable_cache
      yield(self) if block_given?
    end

    def ruby_calculator
      @ruby_calculator ||= begin
        klass = defined?(Dentaku::RubyCalculator) ? Dentaku::RubyCalculator : Dentaku::Calculator
        calc = klass.new(case_sensitive: @case_sensitive, aliases: @aliases)
        @functions.each { |args| calc.add_function(*args) }
        calc
      end
    end

    private

    def standardize(key)
      key = key.to_s
      @case_sensitive ? key : key.downcase
    end

    def run(expression, data, strict:)
      payload = JSON.generate(Codec.encode_hash(data || {}))
      json = Native.take(Native.dentaku_calc_evaluate(@ptr, expression.to_s, payload, strict ? 1 : 0))
      Codec.decode(check(json))
    ensure
      DentakuRs.clear_exceptions if DentakuRs.depth.zero?
    end

    def check(json)
      reply = JSON.parse(json)
      return reply["ok"] if reply.key?("ok")

      raise DentakuRs.build_error(reply["err"])
    end
  end
end

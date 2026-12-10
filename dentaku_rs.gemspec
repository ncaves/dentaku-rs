# frozen_string_literal: true

require_relative "lib/dentaku_rs/version"

Gem::Specification.new do |spec|
  spec.name = "dentaku_rs"
  spec.version = DentakuRs::VERSION
  spec.authors = ["Nicolas Cuevas"]
  spec.summary = "Drop-in Dentaku::Calculator backed by a Rust port of dentaku"
  spec.description = <<~DESC
    Evaluates dentaku formulas in Rust (github.com/ncaves/dentaku-rs, a port of
    github.com/rubysolo/dentaku by Solomon White). `require "dentaku_rs/replace"`
    swaps Dentaku::Calculator for the Rust backed one while keeping the rest of
    the dentaku gem (AST, error classes) untouched.
  DESC
  spec.homepage = "https://github.com/ncaves/dentaku-rs"
  spec.license = "MIT"
  spec.required_ruby_version = ">= 2.7.0"
  spec.metadata = {
    "source_code_uri" => "https://github.com/ncaves/dentaku-rs",
    "bug_tracker_uri" => "https://github.com/ncaves/dentaku-rs/issues",
    "documentation_uri" => "https://github.com/ncaves/dentaku-rs#readme",
    "original_project_uri" => "https://github.com/rubysolo/dentaku",
    "rubygems_mfa_required" => "true",
  }

  spec.files = Dir[
    "lib/**/*.rb", "ext/**/*.rb", "Cargo.toml", "Cargo.lock", "src/**/*.rs", "ffi/Cargo.toml", "ffi/src/**/*.rs",
    "LICENSE", "README.md", "ruby/README.md"
  ]
  spec.require_paths = ["lib"]
  spec.extensions = ["ext/dentaku_rs/extconf.rb"]

  # error classes, AST and FunctionRegistry still come from the Ruby gem
  spec.add_dependency "dentaku", ">= 3.5", "< 5"
end

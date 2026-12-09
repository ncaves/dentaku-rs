# frozen_string_literal: true

# Builds the Rust library with cargo and copies it next to the Ruby code.
# Needs a Rust toolchain (https://rustup.rs) on the machine running
# `bundle install` / `gem install`.
require "fileutils"
require "rbconfig"

root = File.expand_path("../..", __dir__)
cargo = ENV["CARGO"] || begin
  in_path = ENV["PATH"].to_s.split(File::PATH_SEPARATOR).any? { |d| File.executable?(File.join(d, "cargo")) }
  home = File.join(Dir.home, ".cargo", "bin", "cargo")
  in_path || !File.executable?(home) ? "cargo" : home
end
ok = system(cargo, "build", "--release", "--locked", "-p", "dentaku_ffi", chdir: root) ||
     system(cargo, "build", "--release", "-p", "dentaku_ffi", chdir: root)
abort "dentaku_rs: `cargo build` failed (is Rust installed? https://rustup.rs)" unless ok

ext = RbConfig::CONFIG["host_os"] =~ /darwin/ ? "dylib" : "so"
lib = File.join(root, "target", "release", "libdentaku_ffi.#{ext}")
FileUtils.cp(lib, File.join(root, "lib", "dentaku_rs", "libdentaku_ffi.#{ext}"))

File.write("Makefile", "all:\n\t@true\ninstall:\n\t@true\nclean:\n\t@true\n")

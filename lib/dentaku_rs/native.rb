# frozen_string_literal: true

require "fiddle"
require "fiddle/import"
require "rbconfig"

module DentakuRs
  # Fiddle bindings to libdentaku_ffi (see ffi/src/lib.rs).
  module Native
    extend Fiddle::Importer

    EXT = RbConfig::CONFIG["host_os"] =~ /darwin/ ? "dylib" : "so"

    def self.library_path
      candidates = [
        ENV["DENTAKU_RS_LIB"],
        File.expand_path("libdentaku_ffi.#{EXT}", __dir__),
        File.expand_path("../../target/release/libdentaku_ffi.#{EXT}", __dir__),
      ].compact
      candidates.find { |p| File.exist?(p) } or
        raise LoadError, "dentaku_rs: libdentaku_ffi.#{EXT} not found (looked in #{candidates.join(', ')}); " \
                         "run `cargo build --release -p dentaku_ffi` or reinstall the gem"
    end

    dlload library_path

    extern "void dentaku_set_callback(void*)"
    extern "void* dentaku_calc_new(const char*)"
    extern "void dentaku_calc_free(void*)"
    extern "void dentaku_string_free(void*)"
    extern "void* dentaku_calc_store(void*, const char*)"
    extern "void dentaku_calc_clear(void*)"
    extern "void* dentaku_calc_evaluate(void*, const char*, const char*, int)"
    extern "void* dentaku_calc_dependencies(void*, const char*, const char*)"
    extern "void* dentaku_calc_solve(void*, const char*, int)"
    extern "void* dentaku_calc_add_function(void*, const char*)"

    # Reads and frees a string returned by the library.
    def self.take(ptr)
      str = ptr.to_s.force_encoding(Encoding::UTF_8)
      dentaku_string_free(ptr)
      str
    end
  end
end

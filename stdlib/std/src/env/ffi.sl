module env;

// Private declarations for the runtime environment ABI.
//
// These symbols are internal to the compiler and its runtime. Seal code reads
// the environment through `var`, `vars`, `set_var`, and `remove_var`, and the
// arguments through `args` and `args_bytes`; it must never call this ABI
// directly.
//
// Every read writes into a caller buffer. The first call passes a zero capacity
// to measure the block, and the second copies it. The status codes are declared
// in `seal_rt.h` and must stay in sync with the match arms in `env.sl`.
extern "c" {
  func seal_args_block(
    buffer: *raw mut u8,
    capacity: usize,
    length: *raw mut usize,
  ) -> i32;

  func seal_env_get(
    name: *raw u8,
    name_length: usize,
    buffer: *raw mut u8,
    capacity: usize,
    length: *raw mut usize,
  ) -> i32;

  func seal_env_block(
    buffer: *raw mut u8,
    capacity: usize,
    length: *raw mut usize,
  ) -> i32;

  func seal_env_set(
    name: *raw u8,
    name_length: usize,
    value: *raw u8,
    value_length: usize,
  ) -> i32;

  func seal_env_remove(name: *raw u8, name_length: usize) -> i32;
}

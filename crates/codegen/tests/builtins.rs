//! Runtime behavior of the control-flow, equality, and introspection built-ins.
//!
//! Every successful scenario is compiled and run at `-O0` and `-O2`. The panic
//! and exit scenarios also inspect the process status and captured diagnostics.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run_captured};

/// Compiles `source` at both optimization levels and asserts the exit status.
fn assert_returns(source: &str, expected: i32) {
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new("builtins");
        compile(source, output.path(), Emit::Executable, opt_level, false)
            .unwrap_or_else(|error| panic!("compilation failed at {opt_level:?}: {error}"));
        let result = run_captured(output.path());
        assert_eq!(
            result.status.code(),
            Some(expected),
            "unexpected result at {opt_level:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[test]
fn introspection_reports_concrete_generic_types_and_layouts() {
    let source = "\
struct Mixed { byte: u8, word: u64 } \
func label<T>() -> *str { type_name::<T>() } \
func bytes<T>() -> usize { size_of::<T>() } \
func alignment<T>() -> usize { align_of::<T>() } \
func identity<T>(value: T) -> *str { type_of(value) } \
func main() -> i32 { \
  let mut score = 0; \
  if type_name::<i32>() == \"i32\" { score += 1; } \
  if type_name::<[u8; 4]>() == \"[u8; 4]\" { score += 2; } \
  if label::<u8>() == \"u8\" { score += 4; } \
  if type_of(score) == \"i32\" { score += 8; } \
  if identity::<bool>(true) == \"bool\" { score += 16; } \
  if bytes::<Mixed>() == 16 { score += 32; } \
  if alignment::<Mixed>() == 8 { score += 64; } \
  if bytes::<u64>() == 8 && alignment::<u64>() == 8 { score += 128; } \
  score \
}";
    assert_returns(source, 255);
}

#[test]
fn type_of_reads_without_moving_or_dropping_its_operand() {
    let source = "\
struct Token { tag: i32 } \
impl Drop for Token { \
  func drop(self: *mut Token) { unsafe { COUNT = COUNT * 10 + (*self).tag; } } \
} \
static mut COUNT: i32 = 0; \
func main() -> i32 { \
  let token = Token { tag: 7 }; \
  if type_of(token) == \"Token\" { drop(token); } \
  unsafe { COUNT } \
}";
    assert_returns(source, 7);
}

#[test]
fn type_of_evaluates_its_operand_for_effects() {
    let source = "\
static mut COUNT: i32 = 0; \
func bump() -> i32 { unsafe { COUNT += 1; } 1 } \
func main() -> i32 { \
  let name = type_of(bump()); \
  if name == \"i32\" { unsafe { COUNT } } else { 0 } \
}";
    assert_returns(source, 1);
}

#[test]
fn offset_queries_report_declared_layouts() {
    let source = "\
struct Inner { prefix: u8, value: u64 } \
struct Outer { first: u8, inner: Inner, pair: (u8, u32) } \
struct Pair<T> { head: u8, tail: T } \
union Slot { byte: u8, word: u64 } \
const WORD: usize = offset_of::<Outer>(inner.value); \
func generic_offset<T>() -> usize { offset_of::<Pair<T>>(tail) } \
func main() -> i32 { \
  let mut score = 0; \
  if offset_of::<Outer>(first) == 0 { score += 1; } \
  if offset_of::<Outer>(inner.value) == 16 { score += 2; } \
  if offset_of::<Outer>(pair.1) == 28 { score += 4; } \
  if offset_of::<Slot>(word) == 0 { score += 8; } \
  if WORD == 16 { score += 16; } \
  if generic_offset::<u64>() == 8 { score += 32; } \
  if generic_offset::<u16>() == 2 { score += 64; } \
  score \
}";
    assert_returns(source, 127);
}

#[test]
fn needs_drop_reports_destructor_glue() {
    let source = "\
struct Handle { id: i32 } \
impl Drop for Handle { func drop(self: *mut Handle) {} } \
struct Plain { value: i32 } \
struct Wrapper<T> { value: T } \
union Bits { first: i32, second: u32 } \
func query<T>() -> bool { needs_drop::<T>() } \
const HAS_DROP: bool = needs_drop::<Handle>(); \
func main() -> i32 { \
  let mut score = 0; \
  if needs_drop::<Handle>() { score += 1; } \
  if !needs_drop::<Plain>() { score += 2; } \
  if !needs_drop::<*mut Handle>() { score += 4; } \
  if !needs_drop::<str>() { score += 8; } \
  if needs_drop::<(i32, Handle)>() { score += 16; } \
  if needs_drop::<[Handle; 2]>() { score += 32; } \
  if needs_drop::<Wrapper<Handle>>() { score += 64; } \
  if query::<Handle>() && !query::<i32>() { score += 128; } \
  if HAS_DROP { score += 256; } \
  if !needs_drop::<Bits>() { score += 512; } \
  if score == 1023 { 0 } else { score } \
}";
    assert_returns(source, 0);
}

#[test]
fn value_layout_queries_read_slice_string_and_vtable_metadata() {
    let source = "\
trait Shape { func area(self: *Self) -> i32; } \
struct Wide { high: u64, low: u32 } \
impl Shape for Wide { func area(self: *Wide) -> i32 { (*self).low as i32 } } \
static WORD: u64 = 0; \
const WORD_SIZE: usize = size_of_val(&WORD); \
const TEXT_SIZE: usize = size_of_val(\"seal\"); \
const SLICE_SIZE: usize = size_of_val(&[1u32, 2, 3][..]); \
func bytes_of<T: ?Sized>(value: *T) -> usize { size_of_val(value) } \
func main() -> i32 { \
  let mut score = 0; \
  let value = 1u64; \
  if size_of_val(&value) == 8 { score += 1; } \
  if align_of_val(&value) == 8 { score += 2; } \
  let values = [1u32, 2, 3]; \
  let slice: *[u32] = &values; \
  if size_of_val(slice) == 12 { score += 4; } \
  if align_of_val(slice) == 4 { score += 8; } \
  if bytes_of(slice) == 12 { score += 16; } \
  let text: *str = \"seal\"; \
  if size_of_val(text) == 4 { score += 32; } \
  if align_of_val(text) == 1 { score += 64; } \
  let wide = Wide { high: 1, low: 2 }; \
  let object: *dyn Shape = &wide; \
  if size_of_val(object) == 16 { score += 128; } \
  if align_of_val(object) == 8 { score += 256; } \
  let raw: *raw [u32] = slice as *raw [u32]; \
  if size_of_val(raw) == 12 { score += 512; } \
  if WORD_SIZE == 8 && TEXT_SIZE == 4 { score += 1024; } \
  if SLICE_SIZE == 12 { score += 2048; } \
  let empty_text: *str = \"\"; \
  if size_of_val(empty_text) == 0 && align_of_val(empty_text) == 1 { score += 4096; } \
  let empty: *[u32] = &values[0..0]; \
  if size_of_val(empty) == 0 && align_of_val(empty) == 4 { score += 8192; } \
  if score == 16383 { 0 } else { score } \
}";
    assert_returns(source, 0);
}

#[test]
fn type_queries_are_available_in_constant_initializers() {
    let source = "\
const NAME: *str = type_name::<i32>(); \
const SIZE: usize = size_of::<u64>(); \
const ALIGN: usize = align_of::<u64>(); \
func main() -> i32 { \
  if NAME == \"i32\" && SIZE == 8 && ALIGN == 8 { 0 } else { 1 } \
}";
    assert_returns(source, 0);
}

#[test]
fn panic_reports_a_computed_message_and_source_location() {
    let source = "func main() -> i32 {\n  let reason: *str = \"boom\";\n  panic(reason)\n}";
    for opt_level in [OptLevel::O0, OptLevel::O2] {
        let output = TempOutput::new("panic-builtin");
        compile(source, output.path(), Emit::Executable, opt_level, false)
            .unwrap_or_else(|error| panic!("compilation failed at {opt_level:?}: {error}"));
        let result = run_captured(output.path());
        assert_eq!(result.status.code(), Some(101));
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains("panic: boom at <test.sl>:3:3"),
            "unexpected stderr at {opt_level:?}: {stderr}"
        );
    }
}

#[test]
fn panic_accepts_a_literal_message() {
    let source = "func main() -> i32 { panic(\"literal\") }";
    let output = TempOutput::new("panic-literal");
    compile(source, output.path(), Emit::Executable, OptLevel::O0, false)
        .expect("compilation succeeds");
    let result = run_captured(output.path());
    assert_eq!(result.status.code(), Some(101));
    assert!(String::from_utf8_lossy(&result.stderr).contains("panic: literal at <test.sl>:1:22"));
}

#[test]
fn exit_uses_the_supplied_process_status() {
    let source = "func main() -> i32 { let code = 7; exit(code) }";
    assert_returns(source, 7);
}

#[test]
fn exit_status_is_not_truncated_by_the_language() {
    let source = "func main() -> i32 { let code: i32 = 200; exit(code) }";
    assert_returns(source, 200);
}

//! End-to-end code generation for const generic arguments.

mod support;

use seal_codegen::Emit;
use seal_session::OptLevel;

use support::{TempOutput, compile, run};

const PROGRAM: &str = "\
struct Buffer<const N: usize> { data: [u8; N] } \
impl<const N: usize> Buffer<N> { \
  func len(self: *Buffer<N>) -> usize { N } \
  func first(self: *Buffer<N>) -> u8 { (*self).data[0] } \
} \
func count<const N: usize>() -> usize { N } \
func main() -> i32 { \
  let two: Buffer<2> = Buffer { data: [1, 2] }; \
  let three: Buffer<3> = Buffer { data: [3, 4, 5] }; \
  two.first() as i32 + three.data[2] as i32 \
    + count::<2>() as i32 + count::<3>() as i32 \
    + two.len() as i32 + three.len() as i32 \
}";

fn symbols(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut symbols = Vec::new();
    let mut index = 0;
    while index + 4 < bytes.len() {
        if &bytes[index..index + 4] == b"seal" && bytes[index + 4] == b'.' {
            let start = index;
            let mut end = index + 5;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'.' | b'_'))
            {
                end += 1;
            }
            symbols.push(text[start..end].to_owned());
            index = end;
        } else {
            index += 1;
        }
    }
    symbols.sort();
    symbols.dedup();
    symbols
}

#[test]
fn const_arguments_compile_and_run_at_both_optimization_levels() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "const-generic-debug"),
        (OptLevel::O2, false, "const-generic-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            PROGRAM,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("code generation succeeds");
        assert_eq!(
            run(output.path()).code(),
            Some(16),
            "wrong result for {suffix}"
        );
    }
}

const CONST_EXPR_PROGRAM: &str = "\
const BASE: usize = 4; \
const func triple(x: usize) -> usize { x * 3 } \
trait Width { const WIDTH: usize; } \
struct Fixed {} \
impl Width for Fixed { const WIDTH: usize = 5; } \
struct Arr<const N: usize> { data: [u8; N] } \
struct Grid<const R: usize, const C: usize> { cells: [[u8; C]; R] } \
func make<const N: usize>() -> Arr<{ N + 1 }> { Arr { data: [1; { N + 1 }] } } \
func fill<const N: usize>() -> [u8; N] { [7; N] } \
func id<const N: usize>(value: [u8; N]) -> [u8; N] { value } \
func main() -> i32 { \
  let base: [u8; { BASE + 3 }] = [1, 2, 3, 4, 5, 6, 7]; \
  let tripled: [u8; { triple(2) }] = [1, 2, 3, 4, 5, 6]; \
  let casted: [u8; { (BASE as u64) as usize }] = [1, 2, 3, 4]; \
  let assoc: [u8; { Fixed::WIDTH }] = [1; 5]; \
  let incremented: Arr<{ 2 + 1 }> = make::<2>(); \
  let grid: Grid<{ 1 + 1 }, { 2 + 1 }> = Grid { cells: [[1, 2, 3], [4, 5, 6]] }; \
  let inflated: [u8; _] = id(fill::<3>()); \
  base[0] as i32 + tripled[5] as i32 + casted[3] as i32 \
    + assoc[4] as i32 + incremented.data[2] as i32 \
    + grid.cells[1][2] as i32 + inflated[2] as i32 \
}";

#[test]
fn full_const_expressions_compile_and_evaluate_at_both_optimization_levels() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "const-expr-debug"),
        (OptLevel::O2, false, "const-expr-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            CONST_EXPR_PROGRAM,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .expect("code generation succeeds");
        assert_eq!(
            run(output.path()).code(),
            Some(26),
            "wrong result for {suffix}"
        );
    }
}

const GENERIC_SEMANTICS_PROGRAM: &str = "\
struct M {} \
impl M { \
  func value<const N: usize>(self: *Self) -> usize { N } \
  func make<const N: usize>(self: *Self) -> [u8; N] { [9; N] } \
} \
trait Has<const N: usize> { \
  const SIZE: usize; \
  func get(self: *Self) -> usize; \
} \
struct S<const K: usize> { marker: u8 } \
impl<const K: usize> Has<K> for S<K> { \
  const SIZE: usize = K; \
  func get(self: *Self) -> usize { K } \
} \
struct Impl {} \
impl Has<2> for Impl { \
  const SIZE: usize = 7; \
  func get(self: *Self) -> usize { 3 } \
} \
trait Val<const N: usize> { \
  func value(self: *Self) -> usize { N } \
} \
struct V {} \
impl<const K: usize> Val<K> for V {} \
trait Factory { func make<const N: usize>() -> usize; } \
struct F {} \
impl Factory for F { \
  func make<const N: usize>() -> usize { N + 1 } \
} \
struct Wrapper<const N: usize = 2> { data: [u8; N] } \
func read<const K: usize, T: Has<K>>(x: *T) -> usize { \
  K + <T as Has<K>>::SIZE + x.get() \
} \
func copy_identity<const N: usize>(a: [u8; N]) -> [u8; N] { \
  let b = a; \
  b \
} \
func main() -> i32 { \
  let m = M {}; \
  let a: [u8; 3] = m.make::<_>(); \
  let s: S<4> = S { marker: 0 }; \
  let v = V {}; \
  let object: *dyn Val<3> = &v; \
  let wrapper: Wrapper = Wrapper { data: [1, 2] }; \
  let impl_value = Impl {}; \
  let copied = copy_identity(a); \
  let x = m.value::<{ 1 + 3 }>() \
    + copied[2] as usize \
    + read::<4, S<4>>(&s) \
    + <S<4> as Has<4>>::SIZE \
    + <Impl as Has<2>>::get(&impl_value) \
    + object.value() \
    + <F as Factory>::make::<5>() \
    + F::make::<1>() \
    + wrapper.data[1] as usize; \
  x as i32 \
}";

#[test]
fn generic_semantics_compile_and_run_at_both_optimization_levels() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "generic-semantics-debug"),
        (OptLevel::O2, false, "generic-semantics-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            GENERIC_SEMANTICS_PROGRAM,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .unwrap_or_else(|error| panic!("compilation failed at {opt_level:?}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(45),
            "wrong result for {suffix}"
        );
    }
}

const SYMBOLIC_ARRAY_DROP_PROGRAM: &str = "\
struct Token { tag: i32 } \
impl Drop for Token { \
  func drop(self: *mut Token) { \
    unsafe { ORDER = ORDER * 10 + (*self).tag; } \
  } \
} \
static mut ORDER: i32 = 0; \
func consume<const N: usize>(items: [Token; N]) { \
  unsafe { ORDER = 0; } \
} \
func main() -> i32 { \
  consume([Token { tag: 1 }, Token { tag: 2 }, Token { tag: 3 }]); \
  unsafe { ORDER } \
}";

#[test]
fn symbolic_array_drop_glue_runs_at_both_optimization_levels() {
    for (opt_level, debug_info, suffix) in [
        (OptLevel::O0, true, "symbolic-drop-debug"),
        (OptLevel::O2, false, "symbolic-drop-release"),
    ] {
        let output = TempOutput::new(suffix);
        compile(
            SYMBOLIC_ARRAY_DROP_PROGRAM,
            output.path(),
            Emit::Executable,
            opt_level,
            debug_info,
        )
        .unwrap_or_else(|error| panic!("compilation failed at {opt_level:?}: {error}"));
        assert_eq!(
            run(output.path()).code(),
            Some(123),
            "wrong result for {suffix}"
        );
    }
}

#[test]
fn const_instances_get_distinct_symbols() {
    let output = TempOutput::new("const-generic-symbols");
    compile(PROGRAM, output.path(), Emit::Assembly, OptLevel::O0, false)
        .expect("assembly is emitted");
    let text = std::fs::read_to_string(output.path()).expect("assembly is readable");
    let all = symbols(&text);
    let counts: Vec<&String> = all
        .iter()
        .filter(|symbol| symbol.starts_with("seal.count."))
        .collect();
    assert_eq!(
        counts.len(),
        2,
        "expected count<2> and count<3>, found {counts:?}"
    );
    assert_ne!(counts[0], counts[1], "instances must not collide");
    assert!(
        all.iter().any(|symbol| symbol.contains("Buffer")),
        "missing Buffer symbols in {all:?}"
    );
}

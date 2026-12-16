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

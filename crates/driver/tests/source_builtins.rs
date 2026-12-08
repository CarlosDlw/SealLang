//! End-to-end behavior of caller locations, module paths, and float bits.
//!
//! Every case is a real program carrying the shipped standard library, so the
//! test observes the same builtins, constants, and generated code a user does.

mod support;

use std::process::Command;

use support::SourceFile;

/// Builds `source` and returns the exit status of the program it produces.
fn runs(name: &str, source: &str) -> i32 {
    let file = SourceFile::new(name, source);
    let binary = file.path().with_extension("bin");
    let build = Command::new(env!("CARGO_BIN_EXE_sealc"))
        .arg("build")
        .arg(file.path())
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("the compiler runs");
    assert!(
        build.status.success(),
        "{name}: the program did not build:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&binary)
        .output()
        .expect("the built program runs");
    let _ = std::fs::remove_file(&binary);
    run.status
        .code()
        .unwrap_or_else(|| panic!("{name}: the program exited by signal: {run:?}"))
}

#[test]
fn location_reports_the_call_site_and_module_path_reports_the_package() {
    let source = "\
use core::source::location;
use core::source::module_path;

func main() -> i32 {
  let loc = location();
  if loc.file.len() == 0 {
    return 11;
  }
  if loc.line != 5 {
    return 12;
  }
  if loc.column != 13 {
    return 13;
  }
  let path = module_path();
  if path.len() != 4 {
    return 14;
  }
  if path.char_at(0) != 'm' || path.char_at(1) != 'a' || path.char_at(2) != 'i' {
    return 15;
  }
  if path.char_at(3) != 'n' {
    return 16;
  }
  0
}
";
    assert_eq!(runs("source-location", source), 0);
}

#[test]
fn float_bits_round_trip_every_special_pattern() {
    let source = "\
const ONE32: u32 = 1.0f32.to_bits();
const NEGATIVE_ZERO32: u32 = f32::from_bits(0x80000000).to_bits();
const INFINITY32: u32 = f32::from_bits(0x7f800000).to_bits();
const NAN32: u32 = f32::from_bits(0x7fc00001).to_bits();
const ONE64: u64 = 1.0f64.to_bits();
const NEGATIVE_ZERO64: u64 = f64::from_bits(0x8000000000000000).to_bits();
const NAN64: u64 = f64::from_bits(0x7ff8000000000001).to_bits();
const ROUND_TRIP: f64 = f64::from_bits(2.5.to_bits());

func main() -> i32 {
  if ONE32 != 0x3f800000 {
    return 21;
  }
  if NEGATIVE_ZERO32 != 0x80000000 {
    return 22;
  }
  if INFINITY32 != 0x7f800000 {
    return 23;
  }
  if NAN32 != 0x7fc00001 {
    return 24;
  }
  if ONE64 != 0x3ff0000000000000 {
    return 25;
  }
  if NEGATIVE_ZERO64 != 0x8000000000000000 {
    return 26;
  }
  if NAN64 != 0x7ff8000000000001 {
    return 27;
  }
  if ROUND_TRIP != 2.5 {
    return 28;
  }
  if f32::from_bits(0x3f800000) != 1.0f32 {
    return 29;
  }
  if 1.5f64.to_bits() != 0x3ff8000000000000 {
    return 30;
  }
  0
}
";
    assert_eq!(runs("float-bits", source), 0);
}

#[test]
fn source_queries_reject_arguments_and_type_arguments() {
    let arguments = SourceFile::new(
        "source-arguments",
        "use core::source::location;\nfunc main() { location(1); }\n",
    );
    let output = arguments.check();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("error[E3008]"), "stderr: {stderr}");
    assert!(stderr.contains("takes no arguments"), "stderr: {stderr}");

    let type_arguments = SourceFile::new(
        "source-type-arguments",
        "use core::source::module_path;\nfunc main() { module_path::<i32>(); }\n",
    );
    let output = type_arguments.check();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("error[E2053]"), "stderr: {stderr}");
    assert!(stderr.contains("not generic"), "stderr: {stderr}");
}

#[test]
fn from_bits_requires_the_integer_of_the_receiver_width() {
    let source = SourceFile::new(
        "from-bits-width",
        "func main() { let _value = f32::from_bits(1u64); }\n",
    );
    let output = source.check();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("error[E3001]"), "stderr: {stderr}");
    assert!(
        stderr.contains("expected `u32`, found `u64`"),
        "stderr: {stderr}"
    );
}

#[test]
fn float_bits_work_inside_a_macro_body() {
    let source = "\
use std::supermacro::Invocation;
use std::supermacro::Expansion;
use std::supermacro::Outcome;

@supermacro
func bits(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  if f32::from_bits(0x7fc00001).to_bits() == 0x7fc00001 {
    Outcome::Ok(Expansion::of(quote!(42)))
  } else {
    Outcome::Ok(Expansion::of(quote!(0)))
  }
}

func main() -> i32 {
  bits!()
}
";
    assert_eq!(runs("macro-float-bits", source), 42);
}

#[test]
fn a_macro_reports_its_invocation_not_its_definition() {
    let source = "\
use core::source::location;
use std::supermacro::Invocation;
use std::supermacro::Expansion;
use std::supermacro::Outcome;

@supermacro
func here(input: Invocation) -> Outcome<Expr> {
  Outcome::Ok(Expansion::of(input.tokens()))
}

func main() -> i32 {
  let loc = here!(location());
  if loc.line != 12 {
    return 31;
  }
  if loc.column != 19 {
    return 32;
  }
  0
}
";
    assert_eq!(runs("macro-source-location", source), 0);
}

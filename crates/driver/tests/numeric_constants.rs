//! End-to-end coverage for numeric primitive constants and target widths.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(name: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "seal-driver-numeric-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("fixture root");
    Fixture { root }
}

fn write(root: &Path, name: &str, contents: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::write(&path, contents).expect("fixture source");
    path
}

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sealc"))
        .args(arguments)
        .output()
        .expect("sealc runs")
}

fn assert_success(output: &Output, label: &str) {
    assert!(
        output.status.success(),
        "{label}: status {:?}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{label}: unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

const FIXED_WIDTHS: &str = "\
const ROW: [u8; { u8::BITS as usize }] = [0; 8];
const FIXED: bool =
  i8::MIN == -128i8 && i8::MAX == 127i8 && i8::BITS == 8u32 &&
  i16::MIN == -32768i16 && i16::MAX == 32767i16 && i16::BITS == 16u32 &&
  i32::MIN == -2147483648i32 && i32::MAX == 2147483647i32 && i32::BITS == 32u32 &&
  i64::MIN == -9223372036854775808i64 && i64::MAX == 9223372036854775807i64 && i64::BITS == 64u32 &&
  i128::MIN == -170141183460469231731687303715884105728i128 &&
  i128::MAX == 170141183460469231731687303715884105727i128 && i128::BITS == 128u32 &&
  u8::MIN == 0u8 && u8::MAX == 255u8 && u8::BITS == 8u32 &&
  u16::MIN == 0u16 && u16::MAX == 65535u16 && u16::BITS == 16u32 &&
  u32::MIN == 0u32 && u32::MAX == 4294967295u32 && u32::BITS == 32u32 &&
  u64::MIN == 0u64 && u64::MAX == 18446744073709551615u64 && u64::BITS == 64u32 &&
  u128::MIN == 0u128 &&
  u128::MAX == 340282366920938463463374607431768211455u128 && u128::BITS == 128u32 &&
  f32::MIN.to_bits() == 4286578687u32 && f32::MAX.to_bits() == 2139095039u32 && f32::BITS == 32u32 &&
  f64::MIN.to_bits() == 18442240474082181119u64 &&
  f64::MAX.to_bits() == 9218868437227405311u64 && f64::BITS == 64u32;
";

#[test]
fn numeric_constants_are_available_with_stdlib_and_core_only() {
    let fixture = fixture("modes");
    let source = write(
        &fixture.root,
        "main.sl",
        &format!(
            "{FIXED_WIDTHS}\n\
             func main() -> i32 {{ if FIXED && ROW.len() == 8usize && u8::min_value() == u8::MIN && u8::max_value() == u8::MAX {{ 42 }} else {{ 0 }} }}\n"
        ),
    );
    let full = run(&["run", source.to_str().expect("path is UTF-8")]);
    assert_eq!(
        full.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&full.stderr)
    );
    assert_success(
        &run(&["check", source.to_str().expect("path is UTF-8")]),
        "stdlib check",
    );
    assert_success(
        &run(&[
            "check",
            "--core-only",
            source.to_str().expect("path is UTF-8"),
        ]),
        "core-only check",
    );
    let no_stdlib = run(&[
        "check",
        "--no-stdlib",
        source.to_str().expect("path is UTF-8"),
    ]);
    assert!(
        !no_stdlib.status.success(),
        "--no-stdlib must not provide core constants"
    );
    let diagnostics = String::from_utf8_lossy(&no_stdlib.stderr);
    assert!(diagnostics.contains("E2018"), "{diagnostics}");
    assert!(diagnostics.contains("BITS"), "{diagnostics}");
}

#[test]
fn pointer_sized_constants_follow_the_32_bit_and_64_bit_targets() {
    let fixture = fixture("targets");
    let narrow = write(
        &fixture.root,
        "narrow.sl",
        "\
func main() -> i32 {
  let _: [u8; 0] = [0; { usize::MAX - 4294967295usize }];
  let _: [u8; 0] = [0; { (isize::MAX - 2147483647isize) as usize }];
  let _: [u8; 0] = [0; { (isize::MIN + 2147483647isize + 1isize) as usize }];
  let _: [u8; 32] = [0; { usize::BITS as usize }];
  if usize::min_value() == usize::MIN
    && isize::max_value() == isize::MAX
    && usize::BITS == isize::BITS
  { 42 } else { 0 }
}
",
    );
    let wide = write(
        &fixture.root,
        "wide.sl",
        "\
func main() -> i32 {
  let _: [u8; 0] = [0; { usize::MAX - 18446744073709551615usize }];
  let _: [u8; 0] = [0; { (isize::MAX - 9223372036854775807isize) as usize }];
  let _: [u8; 0] = [0; { (isize::MIN + 9223372036854775807isize + 1isize) as usize }];
  let _: [u8; 64] = [0; { usize::BITS as usize }];
  if usize::min_value() == usize::MIN
    && isize::max_value() == isize::MAX
    && usize::BITS == isize::BITS
  { 42 } else { 0 }
}
",
    );
    assert_success(
        &run(&[
            "check",
            "--target=i686-unknown-linux-gnu",
            narrow.to_str().expect("path is UTF-8"),
        ]),
        "32-bit target",
    );
    assert_success(
        &run(&[
            "check",
            "--target=x86_64-unknown-linux-gnu",
            wide.to_str().expect("path is UTF-8"),
        ]),
        "64-bit target",
    );
}

#[test]
fn numeric_constant_diagnostics_name_the_member_and_the_place_rule() {
    let fixture = fixture("diagnostics");
    let bool_source = write(
        &fixture.root,
        "bool.sl",
        "func main() -> i32 { let _ = bool::MAX; 0 }\n",
    );
    let bool_output = run(&["check", bool_source.to_str().expect("path is UTF-8")]);
    assert!(!bool_output.status.success());
    let bool_diagnostics = String::from_utf8_lossy(&bool_output.stderr);
    assert!(bool_diagnostics.contains("E2018"), "{bool_diagnostics}");
    assert!(bool_diagnostics.contains("bool"), "{bool_diagnostics}");
    assert!(bool_diagnostics.contains("MAX"), "{bool_diagnostics}");

    let borrow_source = write(
        &fixture.root,
        "borrow.sl",
        "func main() -> i32 { let value = &u8::MAX; *value as i32 }\n",
    );
    let borrow_output = run(&["check", borrow_source.to_str().expect("path is UTF-8")]);
    assert!(!borrow_output.status.success());
    let borrow_diagnostics = String::from_utf8_lossy(&borrow_output.stderr);
    assert!(borrow_diagnostics.contains("E3013"), "{borrow_diagnostics}");
    assert!(
        borrow_diagnostics.contains("borrow a place"),
        "{borrow_diagnostics}"
    );
}

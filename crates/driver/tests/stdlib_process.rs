//! Type-state checks for the `std::process` stdio markers.
//!
//! The builder records the selected stream mode in `Command<In, Out, Err>` and
//! `Child<In, Out, Err>`. Taking a pipe endpoint that the selected mode did not
//! create must fail during type checking, not at runtime.

mod support;

use support::{SourceFile, reject};

fn compiles(name: &str, source: &str) {
    let file = SourceFile::new(name, source);
    let output = file.check();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{name}: expected success, stderr: {stderr}"
    );
    assert!(
        stderr.is_empty(),
        "{name}: unexpected diagnostics: {stderr}"
    );
}

#[test]
fn piped_streams_compile_with_their_matching_take_methods() {
    compiles(
        "process-type-state-valid",
        r#"
use std::process::Command;

func main() -> i32 {
  match Command::new("sh")
    .stdin_piped()
    .stdout_piped()
    .stderr_piped()
    .spawn()
  {
    Result::Ok(mut child) => {
      let _ = child.take_stdin();
      let _ = child.take_stdout();
      let _ = child.take_stderr();
      0
    }
    Result::Err(_) => 1,
  }
}
"#,
    );
}

#[test]
fn taking_stdin_from_an_inherited_child_is_rejected() {
    reject(
        "process-type-state-inherit-stdin",
        r#"
use std::process::Command;

func main() -> i32 {
  match Command::new("sh").spawn() {
    Result::Ok(mut child) => {
      let _ = child.take_stdin();
      0
    }
    Result::Err(_) => 1,
  }
}
"#,
        "E3027",
        "no method named `take_stdin` is available for `Child<Inherit, Inherit, Inherit>`",
    );
}

#[test]
fn taking_stderr_from_a_stdout_only_child_is_rejected() {
    reject(
        "process-type-state-missing-stderr",
        r#"
use std::process::Command;

func main() -> i32 {
  match Command::new("sh").stdout_piped().spawn() {
    Result::Ok(mut child) => {
      let _ = child.take_stderr();
      0
    }
    Result::Err(_) => 1,
  }
}
"#,
        "E3027",
        "no method named `take_stderr` is available for `Child<Inherit, Piped, Inherit>`",
    );
}

#[test]
fn taking_stdin_from_a_stdout_only_child_is_rejected() {
    reject(
        "process-type-state-missing-stdin",
        r#"
use std::process::Command;

func main() -> i32 {
  match Command::new("sh").stdout_piped().spawn() {
    Result::Ok(mut child) => {
      let _ = child.take_stdin();
      0
    }
    Result::Err(_) => 1,
  }
}
"#,
        "E3027",
        "no method named `take_stdin` is available for `Child<Inherit, Piped, Inherit>`",
    );
}

#[test]
fn taking_stdout_from_a_stderr_only_child_is_rejected() {
    reject(
        "process-type-state-missing-stdout",
        r#"
use std::process::Command;

func main() -> i32 {
  match Command::new("sh").stderr_piped().spawn() {
    Result::Ok(mut child) => {
      let _ = child.take_stdout();
      0
    }
    Result::Err(_) => 1,
  }
}
"#,
        "E3027",
        "no method named `take_stdout` is available for `Child<Inherit, Inherit, Piped>`",
    );
}

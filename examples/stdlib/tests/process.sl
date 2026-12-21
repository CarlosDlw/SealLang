// Coverage for `std::process`: command validation, spawn, typed streams,
// waits, signals, cleanup and detach.

use std::fs;
use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::process::ExitCode;
use std::process::ExitStatus;
use std::process::InputError;
use std::process::InputField;
use std::process::ProcessError;
use std::process::ProcessStage;
use std::process::Signal;
use std::process::StreamKind;
use std::process::WaitOutcome;
use std::time::Duration;

func process_expect_error<T>(result: Result<T, ProcessError>) -> ProcessError {
  match result {
    Result::Ok(_) => panic("the process operation must fail"),
    Result::Err(error) => error,
  }
}

func process_expect_status(result: Result<ExitStatus, ProcessError>) -> ExitStatus {
  match result {
    Result::Ok(status) => status,
    Result::Err(_) => panic("the process operation must succeed"),
  }
}

func process_expect_ok<T>(result: Result<T, ProcessError>) -> T {
  match result {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the process operation must succeed"),
  }
}

func process_expect_unit(result: Result<(), ProcessError>) {
  match result {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the process operation must succeed"),
  }
}

func process_expect_nul(result: Result<(), ProcessError>, field: InputField) {
  let error = process_expect_error(result);
  assert!(error.stage() == ProcessStage::Setup);
  assert!(error.kind() == ErrorKind::INVALID_INPUT);
  assert!(error.raw_os_error().is_none());
  assert!(error.io_error().is_none());
  match error {
    ProcessError::InvalidInput(InputError::NulByte(actual)) => {
      assert!(actual == field);
    }
    _ => panic("NUL input maps to a typed InputError"),
  }
}

func process_expect_empty(result: Result<(), ProcessError>) {
  let error = process_expect_error(result);
  assert!(error.stage() == ProcessStage::Setup);
  assert!(error.kind() == ErrorKind::INVALID_INPUT);
  assert!(error.raw_os_error().is_none());
  assert!(error.io_error().is_none());
  match error {
    ProcessError::InvalidInput(InputError::EmptyProgram) => {}
    _ => panic("empty program maps to EmptyProgram"),
  }
}

func process_status_code(status: ExitStatus, code: u32) {
  assert!(!status.success() || code == 0u32);
  match status.code() {
    Option::Some(value) => assert_eq!(value.value(), code),
    Option::None => panic("normal exit reports an exit code"),
  }
  assert!(status.signal().is_none());
}

func process_text(bytes: *[u8]) -> *str {
  match core::str::from_utf8(bytes) {
    Option::Some(text) => text,
    Option::None => panic("process output is valid UTF-8"),
  }
}

test func process_rejects_invalid_program_inputs() {
  let missing = process_expect_error(
    Command::new("seal-process-definitely-missing").spawn(),
  );
  assert!(missing.kind() == ErrorKind::NOT_FOUND);
  assert!(missing.stage() == ProcessStage::Spawn);
  assert!(missing.raw_os_error().is_some());
  assert!(missing.io_error().is_some());
  assert_eq!(format!("{}", missing).as_str().is_empty(), false);
  assert_eq!(format!("{:?}", missing).as_str().is_empty(), false);

  let empty = process_expect_error(Command::new("").spawn());
  assert!(empty.stage() == ProcessStage::Setup);
  assert!(empty.kind() == ErrorKind::INVALID_INPUT);
  match empty {
    ProcessError::InvalidInput(InputError::EmptyProgram) => {}
    _ => panic("empty program is a typed input error"),
  }

  let argument = Command::new("seal-process-missing")
    .arg("bad\0argument")
    .spawn();
  process_expect_nul(
    match argument {
      Result::Ok(child) => {
        drop(child);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    },
    InputField::Argument,
  );

  let program = Command::new("bad\0program").spawn();
  process_expect_nul(
    match program {
      Result::Ok(child) => {
        drop(child);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    },
    InputField::Program,
  );

  let env_name = Command::new("seal-process-missing")
    .env("BAD\0NAME", "value")
    .spawn();
  process_expect_nul(
    match env_name {
      Result::Ok(child) => {
        drop(child);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    },
    InputField::EnvironmentName,
  );

  let env_value = Command::new("seal-process-missing")
    .env("GOOD_NAME", "bad\0value")
    .spawn();
  process_expect_nul(
    match env_value {
      Result::Ok(child) => {
        drop(child);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    },
    InputField::EnvironmentValue,
  );

  let env_remove = Command::new("seal-process-missing")
    .env_remove("BAD\0NAME")
    .spawn();
  process_expect_nul(
    match env_remove {
      Result::Ok(child) => {
        drop(child);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    },
    InputField::EnvironmentName,
  );

  let cwd = Command::new("seal-process-missing")
    .current_dir_str("bad\0directory")
    .spawn();
  process_expect_nul(
    match cwd {
      Result::Ok(child) => {
        drop(child);
        Result::Ok(())
      }
      Result::Err(error) => Result::Err(error),
    },
    InputField::WorkingDirectory,
  );

  let empty_spawn = Command::new("").spawn();
  process_expect_empty(match empty_spawn {
    Result::Ok(child) => {
      drop(child);
      Result::Ok(())
    }
    Result::Err(error) => Result::Err(error),
  });

  let status = Command::new("seal-process-definitely-missing").status();
  let status_error = process_expect_error(status);
  assert!(status_error.kind() == ErrorKind::NOT_FOUND);
  assert!(status_error.stage() == ProcessStage::Spawn);

  let taken = ProcessError::StreamAlreadyTaken(StreamKind::Stdin);
  assert!(taken.stage() == ProcessStage::Collect);
  assert!(taken.kind() == ErrorKind::OTHER);
  assert!(taken.raw_os_error().is_none());
  assert!(taken.io_error().is_none());
  assert_eq!(format!("{}", taken).as_str(), "stdin stream was already taken");
  assert_eq!(
    format!("{:?}", taken).as_str(),
    "ProcessError::StreamAlreadyTaken(StreamKind::Stdin)",
  );

  let limit = ProcessError::OutputLimitExceeded {
    stream: StreamKind::Stdout,
    limit: 8usize,
  };
  assert!(limit.stage() == ProcessStage::Collect);
  assert!(limit.kind() == ErrorKind::OTHER);
  assert_eq!(
    format!("{}", limit).as_str(),
    "stdout exceeded the 8 byte output limit",
  );
  assert_eq!(
    format!("{:?}", limit).as_str(),
    "ProcessError::OutputLimitExceeded { stream: StreamKind::Stdout, limit: 8 }",
  );

  let timeout = ProcessError::Timeout { timeout: Duration::from_nanos(25) };
  assert!(timeout.stage() == ProcessStage::Collect);
  assert!(timeout.kind() == ErrorKind::OTHER);
  assert_eq!(format!("{}", timeout).as_str(), "process timed out after 25ns");
  assert_eq!(
    format!("{:?}", timeout).as_str(),
    "ProcessError::Timeout { timeout: Duration { seconds: 0, nanos: 25 } }",
  );

  let unsupported = ProcessError::Unsupported(ProcessStage::Signal);
  assert!(unsupported.stage() == ProcessStage::Signal);
  assert!(unsupported.kind() == ErrorKind::UNSUPPORTED);
  assert_eq!(
    format!("{}", unsupported).as_str(),
    "process operation is not supported during signal",
  );
  assert_eq!(
    format!("{:?}", unsupported).as_str(),
    "ProcessError::Unsupported(ProcessStage::Signal)",
  );
}

@cfg(target.os != "windows")
test func process_status_reports_success_and_failure() {
  let ok = process_expect_status(
    Command::new("/bin/sh").arg("-c").arg("exit 0").status(),
  );
  assert!(ok.success());
  process_status_code(ok, 0u32);
  assert!(!ok.core_dumped());
  assert_eq!(format!("{}", ok).as_str(), "exit code 0");
  assert_eq!(
    format!("{:?}", ok).as_str(),
    "ExitStatus { code: Some(ExitCode(0)), signal: None, core_dumped: false }",
  );

  let failed = process_expect_status(
    Command::new("/bin/sh").arg("-c").arg("exit 7").status(),
  );
  assert!(!failed.success());
  process_status_code(failed, 7u32);
  assert_eq!(format!("{}", failed).as_str(), "exit code 7");
}

@cfg(target.os != "windows")
test func process_pipes_feed_input_and_read_both_outputs() {
  let mut child = match Command::new("/bin/sh")
    .arg("-c")
    .arg("read line; printf 'out:%s\\n' \"$line\"; printf 'err:%s\\n' \"$line\" >&2")
    .stdin_piped()
    .stdout_piped()
    .stderr_piped()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the piped child spawns"),
  };
  let mut stdin = match child.take_stdin() {
    Option::Some(value) => value,
    Option::None => panic("a piped stdin endpoint is available once"),
  };
  assert!(child.take_stdin().is_none());
  let mut stdout = match child.take_stdout() {
    Option::Some(value) => value,
    Option::None => panic("a piped stdout endpoint is available once"),
  };
  assert!(child.take_stdout().is_none());
  let mut stderr = match child.take_stderr() {
    Option::Some(value) => value,
    Option::None => panic("a piped stderr endpoint is available once"),
  };
  assert!(child.take_stderr().is_none());

  match stdin.write_all("hello\n".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the child stdin accepts the payload"),
  }
  drop(stdin);

  let mut out_bytes: Vec<u8> = Vec::new();
  let mut err_bytes: Vec<u8> = Vec::new();
  match stdout.read_to_end(&mut out_bytes) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the child stdout is readable"),
  }
  match stderr.read_to_end(&mut err_bytes) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the child stderr is readable"),
  }
  assert_eq!(out_bytes.as_slice(), "out:hello\n".as_bytes());
  assert_eq!(err_bytes.as_slice(), "err:hello\n".as_bytes());
  let status = process_expect_status(child.wait());
  assert!(status.success());
  process_status_code(status, 0u32);

  let mut null_child = match Command::new("/bin/sh")
    .arg("-c")
    .arg("printf ok")
    .stdin_null()
    .stdout_piped()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the null-stream child spawns"),
  };
  let mut only_stdout = match null_child.take_stdout() {
    Option::Some(value) => value,
    Option::None => panic("the piped stdout endpoint exists"),
  };
  let mut only_bytes: Vec<u8> = Vec::new();
  match only_stdout.read_to_end(&mut only_bytes) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the child stdout is readable"),
  }
  assert_eq!(only_bytes.as_slice(), "ok".as_bytes());
  assert!(process_expect_status(null_child.wait()).success());
}

@cfg(target.os != "windows")
test func process_builder_environment_cwd_and_file_redirects() {
  let mut env_child = match Command::new("/bin/sh")
    .arg("-c")
    .arg("printf '%s:%s' \"$KEEP\" \"$DROP\"")
    .env_clear()
    .env("KEEP", "yes")
    .env("DROP", "no")
    .env_remove("DROP")
    .stdin_null()
    .stdout_piped()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the environment child spawns"),
  };
  let mut env_stdout = match env_child.take_stdout() {
    Option::Some(value) => value,
    Option::None => panic("the env child exposes stdout"),
  };
  let mut env_bytes: Vec<u8> = Vec::new();
  match env_stdout.read_to_end(&mut env_bytes) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the env child stdout is readable"),
  }
  assert_eq!(env_bytes.as_slice(), "yes:".as_bytes());
  assert!(process_expect_status(env_child.wait()).success());

  let path = Path::new("/");
  let cwd_text = "/";
  let mut cwd_child = match Command::new("/bin/sh")
    .arg("-c")
    .arg("pwd")
    .current_dir(&path)
    .stdin_null()
    .stdout_piped()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the cwd child spawns"),
  };
  let mut cwd_stdout = match cwd_child.take_stdout() {
    Option::Some(value) => value,
    Option::None => panic("the cwd child exposes stdout"),
  };
  let mut cwd_bytes: Vec<u8> = Vec::new();
  match cwd_stdout.read_to_end(&mut cwd_bytes) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the cwd child stdout is readable"),
  }
  assert_eq!(process_text(cwd_bytes.as_slice()).trim(), cwd_text);
  assert!(process_expect_status(cwd_child.wait()).success());

  let output_path = Path::new("seal-process-redirect-output.txt");
  match fs::remove_file(&output_path) {
    Result::Ok(_) => {}
    Result::Err(_) => {}
  }
  let output_file = match File::create(&output_path) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the redirected output file is created"),
  };
  let mut redirect_child = match Command::new("/bin/sh")
    .arg("-c")
    .arg("printf redirected")
    .stdin_null()
    .stdout_file(output_file)
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the redirected child spawns"),
  };
  assert!(process_expect_status(redirect_child.wait()).success());
  drop(redirect_child);
  let redirected = match fs::read(&output_path) {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the redirected file is readable"),
  };
  assert_eq!(redirected.as_slice(), "redirected".as_bytes());
  match fs::remove_file(&output_path) {
    Result::Ok(_) => {}
    Result::Err(_) => {}
  }
}

@cfg(target.os != "windows")
test func process_waits_are_cached_and_bounded() {
  let mut child = match Command::new("/bin/sh")
    .arg("-c")
    .arg("read line; exit 3")
    .stdin_piped()
    .stdout_null()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the waiting child spawns"),
  };
  match child.try_wait() {
    Result::Ok(Option::None) => {}
    Result::Ok(Option::Some(_)) => panic("the child is waiting for input"),
    Result::Err(_) => panic("try_wait succeeds while running"),
  }
  match child.wait_timeout(Duration::from_millis(10)) {
    Result::Ok(WaitOutcome::TimedOut) => {}
    Result::Ok(WaitOutcome::Exited(_)) => panic("the bounded wait expires"),
    Result::Err(_) => panic("wait_timeout succeeds"),
  }
  let mut stdin = match child.take_stdin() {
    Option::Some(value) => value,
    Option::None => panic("the piped stdin endpoint is available"),
  };
  match stdin.write_all("go\n".as_bytes()) {
    Result::Ok(_) => {}
    Result::Err(_) => panic("the child stdin accepts the payload"),
  }
  drop(stdin);
  let first = match child.wait_timeout(Duration::from_secs(5)) {
    Result::Ok(WaitOutcome::Exited(status)) => status,
    Result::Ok(WaitOutcome::TimedOut) => panic("the child exits before the deadline"),
    Result::Err(_) => panic("wait_timeout succeeds after input"),
  };
  process_status_code(first, 3u32);
  let cached = process_expect_status(child.wait());
  assert!(cached == first);
  match child.try_wait() {
    Result::Ok(Option::Some(status)) => assert!(status == first),
    Result::Ok(Option::None) => panic("the cached status is ready"),
    Result::Err(_) => panic("try_wait succeeds after exit"),
  }
  match child.wait_timeout(Duration::from_millis(1)) {
    Result::Ok(WaitOutcome::Exited(status)) => assert!(status == first),
    Result::Ok(WaitOutcome::TimedOut) => panic("a cached wait returns immediately"),
    Result::Err(_) => panic("wait_timeout succeeds for a cached status"),
  }
}

@cfg(target.os != "windows")
test func process_signals_drop_and_detach_cleanup() {
  assert_eq!(Signal::HUP.as_raw(), 1);
  assert_eq!(Signal::INT.as_raw(), 2);
  assert_eq!(Signal::QUIT.as_raw(), 3);
  assert_eq!(Signal::KILL.as_raw(), 9);
  assert_eq!(Signal::TERM.as_raw(), 15);
  assert_eq!(Signal::TERM.name(), "SIGTERM");
  assert_eq!(Signal::KILL.name(), "SIGKILL");

  let mut terminated = match Command::new("/bin/sh")
    .arg("-c")
    .arg("sleep 30")
    .stdin_null()
    .stdout_null()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the terminate child spawns"),
  };
  assert!(terminated.id().value() > 0u32);
  process_expect_unit(terminated.terminate());
  let term_status = process_expect_status(terminated.wait());
  assert!(!term_status.success());
  assert!(term_status.code().is_none());
  match term_status.signal() {
    Option::Some(signal) => assert!(signal == Signal::TERM),
    Option::None => panic("terminate reports SIGTERM"),
  }

  let mut killed = match Command::new("/bin/sh")
    .arg("-c")
    .arg("sleep 30")
    .stdin_null()
    .stdout_null()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the kill child spawns"),
  };
  process_expect_unit(killed.kill());
  let kill_status = process_expect_status(killed.wait());
  assert!(!kill_status.success());
  match kill_status.signal() {
    Option::Some(signal) => assert!(signal == Signal::KILL),
    Option::None => panic("kill reports SIGKILL"),
  }

  let mut signaled = match Command::new("/bin/sh")
    .arg("-c")
    .arg("sleep 30")
    .stdin_null()
    .stdout_null()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the signal child spawns"),
  };
  process_expect_unit(signaled.send_signal(Signal::KILL));
  let signal_status = process_expect_status(signaled.wait());
  assert!(!signal_status.success());
  match signal_status.signal() {
    Option::Some(signal) => assert!(signal == Signal::KILL),
    Option::None => panic("send_signal reports SIGKILL"),
  }

  let doomed = match Command::new("/bin/sh")
    .arg("-c")
    .arg("sleep 30")
    .stdin_null()
    .stdout_null()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the drop child spawns"),
  };
  let doomed_pid = doomed.id().value();
  drop(doomed);
  let check_script = format!("kill -0 {}", doomed_pid);
  let check = process_expect_status(
    Command::new("/bin/sh")
      .arg("-c")
      .arg(check_script.as_str())
      .stdin_null()
      .stdout_null()
      .stderr_null()
      .status(),
  );
  assert!(!check.success());

  let detached_child = match Command::new("/bin/sh")
    .arg("-c")
    .arg("sleep 0.05; exit 7")
    .stdin_null()
    .stdout_piped()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the detached child spawns"),
  };
  let detached_pid = detached_child.id().value();
  let mut detached = process_expect_ok(detached_child.detach());
  assert_eq!(detached.id().value(), detached_pid);
  let detached_status = process_expect_status(detached.wait());
  process_status_code(detached_status, 7u32);
  drop(detached);
}

@cfg(target.os != "windows")
test func process_kill_tree_kills_a_grandchild() {
  let mut child = match Command::new("/bin/sh")
    .arg("-c")
    .arg("sleep 30 & echo $!; wait")
    .stdin_null()
    .stdout_piped()
    .stderr_null()
    .spawn()
  {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the process-tree child spawns"),
  };
  let mut stdout = match child.take_stdout() {
    Option::Some(value) => value,
    Option::None => panic("the tree child exposes stdout"),
  };
  let mut line: Vec<u8> = Vec::new();
  let mut finished = false;
  while !finished {
    let mut byte: [u8; 1] = [0u8; 1];
    match stdout.read_exact(&mut byte[..]) {
      Result::Ok(_) => {}
      Result::Err(_) => panic("the grandchild prints its pid"),
    }
    if byte[0] == b'\n' {
      finished = true;
    } else {
      line.push(byte[0]);
    }
  }
  let grandchild = match process_text(line.as_slice()).parse::<u32>() {
    Result::Ok(value) => value,
    Result::Err(_) => panic("the grandchild pid parses"),
  };
  process_expect_unit(child.kill_tree());
  let status = process_expect_status(child.wait());
  assert!(!status.success());
  drop(stdout);
  let wait_script = format!(
    "i=0; while kill -0 {} 2>/dev/null; do i=$((i + 1)); if [ $i -ge 100 ]; then exit 1; fi; sleep 0.01; done; exit 0",
    grandchild,
  );
  let check = process_expect_status(
    Command::new("/bin/sh")
      .arg("-c")
      .arg(wait_script.as_str())
      .stdin_null()
      .stdout_null()
      .stderr_null()
      .status(),
  );
  assert!(check.success());
  assert!(grandchild > 0u32);
  assert!(ExitCode::SUCCESS.value() == 0u32);
}

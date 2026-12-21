//! Portable child-process creation and control.
//!
//! `std::process` builds a command with explicit program, argument,
//! environment, working-directory, and standard-stream inputs, then spawns or
//! runs it without invoking a shell. The builder is split by concern across
//! `process/error.sl`, `process/status.sl`, `process/stdio.sl`,
//! `process/command.sl`, `process/child.sl`, and `process/output.sl`.
//!
//! Capture operations (`Command::output*` and `Child::wait_with_output*`)
//! multiplex stdin, stdout, stderr, and process exit in one readiness loop,
//! enforce a per-stream byte limit, support monotonic deadlines, and clean up
//! the process tree on every failure.
//!
//! `Command<In, Out, Err>` carries the selected stdio modes as type states.
//! A pipe endpoint can be taken only from the matching `Piped` specialization.
//! Every child starts in its own POSIX process group or Windows job, so
//! `kill_tree` targets the group or job even after the direct child exits.
//!
//! A `Child` terminates and reaps a live process on drop. Use `detach` for the
//! explicit fire-and-forget form; dropping a detached child releases its handles
//! without killing or waiting, and on POSIX a running detached child remains a
//! zombie until it is waited or the current process exits.
//!
//! Process creation, waiting, signaling, stream I/O, and cleanup report
//! failures as `ProcessError` values, never as panics.

module process;

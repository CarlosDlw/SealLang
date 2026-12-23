//! Output streams for one driver invocation.
//!
//! Direct invocations write to the process streams. Captured invocations
//! collect the same bytes in memory so the check and build action caches can
//! replay them deterministically. The emitter always receives the same stream
//! objects as the pipeline, so diagnostic assignment stays identical in both
//! modes.

use std::fmt;
use std::io::{self, IsTerminal, Write};
use std::sync::{Arc, Mutex, PoisonError};

use seal_diagnostics::{Emitter, JsonEmitter, RichEmitter, should_use_color};
use seal_session::{ErrorFormat, Options};

#[derive(Clone)]
enum Backend {
    Stdout,
    Stderr,
    Buffer(Vec<u8>),
}

/// One write destination used by the pipeline and its diagnostic emitter.
#[derive(Clone)]
pub(crate) struct OutputStream {
    inner: Arc<Mutex<Backend>>,
}

impl OutputStream {
    fn new(backend: Backend) -> Self {
        Self {
            inner: Arc::new(Mutex::new(backend)),
        }
    }

    pub(crate) fn stdout() -> Self {
        Self::new(Backend::Stdout)
    }

    pub(crate) fn stderr() -> Self {
        Self::new(Backend::Stderr)
    }

    pub(crate) fn buffer() -> Self {
        Self::new(Backend::Buffer(Vec::new()))
    }

    fn is_terminal(&self) -> bool {
        let backend = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        match &*backend {
            Backend::Stdout => io::stdout().is_terminal(),
            Backend::Stderr => io::stderr().is_terminal(),
            Backend::Buffer(_) => false,
        }
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        let backend = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        match &*backend {
            Backend::Buffer(bytes) => bytes.clone(),
            Backend::Stdout | Backend::Stderr => Vec::new(),
        }
    }
}

impl Write for OutputStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut backend = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *backend {
            Backend::Stdout => {
                let mut stream = io::stdout().lock();
                stream.write_all(data)?;
                stream.flush()?;
            }
            Backend::Stderr => {
                let mut stream = io::stderr().lock();
                stream.write_all(data)?;
                stream.flush()?;
            }
            Backend::Buffer(bytes) => bytes.extend_from_slice(data),
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut backend = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *backend {
            Backend::Stdout => io::stdout().lock().flush(),
            Backend::Stderr => io::stderr().lock().flush(),
            Backend::Buffer(_) => Ok(()),
        }
    }
}

/// Pair of output streams for one driver request.
#[derive(Clone)]
pub(crate) struct RunStreams {
    pub(crate) stdout: OutputStream,
    pub(crate) stderr: OutputStream,
}

impl RunStreams {
    /// Writes to the process's standard streams.
    pub(crate) fn process() -> Self {
        Self {
            stdout: OutputStream::stdout(),
            stderr: OutputStream::stderr(),
        }
    }

    /// Collects both streams in memory.
    pub(crate) fn captured() -> Self {
        Self {
            stdout: OutputStream::buffer(),
            stderr: OutputStream::buffer(),
        }
    }

    pub(crate) fn out(&self, arguments: fmt::Arguments<'_>) {
        let mut stream = self.stdout.clone();
        let _ = stream.write_fmt(arguments);
    }

    pub(crate) fn err(&self, arguments: fmt::Arguments<'_>) {
        let mut stream = self.stderr.clone();
        let _ = stream.write_fmt(arguments);
    }

    pub(crate) fn out_line(&self, arguments: fmt::Arguments<'_>) {
        self.out(arguments);
        let mut stream = self.stdout.clone();
        let _ = stream.write_all(b"\n");
    }

    pub(crate) fn err_line(&self, arguments: fmt::Arguments<'_>) {
        self.err(arguments);
        let mut stream = self.stderr.clone();
        let _ = stream.write_all(b"\n");
    }

    /// Builds the emitter for `options` writing to these streams.
    pub(crate) fn emitter(&self, options: &Options) -> Box<dyn Emitter> {
        match options.error_format {
            ErrorFormat::Human => {
                let color = should_use_color(options.color, self.stderr.is_terminal(), |key| {
                    std::env::var(key).ok()
                });
                Box::new(RichEmitter::with_color(self.stderr.clone(), color))
            }
            ErrorFormat::Json => Box::new(JsonEmitter::new(self.stdout.clone())),
        }
    }
}

/// Captured result of one driver invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedRun {
    /// Process exit code, matching the direct invocation.
    pub exit_code: u8,
    /// Bytes written to standard output.
    pub stdout: Vec<u8>,
    /// Bytes written to standard error.
    pub stderr: Vec<u8>,
}

impl CapturedRun {
    /// Returns whether the invocation exited successfully.
    pub fn success(&self) -> bool {
        self.exit_code == 0
    }
}

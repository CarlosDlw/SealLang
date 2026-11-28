use std::fmt;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// How much detail the logger writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    /// Failures that stopped an operation.
    Error,
    /// Recoverable anomalies.
    Warn,
    /// Lifecycle and request summaries.
    #[default]
    Info,
    /// Per-request detail.
    Debug,
    /// Nothing.
    Off,
}

impl Level {
    /// Parses a level name.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "error" => Some(Self::Error),
            "warn" => Some(Self::Warn),
            "info" => Some(Self::Info),
            "debug" => Some(Self::Debug),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// Returns the name used in log lines.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Off => "OFF",
        }
    }
}

/// A minimal append-only logger.
///
/// The logger never writes to stdout: that stream carries the protocol. Without
/// a log file it writes to stderr, which clients capture in their own logs.
#[derive(Clone)]
pub(crate) struct Logger {
    inner: Arc<Inner>,
}

struct Inner {
    level: Level,
    sink: Mutex<Sink>,
}

enum Sink {
    File(std::fs::File),
    Stderr,
}

impl Logger {
    /// Opens the log destination.
    pub(crate) fn new(path: Option<PathBuf>, level: Level) -> Self {
        let sink = match path {
            Some(path) => match OpenOptions::new().create(true).append(true).open(&path) {
                Ok(file) => Sink::File(file),
                Err(_) => Sink::Stderr,
            },
            None => Sink::Stderr,
        };
        Self {
            inner: Arc::new(Inner {
                level,
                sink: Mutex::new(sink),
            }),
        }
    }

    /// Returns `true` when messages at `level` are written.
    pub(crate) fn enabled(&self, level: Level) -> bool {
        level <= self.inner.level
    }

    /// Writes one line when the level is enabled.
    pub(crate) fn log(&self, level: Level, message: fmt::Arguments<'_>) {
        if !self.enabled(level) || self.inner.level == Level::Off {
            return;
        }
        let mut sink = self
            .inner
            .sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &mut *sink {
            Sink::File(file) => {
                let _ = writeln!(file, "[{}] {message}", level.as_str());
            }
            Sink::Stderr => {
                let _ = writeln!(std::io::stderr(), "[{}] {message}", level.as_str());
            }
        }
    }

    /// Logs at [`Level::Error`].
    pub(crate) fn error(&self, message: impl fmt::Display) {
        self.log(Level::Error, format_args!("{message}"));
    }

    /// Logs at [`Level::Warn`].
    pub(crate) fn warn(&self, message: impl fmt::Display) {
        self.log(Level::Warn, format_args!("{message}"));
    }

    /// Logs at [`Level::Info`].
    pub(crate) fn info(&self, message: impl fmt::Display) {
        self.log(Level::Info, format_args!("{message}"));
    }

    /// Logs at [`Level::Debug`].
    pub(crate) fn debug(&self, message: impl fmt::Display) {
        self.log(Level::Debug, format_args!("{message}"));
    }
}

/// Installs a panic hook that reports the panic through the logger.
pub(crate) fn install_panic_hook(logger: Logger) {
    std::panic::set_hook(Box::new(move |info| {
        logger.error(format!("panic: {info}"));
    }));
}

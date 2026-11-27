//! Code generation failures.
//!
//! Every variant that a user can trigger carries a documented diagnostic code.
//! [`CodegenError::Internal`] is reserved for broken compiler invariants and is
//! reported as an internal compiler error by the driver.

use std::fmt;
use std::path::PathBuf;

use seal_diagnostics::DiagCode;
use seal_error_codes as codes;

/// Why a program has no usable entry point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryPointError {
    /// No function is named `main`.
    Missing,
    /// More than one function is named `main`.
    Multiple(usize),
    /// The entry point takes parameters.
    Parameters(usize),
    /// The entry point returns a type that is neither `i32`, `()` nor a type
    /// implementing `EntryReturn`.
    ReturnType(String),
    /// The entry point declares generic parameters.
    Generic(usize),
}

impl fmt::Display for EntryPointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str(
                "an executable needs an entry point: declare `main` with no parameters, returning `()`, `i32`, or a type implementing `EntryReturn`",
            ),
            Self::Multiple(count) => {
                write!(
                    f,
                    "found {count} functions named `main`; exactly one is required"
                )
            }
            Self::Parameters(count) => write!(
                f,
                "the entry point must take no parameters, but it declares {count}"
            ),
            Self::ReturnType(found) => write!(
                f,
                "the entry point must return `i32`, `()`, or a type implementing \
                 `EntryReturn`, but it returns `{found}`"
            ),
            Self::Generic(count) => write!(
                f,
                "the entry point cannot be generic, but it declares {count} type parameter(s)"
            ),
        }
    }
}

/// A code generation failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodegenError {
    /// The program has no valid entry point.
    EntryPoint(EntryPointError),
    /// LLVM cannot generate code for the requested target.
    UnsupportedTarget {
        /// The rejected triple.
        triple: String,
        /// The underlying reason.
        detail: String,
    },
    /// A library name or link search path is invalid.
    LinkInput {
        /// The invalid configuration, ready for the diagnostic.
        detail: String,
    },
    /// A declared linker, sysroot, or linker script is missing or unusable.
    LinkerInput {
        /// The invalid configuration, ready for the diagnostic.
        detail: String,
    },
    /// Writing or linking the requested artifact failed.
    Artifact {
        /// The output that could not be produced.
        path: PathBuf,
        /// The underlying reason, including linker output when applicable.
        detail: String,
    },
    /// A test or benchmark entry point has an invalid signature.
    Harness {
        /// The invalid declaration, ready for the diagnostic.
        detail: String,
    },
    /// A compiler invariant was violated.
    Internal(String),
}

impl CodegenError {
    /// Creates an internal error.
    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }

    /// Creates an unsupported-target error.
    pub(crate) fn unsupported_target(triple: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::UnsupportedTarget {
            triple: triple.into(),
            detail: detail.into(),
        }
    }

    /// Creates an invalid test or benchmark entry error.
    pub(crate) fn harness(detail: impl Into<String>) -> Self {
        Self::Harness {
            detail: detail.into(),
        }
    }

    /// Creates an invalid-link-input error.
    pub(crate) fn link_input(detail: impl Into<String>) -> Self {
        Self::LinkInput {
            detail: detail.into(),
        }
    }

    /// Creates an invalid linker-input error.
    pub(crate) fn linker_input(detail: impl Into<String>) -> Self {
        Self::LinkerInput {
            detail: detail.into(),
        }
    }

    /// Creates an artifact error.
    pub(crate) fn artifact(path: impl Into<PathBuf>, detail: impl Into<String>) -> Self {
        Self::Artifact {
            path: path.into(),
            detail: detail.into(),
        }
    }

    /// Returns the diagnostic code for user-triggerable failures.
    ///
    /// Internal errors have no code: the driver reports them through the
    /// internal-compiler-error path instead.
    pub fn diag_code(&self) -> Option<DiagCode> {
        match self {
            // A generic entry has its own code: monomorphization reports the same
            // mistake with `E7003`, and one mistake keeps one code.
            Self::EntryPoint(EntryPointError::Generic(_)) => Some(codes::E7003.diag_code()),
            Self::EntryPoint(_) => Some(codes::E6001.diag_code()),
            Self::UnsupportedTarget { .. } => Some(codes::E6002.diag_code()),
            Self::Harness { .. } => Some(codes::E8107.diag_code()),
            Self::LinkInput { .. } => Some(codes::E6005.diag_code()),
            Self::LinkerInput { .. } => Some(codes::E8062.diag_code()),
            Self::Artifact { .. } => Some(codes::E6003.diag_code()),
            Self::Internal(_) => None,
        }
    }
}

impl fmt::Display for CodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EntryPoint(error) => error.fmt(f),
            Self::UnsupportedTarget { triple, detail } => {
                write!(f, "cannot generate code for target `{triple}`: {detail}")
            }
            Self::Harness { detail } => write!(f, "invalid test harness: {detail}"),
            Self::LinkInput { detail } => write!(f, "invalid link input: {detail}"),
            Self::LinkerInput { detail } => write!(f, "invalid linker input: {detail}"),
            Self::Artifact { path, detail } => {
                write!(f, "could not emit `{}`: {detail}", path.display())
            }
            Self::Internal(message) => write!(f, "internal code generation error: {message}"),
        }
    }
}

impl std::error::Error for CodegenError {}

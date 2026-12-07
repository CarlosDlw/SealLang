//! Why a host operation failed.
//!
//! Every failure here is a mistake at the boundary: an operation the compiler
//! does not have, an argument of the wrong kind, a handle the compiler did not
//! produce, or a capability the invocation was not granted. The codes are the
//! kernel's own: `E2327` for a handle from a finished invocation, `E2328` for
//! everything a forged or unknown value causes, and `E2351` for a denied
//! capability.

use std::fmt;

use seal_error_codes as codes;
use seal_span::Span;

use crate::capability::Capability;
use crate::handle::HandleError;

/// One failure of the host boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostError {
    /// The operation name is not in the compiler's table.
    UnknownOperation {
        /// The name the call used.
        op: String,
    },
    /// The call passed a different number of arguments than the operation takes.
    WrongArity {
        /// The operation.
        op: &'static str,
        /// The number of arguments the operation takes.
        expected: usize,
        /// The number of arguments the call passed.
        found: usize,
    },
    /// An argument has the wrong kind.
    WrongArgument {
        /// The operation.
        op: &'static str,
        /// The argument position, starting at zero.
        position: usize,
        /// The kind the operation declares.
        expected: &'static str,
        /// The kind the call passed.
        found: &'static str,
    },
    /// A handle was freed, or the invocation that owned it finished.
    Stale {
        /// The operation.
        op: &'static str,
    },
    /// A handle is forged, of the wrong kind, or names no slot.
    Invalid {
        /// The operation.
        op: &'static str,
        /// What was wrong, for the diagnostic.
        detail: &'static str,
    },
    /// A syntax context belongs to a table that has been reset.
    ///
    /// Contexts are interned in one session; reusing a handle after the table
    /// moved on would resolve to whatever reused the index, so the operation is
    /// refused instead.
    StaleContext {
        /// The operation.
        op: &'static str,
    },
    /// A join named two contexts from different definition sites.
    ///
    /// A joined token has no way to say which module an unqualified name comes
    /// from, so the operation is refused instead of producing a context whose
    /// resolution would depend on scope-set size.
    ForeignJoin {
        /// The operation.
        op: &'static str,
    },
    /// The invocation was not granted the capability the operation needs.
    Denied {
        /// The operation.
        op: &'static str,
        /// The capability it needs.
        capability: Capability,
    },
    /// The operation exists but this build cannot perform it.
    Unsupported {
        /// The operation.
        op: &'static str,
    },
    /// The parser rejected the tokens the operation was given.
    Parse {
        /// Where the parser stopped.
        span: Span,
        /// The parser's message for the first failure.
        message: String,
    },
}

impl HostError {
    /// Maps a table failure to the boundary error it means.
    pub(crate) fn from_handle(op: &'static str, error: HandleError, detail: &'static str) -> Self {
        match error {
            HandleError::Stale => Self::Stale { op },
            HandleError::Invalid => Self::Invalid { op, detail },
        }
    }

    /// Returns the diagnostic code this failure reports.
    pub fn code(&self) -> codes::ErrorCode {
        match self {
            Self::Stale { .. } => codes::E2327,
            Self::StaleContext { .. } => codes::E2340,
            Self::ForeignJoin { .. } => codes::E2342,
            Self::Parse { .. } => codes::E2312,
            Self::Denied { .. } => codes::E2351,
            Self::UnknownOperation { .. }
            | Self::WrongArity { .. }
            | Self::WrongArgument { .. }
            | Self::Invalid { .. }
            | Self::Unsupported { .. } => codes::E2328,
        }
    }

    /// Returns the operation this failure names, when it has one.
    pub fn operation(&self) -> &str {
        match self {
            Self::UnknownOperation { op } => op,
            Self::WrongArity { op, .. }
            | Self::WrongArgument { op, .. }
            | Self::Stale { op }
            | Self::StaleContext { op }
            | Self::ForeignJoin { op }
            | Self::Invalid { op, .. }
            | Self::Denied { op, .. }
            | Self::Unsupported { op } => op,
            Self::Parse { .. } => "parse.fragment",
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownOperation { op } => {
                write!(formatter, "the host has no operation named `{op}`")
            }
            Self::WrongArity {
                op,
                expected,
                found,
            } => write!(
                formatter,
                "`{op}` takes {expected} arguments, the call passed {found}"
            ),
            Self::WrongArgument {
                op,
                position,
                expected,
                found,
            } => write!(
                formatter,
                "`{op}` expected {expected} as argument {position}, the call passed {found}"
            ),
            Self::Stale { op } => {
                write!(
                    formatter,
                    "`{op}` was called with a handle that is no longer live"
                )
            }
            Self::StaleContext { op } => write!(
                formatter,
                "`{op}` was called with a syntax context from a finished session"
            ),
            Self::ForeignJoin { op } => write!(
                formatter,
                "`{op}` cannot join contexts from different definition sites"
            ),
            Self::Invalid { op, detail } => write!(formatter, "`{op}` received {detail}"),
            Self::Denied { op, capability } => write!(
                formatter,
                "`{op}` needs the `{capability}` capability, which this macro did not declare"
            ),
            Self::Unsupported { op } => {
                write!(formatter, "`{op}` is not supported in this build")
            }
            Self::Parse { message, .. } => {
                write!(formatter, "the tokens do not parse: {message}")
            }
        }
    }
}

impl std::error::Error for HostError {}

#[cfg(test)]
mod tests {
    use super::HostError;
    use crate::capability::Capability;
    use crate::handle::HandleError;

    #[test]
    fn codes_are_the_kernels_own() {
        assert_eq!(HostError::Stale { op: "token.len" }.code().code(), "E2327");
        assert_eq!(
            HostError::Denied {
                op: "span.text",
                capability: Capability::Source
            }
            .code()
            .code(),
            "E2351"
        );
        for error in [
            HostError::UnknownOperation {
                op: "nope".to_owned(),
            },
            HostError::WrongArity {
                op: "token.len",
                expected: 1,
                found: 2,
            },
            HostError::Invalid {
                op: "token.len",
                detail: "a forged handle",
            },
        ] {
            assert_eq!(error.code().code(), "E2328");
        }
    }

    #[test]
    fn a_handle_failure_keeps_its_meaning() {
        let stale = HostError::from_handle("token.len", HandleError::Stale, "forged");
        assert_eq!(stale, HostError::Stale { op: "token.len" });
        let invalid = HostError::from_handle("token.len", HandleError::Invalid, "forged");
        assert_eq!(
            invalid,
            HostError::Invalid {
                op: "token.len",
                detail: "forged"
            }
        );
    }

    #[test]
    fn messages_name_the_operation() {
        assert_eq!(
            HostError::WrongArity {
                op: "token.at",
                expected: 2,
                found: 1
            }
            .to_string(),
            "`token.at` takes 2 arguments, the call passed 1"
        );
        assert_eq!(
            HostError::Denied {
                op: "span.text",
                capability: Capability::Source
            }
            .operation(),
            "span.text"
        );
    }
}

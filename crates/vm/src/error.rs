//! Structured failure: panics, faults, and the limits, with backtraces.
//!
//! The VM never unwinds and never aborts. Every failure is a value the host turns
//! into a diagnostic, and every one of them carries the frames that led to it, so
//! a macro bug is attributable to macro source rather than to the compiler.

use std::fmt;

use seal_def::DefId;
use seal_error_codes as codes;
use seal_span::Span;
use seal_ty::TyId;

use crate::limits::Limits;

/// One active frame, as a backtrace reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameInfo {
    /// The function or closure this frame runs.
    pub def: DefId,
    /// The source range of the call that entered the frame; `None` for the frame
    /// the run started in.
    pub call_span: Option<Span>,
    /// The source range of the operation this frame was executing.
    pub span: Span,
}

/// The frames that led to a failure, innermost first.
///
/// "Innermost first" is what a reader of the diagnostic needs: the panic site,
/// then its caller, and the outermost entry last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Backtrace {
    frames: Vec<FrameInfo>,
}

impl Backtrace {
    /// Creates a backtrace from frames ordered innermost first.
    pub fn new(frames: Vec<FrameInfo>) -> Self {
        Self { frames }
    }

    /// Returns the frames, innermost first.
    pub fn frames(&self) -> &[FrameInfo] {
        &self.frames
    }

    /// Returns how many frames the backtrace holds.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Reports whether no frame is active.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Returns one line per frame, innermost first.
    ///
    /// A line names the definition and the byte range it was executing, which is
    /// stable across runs: no address or identifier that depends on allocation
    /// order appears here.
    pub fn render(&self) -> Vec<String> {
        self.frames
            .iter()
            .map(|frame| match frame.call_span {
                Some(span) => format!(
                    "{:?} at {}..{} (called from {}..{})",
                    frame.def,
                    frame.span.lo().to_u32(),
                    frame.span.hi().to_u32(),
                    span.lo().to_u32(),
                    span.hi().to_u32()
                ),
                None => format!(
                    "{:?} at {}..{} (entry)",
                    frame.def,
                    frame.span.lo().to_u32(),
                    frame.span.hi().to_u32()
                ),
            })
            .collect()
    }
}

/// What a panic carried.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanicReport {
    /// The message the program supplied, resolved from its `*str` value.
    pub message: String,
    /// The declared type of the panic payload, when the VM knows it.
    pub payload_ty: Option<TyId>,
    /// The source range of the panic itself.
    pub span: Span,
    /// The frames that reached the panic, innermost first.
    pub backtrace: Backtrace,
}

/// A violation of an invariant the front end guarantees.
///
/// Lowered MIR is already validated, so a fault is either a VM bug or a body a
/// test built by hand. It is never undefined behavior: the VM reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FaultKind {
    /// A place names a local the frame does not have.
    MissingLocal {
        /// The local index.
        local: u32,
    },
    /// A terminator names a block the body does not have.
    MissingBlock {
        /// The block index.
        block: u32,
    },
    /// The called definition has no body in this MIR.
    MissingBody,
    /// A place was read before a value was written to it.
    UninitializedPlace,
    /// A call passed the wrong number of arguments.
    ArgumentCount {
        /// The number the body declares.
        expected: usize,
        /// The number the call supplied.
        found: usize,
    },
    /// An argument value does not match the declared parameter type.
    ArgumentType {
        /// The declared parameter type.
        expected: TyId,
        /// The shape of the value that arrived.
        found: &'static str,
    },
    /// An operation received a value of the wrong shape.
    ValueShape {
        /// The operation.
        operation: &'static str,
        /// The shape that arrived.
        found: &'static str,
    },
    /// A projection does not apply to the value it was applied to.
    Projection {
        /// The projection name.
        projection: &'static str,
    },
    /// An index named an element past the end of what it indexed.
    ///
    /// The element count is the array's declared length or the slice's metadata,
    /// so the check is the one the program's own type states.
    IndexOutOfBounds {
        /// The index the program used.
        index: u64,
        /// The number of elements the value has.
        length: u64,
    },
    /// A dereference read a value that is not a reference or pointer.
    NotAPointer,
    /// A place was written through a value that does not exist.
    InvalidPlace,
    /// The program asked to exit the process.
    ProcessExit,
    /// Control reached a point the front end proved unreachable.
    Unreachable,
    /// A heap operation failed.
    Heap(crate::heap::HeapFault),
    /// A boolean slot held a byte that is neither zero nor one.
    InvalidBoolean {
        /// The byte that was read.
        found: u8,
    },
    /// A character slot held bytes that are not a Unicode scalar value.
    InvalidCharacter {
        /// The scalar value that was read.
        found: u32,
    },
    /// An enum tag names no variant.
    InvalidVariant {
        /// The tag that was read.
        found: u64,
    },
    /// A type has no layout here, so its bytes cannot be read or written.
    Layout {
        /// What the layout computation reported.
        message: String,
    },
    /// A declaration named a foreign symbol the VM does not provide.
    ForeignSymbol {
        /// The symbol the declaration named.
        symbol: String,
    },
    /// A host operation was called with a handle that is no longer live.
    ///
    /// The handle named a slot the invocation had already released, or one that
    /// belonged to an earlier invocation.
    StaleHandle {
        /// The operation that refused the handle.
        operation: String,
    },
    /// A context operation used a context from a finished session.
    StaleContext {
        /// The operation that refused the context.
        operation: String,
    },
    /// A join named contexts from different definition sites.
    ForeignJoin {
        /// The operation that refused the join.
        operation: String,
    },
    /// A host operation refused its arguments.
    ///
    /// An unknown operation, a wrong arity, a wrong argument kind, or a forged
    /// handle: every one of them means the boundary was crossed with a value the
    /// compiler did not produce.
    HostBoundary {
        /// The operation.
        operation: String,
        /// What was wrong.
        detail: String,
    },
    /// A host operation needed a capability the invocation does not hold.
    CapabilityDenied {
        /// The operation.
        operation: String,
        /// The capability it needs.
        capability: String,
    },
    /// The parser rejected the tokens a macro operation was given.
    ParseFailure {
        /// Where the parser stopped.
        span: Span,
        /// The parser's message for the first failure.
        message: String,
    },
    /// A trait object names no implementation for the method it was called with.
    VtableMismatch {
        /// The trait method that could not be selected.
        method: seal_def::DefId,
    },
    /// A pointer built from an integer names no storage, so no access through it
    /// can succeed.
    ///
    /// The address itself is deliberately not rendered: it is the VM's own
    /// encoding, and a diagnostic that printed it would invite a program to
    /// depend on a number that is only meaningful inside one run.
    AddressOnlyPointer {
        /// The address the pointer carried, for a caller that compares it.
        address: u64,
    },
}

impl FaultKind {
    /// Returns the diagnostic code this fault reports.
    ///
    /// A heap budget failure names its own code (`E2322`) and a foreign symbol
    /// names `E2308`; every other invariant violation is `E2329`. The mapping
    /// lives here so a new fault cannot report the wrong code by accident.
    pub fn code(&self) -> codes::ErrorCode {
        match self {
            Self::Heap(
                crate::heap::HeapFault::Budget { .. } | crate::heap::HeapFault::TooLarge { .. },
            ) => codes::E2322,
            Self::ForeignSymbol { .. } => codes::E2308,
            Self::StaleHandle { .. } => codes::E2327,
            Self::StaleContext { .. } => codes::E2340,
            Self::ForeignJoin { .. } => codes::E2342,
            Self::HostBoundary { .. } => codes::E2328,
            Self::CapabilityDenied { .. } => codes::E2351,
            Self::ParseFailure { .. } => codes::E2312,
            _ => codes::E2329,
        }
    }
}

impl fmt::Display for FaultKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingLocal { local } => write!(formatter, "local {local} has no slot"),
            Self::MissingBlock { block } => write!(formatter, "block {block} is missing"),
            Self::MissingBody => formatter.write_str("the callee has no body"),
            Self::UninitializedPlace => formatter.write_str("the place holds no value"),
            Self::ArgumentCount { expected, found } => {
                write!(formatter, "expected {expected} arguments, found {found}")
            }
            Self::ArgumentType { expected, found } => {
                write!(
                    formatter,
                    "argument does not match `{expected:?}`: found {found}"
                )
            }
            Self::ValueShape { operation, found } => {
                write!(formatter, "`{operation}` received {found}")
            }
            Self::Projection { projection } => {
                write!(formatter, "`{projection}` does not apply to this value")
            }
            Self::NotAPointer => formatter.write_str("the value is not a pointer"),
            Self::VtableMismatch { method } => {
                write!(
                    formatter,
                    "the trait object has no implementation to call `{method:?}` on"
                )
            }
            Self::AddressOnlyPointer { .. } => {
                formatter.write_str("the pointer names an address with no storage")
            }
            Self::InvalidPlace => formatter.write_str("the place cannot be written"),
            Self::ProcessExit => formatter.write_str("the program asked to exit"),
            Self::Unreachable => formatter.write_str("control reached an unreachable point"),
            Self::Heap(fault) => fault.fmt(formatter),
            Self::InvalidBoolean { found } => {
                write!(formatter, "a boolean slot holds the byte {found}")
            }
            Self::InvalidCharacter { found } => {
                write!(formatter, "{found} is not a Unicode scalar value")
            }
            Self::InvalidVariant { found } => {
                write!(formatter, "the enum tag {found} names no variant")
            }
            Self::IndexOutOfBounds { index, length } => {
                write!(
                    formatter,
                    "the index {index} is past the end of a value with {length} elements"
                )
            }
            Self::Layout { message } => {
                write!(formatter, "the type has no layout here: {message}")
            }
            Self::ForeignSymbol { symbol } => {
                write!(formatter, "`{symbol}` is not a symbol the runtime provides")
            }
            Self::StaleContext { operation } => write!(
                formatter,
                "`{operation}` received a syntax context from a finished session"
            ),
            Self::ForeignJoin { operation } => write!(
                formatter,
                "`{operation}` cannot join contexts from different definition sites"
            ),
            Self::StaleHandle { operation } => write!(
                formatter,
                "`{operation}` used a handle that is no longer live"
            ),
            Self::ParseFailure { message, .. } => {
                write!(formatter, "the macro input does not parse: {message}")
            }
            Self::HostBoundary { operation, detail } => {
                write!(formatter, "`{operation}` was refused: {detail}")
            }
            Self::CapabilityDenied {
                operation,
                capability,
            } => write!(
                formatter,
                "`{operation}` needs the `{capability}` capability, which the macro did not declare"
            ),
        }
    }
}

/// Why a run stopped before producing a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VmError {
    /// The program panicked.
    Panic(PanicReport),
    /// An invariant the front end guarantees was violated.
    Fault {
        /// What was violated.
        kind: FaultKind,
        /// Where it happened.
        span: Span,
        /// The frames that led to it, innermost first.
        backtrace: Backtrace,
    },
    /// The chain used its step budget.
    StepLimit {
        /// The configured limit.
        limit: u64,
        /// How many steps were charged.
        used: u64,
        /// The frames that were active, innermost first.
        backtrace: Backtrace,
    },
    /// The chain reached its call-depth limit.
    DepthLimit {
        /// The configured limit.
        limit: usize,
        /// The frames that were active, innermost first.
        backtrace: Backtrace,
    },
    /// The chain used its host-call budget.
    HostCallLimit {
        /// The configured limit.
        limit: u64,
        /// How many calls were charged.
        used: u64,
        /// The frames that were active, innermost first.
        backtrace: Backtrace,
    },
    /// The program used an operation this interpreter does not implement.
    Unsupported {
        /// The operation, named as the MIR calls it.
        operation: String,
        /// Where it happened.
        span: Span,
        /// The frames that led to it, innermost first.
        backtrace: Backtrace,
    },
}

impl VmError {
    /// Returns the diagnostic code for this failure.
    ///
    /// The mapping lives here and nowhere else, so a new variant cannot report
    /// the wrong code by accident.
    pub fn code(&self) -> seal_error_codes::ErrorCode {
        match self {
            Self::Panic(_) => codes::E2320,
            Self::StepLimit { .. } => codes::E2321,
            Self::DepthLimit { .. } => codes::E2323,
            Self::HostCallLimit { .. } => codes::E2325,
            Self::Fault { kind, .. } => kind.code(),
            Self::Unsupported { .. } => codes::E2329,
        }
    }

    /// Returns the span of the operation that failed, when it has one.
    ///
    /// Every failure is attached to the source it happened in, so a diagnostic
    /// can point at the access rather than at the function that contains it. A
    /// budget failure is about the run, not about one expression, so it names
    /// its frames and no span.
    pub fn span(&self) -> Option<Span> {
        match self {
            Self::Panic(report) => Some(report.span),
            Self::Fault { span, .. } | Self::Unsupported { span, .. } => Some(*span),
            Self::StepLimit { .. } | Self::DepthLimit { .. } | Self::HostCallLimit { .. } => None,
        }
    }

    /// Returns where the input stopped parsing and the parser's message.
    ///
    /// `None` means the failure is not a rejected input, so a caller that
    /// reports this invocation as a parse failure falls back to the call site.
    pub fn parse_failure(&self) -> Option<(Span, &str)> {
        match self {
            Self::Fault {
                kind: FaultKind::ParseFailure { span, message },
                ..
            } => Some((*span, message.as_str())),
            _ => None,
        }
    }

    /// Returns the trait method the run could not dispatch.
    ///
    /// `None` means every call the run made found an implementation. A
    /// protocol the declaration must satisfy — the input binding — is reported
    /// from this answer instead of as a fault of the macro's own code.
    pub fn missing_implementation(&self) -> Option<seal_def::DefId> {
        match self {
            Self::Fault {
                kind: FaultKind::VtableMismatch { method },
                ..
            } => Some(*method),
            _ => None,
        }
    }

    /// Returns the frames that led to the failure, innermost first.
    pub fn backtrace(&self) -> &Backtrace {
        match self {
            Self::Panic(report) => &report.backtrace,
            Self::Fault { backtrace, .. }
            | Self::StepLimit { backtrace, .. }
            | Self::DepthLimit { backtrace, .. }
            | Self::HostCallLimit { backtrace, .. }
            | Self::Unsupported { backtrace, .. } => backtrace,
        }
    }

    /// Returns the step budget of the failure, when the failure is about steps.
    pub fn budget(&self) -> Option<BudgetView> {
        match self {
            Self::StepLimit { limit, used, .. } => Some(BudgetView {
                steps: *used,
                limit: *limit,
                call_depth: Limits::CALL_DEPTH,
            }),
            _ => None,
        }
    }
}

impl fmt::Display for VmError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Panic(report) => write!(formatter, "the macro panicked: {}", report.message),
            Self::Fault { kind, .. } => write!(formatter, "vm fault: {kind}"),
            Self::StepLimit { limit, used, .. } => {
                write!(
                    formatter,
                    "the step budget of {limit} was exhausted after {used}"
                )
            }
            Self::DepthLimit { limit, .. } => {
                write!(formatter, "the call depth limit of {limit} was reached")
            }
            Self::HostCallLimit { limit, used, .. } => write!(
                formatter,
                "the host-call budget of {limit} was exhausted after {used} calls"
            ),
            Self::Unsupported { operation, .. } => {
                write!(formatter, "unsupported operation: {operation}")
            }
        }
    }
}

impl std::error::Error for VmError {}

/// How much of the chain's budget a run used.
///
/// The host reports `budget_remaining` from this; the numbers are the counter's,
/// so there is only one place that decides when a step is spent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetView {
    steps: u64,
    limit: u64,
    call_depth: usize,
}

impl BudgetView {
    /// Creates a view of a chain that has spent `steps` of `limit` steps.
    pub fn new(steps: u64, limit: u64, call_depth: usize) -> Self {
        Self {
            steps,
            limit,
            call_depth,
        }
    }

    /// Returns the steps this run charged.
    pub fn used_steps(&self) -> u64 {
        self.steps
    }

    /// Returns the configured step limit.
    pub fn step_limit(&self) -> u64 {
        self.limit
    }

    /// Returns how many steps remain.
    pub fn remaining_steps(&self) -> u64 {
        self.limit.saturating_sub(self.steps)
    }

    /// Returns the configured call-depth limit.
    pub fn call_depth(&self) -> usize {
        self.call_depth
    }
}

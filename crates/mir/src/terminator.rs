//! Terminators, which end basic blocks and carry control-flow edges.

use seal_span::Span;

use crate::id::BasicBlockId;
use crate::operand::Operand;

/// A value-to-block edge of a `SwitchInt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SwitchTarget {
    /// The discriminant value.
    pub value: u128,
    /// The block entered when the discriminant equals `value`.
    pub target: BasicBlockId,
}

/// What happens at the end of a basic block.
#[derive(Clone, Debug, PartialEq, Hash)]
pub enum TerminatorKind {
    /// Jumps to one block.
    Goto(BasicBlockId),
    /// Chooses a block from the discriminant.
    ///
    /// Boolean conditions use the values `1` (true) and `0` (false).
    SwitchInt {
        /// The value being tested.
        discriminant: Operand,
        /// Case values in source order.
        targets: Vec<SwitchTarget>,
        /// The block used when no case matches.
        otherwise: BasicBlockId,
    },
    /// Returns from the function, using the return place as the value.
    Return,
    /// Stops the program with a runtime panic.
    ///
    /// Bounds checks use this terminator: the check branches to the panic block
    /// when the index is outside the array. The message is part of the MIR so
    /// code generation does not have to reconstruct the reason.
    Panic {
        /// The message written to standard error.
        message: String,
    },
    /// Stops the program because an array index is outside its bounds.
    ///
    /// The array has a length known only after monomorphization, so the check
    /// carries the length operand and the panic message is formatted from its
    /// concrete value. Dynamic slices keep the static [`Self::Panic`] form.
    IndexOutOfBounds {
        /// The concrete array length checked against the index.
        length: Operand,
    },
    /// Stops the program with a runtime panic whose message is a `*str` value.
    ///
    /// Unlike [`Self::Panic`], the message is computed by the program, so the
    /// value is evaluated before the terminator runs. The source location is
    /// still supplied by the terminator's span.
    PanicValue {
        /// The `*str` message written to standard error.
        message: Operand,
    },
    /// Terminates the process with an `i32` status.
    Exit {
        /// The process status.
        code: Operand,
    },
    /// Control never reaches this point.
    Unreachable,
}

impl TerminatorKind {
    /// Returns the blocks this terminator can enter, in source order.
    pub fn successors(&self) -> Vec<BasicBlockId> {
        match self {
            Self::Goto(target) => vec![*target],
            Self::SwitchInt {
                targets, otherwise, ..
            } => targets
                .iter()
                .map(|target| target.target)
                .chain(std::iter::once(*otherwise))
                .collect(),
            Self::Return
            | Self::Panic { .. }
            | Self::IndexOutOfBounds { .. }
            | Self::PanicValue { .. }
            | Self::Exit { .. }
            | Self::Unreachable => Vec::new(),
        }
    }
}

/// A terminator together with its source location.
#[derive(Clone, Debug, PartialEq)]
pub struct Terminator {
    /// What happens.
    pub kind: TerminatorKind,
    /// The source range this terminator came from.
    pub span: Span,
}

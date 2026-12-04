//! The frame one invocation runs in.
//!
//! A frame owns the locals of one body and nothing else: no allocation table, no
//! diagnostic context, no budget. Those belong to the invocation, which may run a
//! nested body, and a frame that reached them would make every nested call a
//! second copy of the engine's state.
//!
//! Locals start empty. A slot is written by an assignment and read by an operand,
//! and reading a slot that holds nothing is reported rather than defaulted: the
//! front end proved that a local is initialized before every read on the paths
//! it accepted, so an empty read is a compiler bug, and a defaulted value would
//! turn it into a wrong answer.

use seal_interp::ConstValue;
use seal_mir::{Body, LocalId};
use seal_ty::TyId;

use crate::{PathError, Place};

/// One local's storage.
#[derive(Clone, Debug)]
struct Slot {
    ty: TyId,
    value: Option<ConstValue>,
}

/// The locals of one body, and the steps that address them.
#[derive(Clone, Debug)]
pub struct Frame {
    slots: Vec<Slot>,
    return_local: LocalId,
    arg_count: usize,
}

impl Frame {
    /// Creates a frame for `body` with every local empty.
    pub fn new(body: &Body) -> Self {
        let slots = body
            .locals
            .iter()
            .map(|decl| Slot {
                ty: decl.ty,
                value: None,
            })
            .collect();
        Self {
            slots,
            return_local: Body::return_local(),
            arg_count: body.arg_count,
        }
    }

    /// Returns how many arguments the body takes, excluding the return place.
    pub fn arg_count(&self) -> usize {
        self.arg_count
    }

    /// Returns how many locals the frame has.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Returns whether the body has no locals at all.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Writes the return place.
    ///
    /// The value is what the body produced; the caller reads it with
    /// [`Frame::take_return`].
    pub fn set_return(&mut self, value: ConstValue) -> Result<(), FrameError> {
        self.write_local(self.return_local, value)
    }

    /// Takes the return place's value, leaving the slot empty.
    pub fn take_return(&mut self) -> Result<ConstValue, FrameError> {
        let local = self.return_local;
        self.slots
            .get_mut(local.index() as usize)
            .and_then(|slot| slot.value.take())
            .ok_or(FrameError::Uninitialized(local))
    }

    /// Writes one local whole.
    pub fn write_local(&mut self, local: LocalId, value: ConstValue) -> Result<(), FrameError> {
        let slot = self.slot_mut(local)?;
        slot.value = Some(value);
        Ok(())
    }

    /// Reads one local whole, without consuming it.
    pub fn read_local(&self, local: LocalId) -> Result<&ConstValue, FrameError> {
        self.slot(local)?
            .value
            .as_ref()
            .ok_or(FrameError::Uninitialized(local))
    }

    /// Moves one local's value out, leaving the slot empty.
    pub fn take_local(&mut self, local: LocalId) -> Result<ConstValue, FrameError> {
        self.slot_mut(local)?
            .value
            .take()
            .ok_or(FrameError::Uninitialized(local))
    }

    /// Returns the type of one local.
    pub fn local_type(&self, local: LocalId) -> Result<TyId, FrameError> {
        Ok(self.slot(local)?.ty)
    }

    /// Reads the value at `place`.
    pub fn read(&self, place: &Place) -> Result<&ConstValue, FrameError> {
        match place.root {
            seal_mir::PlaceRoot::Local(local) => {
                let root = self.read_local(local)?;
                Ok(place.path.get(root)?)
            }
            seal_mir::PlaceRoot::Static(definition) => Err(FrameError::NotAValueRoot(
                seal_mir::PlaceRoot::Static(definition),
            )),
            seal_mir::PlaceRoot::Const(definition) => Err(FrameError::NotAValueRoot(
                seal_mir::PlaceRoot::Const(definition),
            )),
        }
    }

    /// Writes `value` at `place`.
    ///
    /// A write through an empty local is reported: the place names storage that
    /// the body has not filled, so writing into it would create a value the front
    /// end never saw.
    pub fn write(&mut self, place: &Place, value: ConstValue) -> Result<(), FrameError> {
        let seal_mir::PlaceRoot::Local(local) = place.root else {
            return Err(FrameError::NotAValueRoot(place.root));
        };
        if place.path.is_empty() {
            return self.write_local(local, value);
        }
        let root = self
            .slot_mut(local)?
            .value
            .as_mut()
            .ok_or(FrameError::Uninitialized(local))?;
        place.path.set(root, value)?;
        Ok(())
    }

    /// Returns the index one local holds, for an index projection.
    ///
    /// The lookup is total over the frame: a local that holds no value, or one
    /// that does not hold an index, contributes `None`, which resolution turns
    /// into `MissingIndex`.
    pub fn index_of(&self, local: LocalId) -> Option<u64> {
        let value = self.slots.get(local.index() as usize)?.value.as_ref()?;
        match value {
            ConstValue::Int { bits, .. } => Some(*bits as u64),
            _ => None,
        }
    }

    fn slot(&self, local: LocalId) -> Result<&Slot, FrameError> {
        self.slots
            .get(local.index() as usize)
            .ok_or(FrameError::NoSuchLocal(local))
    }

    fn slot_mut(&mut self, local: LocalId) -> Result<&mut Slot, FrameError> {
        self.slots
            .get_mut(local.index() as usize)
            .ok_or(FrameError::NoSuchLocal(local))
    }
}

/// Why a local could not be read or written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The body has no such local.
    NoSuchLocal(LocalId),
    /// The local holds no value.
    Uninitialized(LocalId),
    /// The place starts at a static or a constant, which the frame does not own.
    NotAValueRoot(seal_mir::PlaceRoot),
    /// A step did not fit the value it landed on.
    Path(PathError),
}

impl From<PathError> for FrameError {
    fn from(error: PathError) -> Self {
        Self::Path(error)
    }
}

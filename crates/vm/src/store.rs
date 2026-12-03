//! Typed slots and structural access to the values they hold.
//!
//! Every local is own slot in one store, so a reference to a local is an
//! allocation identifier plus a path, exactly like a reference in constant
//! evaluation. Slots hold [`ConstValue`]s, which means a place is a path into a
//! tree rather than a byte range: the VM needs no layout to read `p.y` and cannot
//! read outside a value.
//!
//! A slot is never freed during a run. A borrow checker already proved that a
//! live reference cannot outlive its frame, and the store's size is bounded by
//! the number of frames and the size of their bodies.

use seal_def::DefId;
use seal_index::{IndexVec, newtype_index};
use seal_interp::{AllocId, ConstValue};
use seal_ty::VariantIdx;

use crate::error::FaultKind;

newtype_index! {
    /// Index of a local's slot inside one frame's slot table.
    pub(crate) struct SlotId;
}

/// One typed storage slot.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Slot {
    /// The declared type of the slot.
    pub(crate) ty: seal_ty::TyId,
    /// The stored value, or `None` before the first write.
    pub(crate) value: Option<ConstValue>,
}

/// All slots of one run, in allocation order.
#[derive(Clone, Debug, Default)]
pub(crate) struct Store {
    slots: IndexVec<AllocId, Slot>,
}

impl Store {
    /// Creates an empty store.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Adds a slot and returns its identifier.
    pub(crate) fn push(&mut self, ty: seal_ty::TyId, value: Option<ConstValue>) -> AllocId {
        self.slots.push(Slot { ty, value })
    }

    /// Returns a slot's declared type.
    pub(crate) fn ty(&self, id: AllocId) -> Option<seal_ty::TyId> {
        self.slots.get(id).map(|slot| slot.ty)
    }

    /// Reads a slot's value.
    pub(crate) fn read(&self, id: AllocId) -> Result<&ConstValue, FaultKind> {
        self.slots
            .get(id)
            .and_then(|slot| slot.value.as_ref())
            .ok_or(FaultKind::UninitializedPlace)
    }

    /// Writes a slot's value.
    pub(crate) fn write(&mut self, id: AllocId, value: ConstValue) -> Result<(), FaultKind> {
        let slot = self.slots.get_mut(id).ok_or(FaultKind::InvalidPlace)?;
        slot.value = Some(value);
        Ok(())
    }

    /// Moves a slot's value out, leaving it uninitialized.
    pub(crate) fn take(&mut self, id: AllocId) -> Result<ConstValue, FaultKind> {
        let slot = self.slots.get_mut(id).ok_or(FaultKind::InvalidPlace)?;
        slot.value.take().ok_or(FaultKind::UninitializedPlace)
    }
}

/// One step of a place's path inside a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// A struct field, by declaration index.
    Field(usize),
    /// A variant's field, by variant and declaration index.
    VariantField(VariantIdx, usize),
    /// A tuple element.
    TupleField(usize),
    /// An array or slice element.
    Index(u64),
    /// A union's active member.
    UnionField(DefId),
}

impl Step {
    /// Returns the name the diagnostics use for this step.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Field(_) => "field",
            Self::VariantField(..) => "variant field",
            Self::TupleField(_) => "tuple field",
            Self::Index(_) => "index",
            Self::UnionField(_) => "union field",
        }
    }
}

/// Reads the value at `path` from `value`.
pub(crate) fn read_at<'a>(
    value: &'a ConstValue,
    path: &[Step],
) -> Result<&'a ConstValue, FaultKind> {
    let Some((first, rest)) = path.split_first() else {
        return Ok(value);
    };
    let next = match (first, value) {
        (Step::Field(index), ConstValue::Struct { fields, .. }) => {
            &fields
                .get(*index)
                .ok_or(FaultKind::Projection {
                    projection: "field",
                })?
                .1
        }
        (Step::VariantField(_, index), ConstValue::Variant { fields, .. }) => {
            &fields
                .get(*index)
                .ok_or(FaultKind::Projection {
                    projection: "variant field",
                })?
                .1
        }
        (Step::TupleField(index), ConstValue::Tuple(elements)) => {
            elements.get(*index).ok_or(FaultKind::Projection {
                projection: "tuple field",
            })?
        }
        (Step::Index(index), ConstValue::Array(elements)) => {
            let index = usize::try_from(*index).map_err(|_| FaultKind::Projection {
                projection: "index",
            })?;
            elements.get(index).ok_or(FaultKind::Projection {
                projection: "index",
            })?
        }
        (
            Step::UnionField(field),
            ConstValue::Union {
                field: active,
                value,
                ..
            },
        ) => {
            if active != field {
                return Err(FaultKind::Projection {
                    projection: "union field",
                });
            }
            value
        }
        (step, _) => {
            return Err(FaultKind::Projection {
                projection: step.name(),
            });
        }
    };
    read_at(next, rest)
}

/// Writes `new` at `path` inside `value`.
///
/// A write through a union selects the member: the union is rebuilt around the
/// new value, because the old member's bytes were never a value of the new type.
pub(crate) fn write_at(
    value: &mut ConstValue,
    path: &[Step],
    new: ConstValue,
) -> Result<(), FaultKind> {
    let Some((first, rest)) = path.split_first() else {
        *value = new;
        return Ok(());
    };
    if rest.is_empty() {
        if let Step::UnionField(field) = first {
            let (adt, args) = match value {
                ConstValue::Union { adt, args, .. } => (*adt, *args),
                _ => {
                    return Err(FaultKind::Projection {
                        projection: "union field",
                    });
                }
            };
            *value = ConstValue::Union {
                adt,
                args,
                field: *field,
                value: Box::new(new),
            };
            return Ok(());
        }
    }
    let next = match (first, value) {
        (Step::Field(index), ConstValue::Struct { fields, .. }) => {
            &mut fields
                .get_mut(*index)
                .ok_or(FaultKind::Projection {
                    projection: "field",
                })?
                .1
        }
        (Step::VariantField(_, index), ConstValue::Variant { fields, .. }) => {
            &mut fields
                .get_mut(*index)
                .ok_or(FaultKind::Projection {
                    projection: "variant field",
                })?
                .1
        }
        (Step::TupleField(index), ConstValue::Tuple(elements)) => {
            elements.get_mut(*index).ok_or(FaultKind::Projection {
                projection: "tuple field",
            })?
        }
        (Step::Index(index), ConstValue::Array(elements)) => {
            let index = usize::try_from(*index).map_err(|_| FaultKind::Projection {
                projection: "index",
            })?;
            elements.get_mut(index).ok_or(FaultKind::Projection {
                projection: "index",
            })?
        }
        (step, _) => {
            return Err(FaultKind::Projection {
                projection: step.name(),
            });
        }
    };
    write_at(next, rest, new)
}

/// Returns the name of a value's shape, for a mismatch diagnostic.
pub(crate) fn shape(value: &ConstValue) -> &'static str {
    match value {
        ConstValue::Int { .. } => "an integer",
        ConstValue::Float { .. } => "a float",
        ConstValue::Bool(_) => "a boolean",
        ConstValue::Char(_) => "a character",
        ConstValue::Unit => "unit",
        ConstValue::Tuple(_) => "a tuple",
        ConstValue::Array(_) => "an array",
        ConstValue::Struct { .. } => "a struct",
        ConstValue::Union { .. } => "a union",
        ConstValue::Variant { .. } => "a variant",
        ConstValue::Str { .. } => "a string",
        ConstValue::Ref { .. } => "a reference",
        ConstValue::Slice { .. } => "a slice",
        ConstValue::Dyn { .. } => "a trait object",
        ConstValue::RawPtr { .. } => "a raw pointer",
        ConstValue::RawSlice { .. } => "a raw slice pointer",
        ConstValue::RawStr { .. } | ConstValue::RawStrData { .. } => "a raw string pointer",
        ConstValue::RawDyn { .. } => "a raw trait-object pointer",
    }
}

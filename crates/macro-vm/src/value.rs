//! Places, resolved structurally.
//!
//! A place names storage: a root (a local, a static, a constant) followed by
//! steps into it. MIR writes those steps as [`seal_mir::Projection`], which is a
//! layout question — a field is a `DefId` and its offset depends on the type. The
//! engine does not work with offsets: it works with the aggregate a local holds,
//! so a step is resolved by *selecting* the field it names, not by reading bytes
//! at an offset.
//!
//! That keeps the engine independent of layout for everything except a
//! dereference, which is the one step that names an allocation instead of a
//! value. A step that does not fit the value it lands on is reported, never
//! guessed: a projection the front end should not have produced is a bug, and a
//! silently zeroed field would hide it.

use seal_def::DefId;
use seal_interp::ConstValue;
use seal_mir::PlaceRoot;
use seal_ty::VariantIdx;

/// One step into a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProjectionStep {
    /// Selects a struct field by its definition.
    Field(DefId),
    /// Selects a tuple element by position.
    Tuple(u32),
    /// Selects an array element by position.
    Array(u64),
    /// Selects the active field of a union.
    UnionField(DefId),
    /// Selects one field of one enum variant.
    Variant {
        /// The variant the value must be in.
        variant: VariantIdx,
        /// The field selected inside it.
        field: DefId,
    },
    /// Reads through a reference.
    Deref,
}

/// A sequence of steps into a value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Path {
    steps: Vec<ProjectionStep>,
}

impl Path {
    /// Creates an empty path: the value itself.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one step.
    pub fn push(&mut self, step: ProjectionStep) {
        self.steps.push(step);
    }

    /// Returns the steps in order.
    pub fn steps(&self) -> &[ProjectionStep] {
        &self.steps
    }

    /// Returns how many steps the path has.
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Returns whether the path names the value itself.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Returns the value `root` holds at this path.
    pub fn get<'a>(&self, root: &'a ConstValue) -> Result<&'a ConstValue, PathError> {
        let mut value = root;
        for step in &self.steps {
            value = step.select(value)?;
        }
        Ok(value)
    }

    /// Returns the value `root` holds at this path, mutably.
    pub fn get_mut<'a>(&self, root: &'a mut ConstValue) -> Result<&'a mut ConstValue, PathError> {
        let mut value = root;
        for step in &self.steps {
            value = step.select_mut(value)?;
        }
        Ok(value)
    }

    /// Writes `replacement` at this path.
    ///
    /// The value that was there is replaced whole: the engine never writes part
    /// of an aggregate through an offset, so a write is one assignment.
    pub fn set(&self, root: &mut ConstValue, replacement: ConstValue) -> Result<(), PathError> {
        *self.get_mut(root)? = replacement;
        Ok(())
    }
}

impl ProjectionStep {
    /// Returns the value this step selects from `value`.
    pub fn select<'a>(&self, value: &'a ConstValue) -> Result<&'a ConstValue, PathError> {
        match (self, value) {
            (Self::Tuple(index), ConstValue::Tuple(elements)) => {
                elements.get(*index as usize).ok_or(PathError::OutOfBounds {
                    index: u64::from(*index),
                    len: elements.len() as u64,
                })
            }
            (Self::Array(index), ConstValue::Array(elements)) => {
                elements.get(*index as usize).ok_or(PathError::OutOfBounds {
                    index: *index,
                    len: elements.len() as u64,
                })
            }
            (Self::Field(field), ConstValue::Struct { fields, .. }) => fields
                .iter()
                .find(|(name, _)| name == field)
                .map(|(_, value)| value)
                .ok_or(PathError::MissingField(*field)),
            (
                Self::UnionField(field),
                ConstValue::Union {
                    field: active,
                    value,
                    ..
                },
            ) => {
                if active == field {
                    Ok(value)
                } else {
                    Err(PathError::InactiveUnionField(*field))
                }
            }
            (
                Self::Variant { variant, field },
                ConstValue::Variant {
                    variant: active,
                    fields,
                    ..
                },
            ) => {
                if active != variant {
                    return Err(PathError::WrongVariant {
                        expected: *variant,
                        found: *active,
                    });
                }
                fields
                    .iter()
                    .find(|(name, _)| name == field)
                    .map(|(_, value)| value)
                    .ok_or(PathError::MissingField(*field))
            }
            (Self::Deref, _) => Err(PathError::DerefNeedsAnAllocation),
            (step, value) => Err(PathError::NotAnAggregate {
                step: *step,
                shape: shape_of(value),
            }),
        }
    }

    /// Returns the value this step selects from `value`, mutably.
    ///
    /// The mutable form repeats the selection instead of sharing it with the
    /// shared form: a lookup that returns a borrow and then writes through it
    /// would need the length before the borrow, and reading the length after a
    /// mutable borrow is exactly the aliasing the borrow checker exists to stop.
    pub fn select_mut<'a>(
        &self,
        value: &'a mut ConstValue,
    ) -> Result<&'a mut ConstValue, PathError> {
        match (self, value) {
            (Self::Tuple(index), ConstValue::Tuple(elements)) => {
                let len = elements.len() as u64;
                elements
                    .get_mut(*index as usize)
                    .ok_or(PathError::OutOfBounds {
                        index: u64::from(*index),
                        len,
                    })
            }
            (Self::Array(index), ConstValue::Array(elements)) => {
                let len = elements.len() as u64;
                elements
                    .get_mut(*index as usize)
                    .ok_or(PathError::OutOfBounds { index: *index, len })
            }
            (Self::Field(field), ConstValue::Struct { fields, .. }) => {
                let position = fields.iter().position(|(name, _)| name == field);
                match position {
                    Some(position) => Ok(&mut fields[position].1),
                    None => Err(PathError::MissingField(*field)),
                }
            }
            (
                Self::UnionField(field),
                ConstValue::Union {
                    field: active,
                    value,
                    ..
                },
            ) => {
                if active == field {
                    Ok(&mut **value)
                } else {
                    Err(PathError::InactiveUnionField(*field))
                }
            }
            (
                Self::Variant { variant, field },
                ConstValue::Variant {
                    variant: active,
                    fields,
                    ..
                },
            ) => {
                if active != variant {
                    return Err(PathError::WrongVariant {
                        expected: *variant,
                        found: *active,
                    });
                }
                let position = fields.iter().position(|(name, _)| name == field);
                match position {
                    Some(position) => Ok(&mut fields[position].1),
                    None => Err(PathError::MissingField(*field)),
                }
            }
            (Self::Deref, _) => Err(PathError::DerefNeedsAnAllocation),
            (step, value) => Err(PathError::NotAnAggregate {
                step: *step,
                shape: shape_of(value),
            }),
        }
    }
}

/// A place: a root and the steps into it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    /// Where the place starts.
    pub root: PlaceRoot,
    /// The steps from the root to the storage.
    pub path: Path,
}

impl Place {
    /// Creates a place that names exactly `root`.
    pub fn new(root: PlaceRoot) -> Self {
        Self {
            root,
            path: Path::new(),
        }
    }
}

/// Why a step did not fit the value it landed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    /// The value is not the aggregate the step expects.
    NotAnAggregate {
        /// The step that was attempted.
        step: ProjectionStep,
        /// The shape of the value it landed on.
        shape: &'static str,
    },
    /// The struct or variant has no such field.
    MissingField(DefId),
    /// The value is in a different variant than the step expects.
    WrongVariant {
        /// The variant the step names.
        expected: VariantIdx,
        /// The variant the value holds.
        found: VariantIdx,
    },
    /// The union's active field is not the one the step names.
    InactiveUnionField(DefId),
    /// The index is past the end of the aggregate.
    OutOfBounds {
        /// The index the step names.
        index: u64,
        /// How many elements the value has.
        len: u64,
    },
    /// A dereference names an allocation, and this value is not one.
    DerefNeedsAnAllocation,
    /// An index projection named a local that holds no value.
    MissingIndex(seal_mir::LocalId),
}

/// Returns a name for the shape of `value`, for diagnostics and traces.
pub(crate) fn shape_of(value: &ConstValue) -> &'static str {
    match value {
        ConstValue::Int { .. } => "an integer",
        ConstValue::Float { .. } => "a float",
        ConstValue::Bool(_) => "a boolean",
        ConstValue::Char(_) => "a character",
        ConstValue::Unit => "the unit value",
        ConstValue::Tuple(_) => "a tuple",
        ConstValue::Array(_) => "an array",
        ConstValue::Struct { .. } => "a struct",
        ConstValue::Union { .. } => "a union",
        ConstValue::Variant { .. } => "an enum variant",
        ConstValue::Str { .. } => "a string",
        ConstValue::Ref { .. } => "a reference",
        ConstValue::Slice { .. } => "a slice",
        ConstValue::Dyn { .. } => "a trait object",
        ConstValue::RawPtr { .. } => "a raw pointer",
        ConstValue::RawSlice { .. } => "a raw slice",
        _ => "a value this engine does not name",
    }
}

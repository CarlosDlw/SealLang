//! The address space: typed slots and heap regions.
//!
//! Every local is a cell in one store, so a reference to a local is an
//! allocation identifier plus a path, exactly like a reference in constant
//! evaluation. A slot holds a [`ConstValue`], which means a place inside a frame
//! is a path into a tree rather than a byte range: the VM needs no layout to read
//! `p.y` and cannot read outside a value.
//!
//! A cell is either a typed slot of a frame or a heap region (whose bytes live in
//! [`VmHeap`]), and both share the identifier space on purpose: a pointer value
//! names either the same way, so `*p` and `*raw p` are one mechanism. A code
//! address joins the same space when function pointers become values (S5e).
//!
//! A slot is never freed during a run. A borrow checker already proved that a
//! live reference cannot outlive its frame, and the store's size is bounded by
//! the number of frames and the size of their bodies.

use std::collections::BTreeMap;

use seal_def::DefId;
use seal_index::{IndexVec, newtype_index};
use seal_interp::{AllocId, ConstValue, Handle};
use seal_symbol::Symbol;
use seal_ty::{Instance, VariantIdx};

use crate::error::FaultKind;
use crate::heap::{HeapPointer, HeapStats, VmHeap};

/// How many heap regions one run may have slots for.
///
/// The byte budget is the limit that matters; this bounds the bookkeeping a run
/// can accumulate from many tiny allocations.
const REGION_CAPACITY: usize = 4096;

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
    /// The paths a move took out of the value.
    ///
    /// The language lets a field of a value be moved out, and the value keeps
    /// its type and its remaining fields. These are the drop flags that tell the
    /// glue what is still there: a path under one of them is dead, and writing
    /// the path again revives it.
    pub(crate) moved: Vec<Vec<Step>>,
}

/// One cell of the address space.
///
/// The three kinds share the identifier space on purpose, so a pointer value names
/// any of them the same way and the interpreter never guesses from the number.
#[derive(Clone, Debug)]
pub(crate) enum Cell {
    /// A typed storage slot of a frame.
    Slot(Slot),
    /// A heap region, named by the pointer its allocation returned.
    ///
    /// The region keeps the type its bytes hold, so a local whose value was
    /// promoted answers the same questions a slot does.
    Heap {
        /// The pointer the allocation returned.
        pointer: HeapPointer,
        /// The type stored at the region's start.
        ty: seal_ty::TyId,
        /// The byte offsets the program moved out of the region.
        ///
        /// Bytes have no uninitialized marker of their own, so a move records
        /// one here: the value the move copied out belongs to its new owner, and
        /// a drop descending on the same bytes must leave them alone. A write to
        /// an offset revives it, which is what makes a move followed by an
        /// assignment drop the value exactly once.
        moved: Vec<u64>,
    },
    /// A code address: a function pointer value names an instance.
    Code(Instance),
    /// An address with no storage behind it, which an integer cast to a pointer
    /// produces. It carries the integer the program asked for and nothing else,
    /// so comparing it and reading its address work while any access through it
    /// is a fault.
    Address(u64),
}

/// Every cell of one run, in allocation order.
#[derive(Clone, Debug)]
pub(crate) struct Store {
    cells: IndexVec<AllocId, Cell>,
    regions: BTreeMap<u32, AllocId>,
    code: Vec<(Instance, AllocId)>,
    statics: BTreeMap<Symbol, AllocId>,
    /// Every address a program exposed, and the storage it named.
    ///
    /// Exposing an address is how the language says "this integer still knows
    /// the storage it came from", so casting it back reclaims that storage. An
    /// integer the program invented was never exposed, so it names nothing and
    /// becomes an address cell instead.
    addressed: BTreeMap<u64, (AllocId, u64)>,
    heap: VmHeap,
}

impl Store {
    /// Creates an empty store whose heap has `heap_bytes` of budget.
    pub(crate) fn new(heap_bytes: u64, pointer_width: u8) -> Self {
        Self {
            cells: IndexVec::new(),
            regions: BTreeMap::new(),
            code: Vec::new(),
            statics: BTreeMap::new(),
            addressed: BTreeMap::new(),
            heap: VmHeap::new(REGION_CAPACITY, heap_bytes, pointer_width),
        }
    }

    /// Adds a typed slot and returns its identifier.
    pub(crate) fn push(&mut self, ty: seal_ty::TyId, value: Option<ConstValue>) -> AllocId {
        self.cells.push(Cell::Slot(Slot {
            ty,
            value,
            moved: Vec::new(),
        }))
    }

    /// Adds a heap region and returns the cell that names it.
    pub(crate) fn push_heap(&mut self, pointer: HeapPointer, ty: seal_ty::TyId) -> AllocId {
        let id = self.cells.push(Cell::Heap {
            pointer,
            ty,
            moved: Vec::new(),
        });
        self.regions.insert(pointer.region().index(), id);
        id
    }

    /// Replaces a slot with the heap region that now holds its value.
    ///
    /// Promotion keeps the cell identifier, so every reference the program built
    /// to the local keeps naming the same storage; only the way the storage is
    /// read changes, from a typed tree to checked bytes.
    pub(crate) fn promote(&mut self, id: AllocId, pointer: HeapPointer) -> Result<(), FaultKind> {
        let cell = self.cells.get_mut(id).ok_or(FaultKind::InvalidPlace)?;
        let Cell::Slot(slot) = cell else {
            return Err(FaultKind::InvalidPlace);
        };
        let ty = slot.ty;
        *cell = Cell::Heap {
            pointer,
            ty,
            moved: Vec::new(),
        };
        self.regions.insert(pointer.region().index(), id);
        Ok(())
    }

    /// Returns the heap region a cell names, when it names one.
    pub(crate) fn heap_of(&self, id: AllocId) -> Option<HeapPointer> {
        match self.cells.get(id) {
            Some(Cell::Heap { pointer, .. }) => Some(*pointer),
            _ => None,
        }
    }

    /// Adds a code address for `instance`, reusing the one that already names it.
    ///
    /// Two constants naming one function must compare as one address, so the cell
    /// is keyed by the instance rather than by how the value was written.
    pub(crate) fn push_code(&mut self, instance: Instance) -> AllocId {
        if let Some((_, id)) = self.code.iter().find(|(named, _)| *named == instance) {
            return *id;
        }
        let id = self.cells.push(Cell::Code(instance));
        self.code.push((instance, id));
        id
    }

    /// Adds an address with no storage behind it.
    ///
    /// The cell exists so a pointer value can name an integer without pretending
    /// some region lives there; the address is the whole payload, and a second
    /// pointer built from the same integer compares equal to the first.
    pub(crate) fn address(&mut self, address: u64) -> AllocId {
        if let Some((id, _)) = self
            .cells
            .iter_enumerated()
            .find(|(_, cell)| matches!(cell, Cell::Address(named) if *named == address))
        {
            return id;
        }
        self.cells.push(Cell::Address(address))
    }

    /// Records that `address` names `(cell, offset)`.
    pub(crate) fn record_address(&mut self, address: u64, cell: AllocId, offset: u64) {
        self.addressed.insert(address, (cell, offset));
    }

    /// Returns the storage an exposed address names, if the program exposed it.
    pub(crate) fn reclaim(&self, address: u64) -> Option<(AllocId, u64)> {
        self.addressed.get(&address).copied()
    }

    /// Returns the address a cell carries, when it carries one without storage.
    pub(crate) fn address_of(&self, id: AllocId) -> Option<u64> {
        match self.cells.get(id) {
            Some(Cell::Address(address)) => Some(*address),
            _ => None,
        }
    }

    /// Returns the static cell holding an interned string's bytes, when one was
    /// materialized.
    pub(crate) fn static_of(&self, value: Symbol) -> Option<AllocId> {
        self.statics.get(&value).copied()
    }

    /// Records the static cell that holds an interned string's bytes.
    pub(crate) fn push_static(&mut self, value: Symbol, id: AllocId) {
        self.statics.insert(value, id);
    }

    /// Returns every static cell, in address order.
    pub(crate) fn statics(&self) -> Vec<AllocId> {
        self.statics.values().copied().collect()
    }

    /// Forgets every static cell after its region was released.
    pub(crate) fn clear_statics(&mut self) {
        self.statics.clear();
    }

    /// Returns the instance a code address names, when it names one.
    pub(crate) fn code_of(&self, id: AllocId) -> Option<Instance> {
        match self.cells.get(id) {
            Some(Cell::Code(instance)) => Some(*instance),
            _ => None,
        }
    }

    /// Returns the cell that names a heap region.
    pub(crate) fn cell_of_region(&self, region: Handle) -> Option<AllocId> {
        self.regions.get(&region.index()).copied()
    }

    /// Returns the heap.
    pub(crate) fn heap(&self) -> &VmHeap {
        &self.heap
    }

    /// Returns the heap for allocation and writing.
    pub(crate) fn heap_mut(&mut self) -> &mut VmHeap {
        &mut self.heap
    }

    /// Returns the heap stats a run reports.
    pub(crate) fn heap_stats(&self) -> HeapStats {
        self.heap.stats()
    }

    /// Returns a slot's declared type.
    pub(crate) fn ty(&self, id: AllocId) -> Option<seal_ty::TyId> {
        match self.cells.get(id) {
            Some(Cell::Slot(slot)) => Some(slot.ty),
            Some(Cell::Heap { ty, .. }) => Some(*ty),
            _ => None,
        }
    }

    /// Reads a slot's value.
    pub(crate) fn read(&self, id: AllocId) -> Result<&ConstValue, FaultKind> {
        match self.cells.get(id) {
            Some(Cell::Slot(slot)) => slot.value.as_ref().ok_or(FaultKind::UninitializedPlace),
            Some(_) => Err(FaultKind::InvalidPlace),
            None => Err(FaultKind::UninitializedPlace),
        }
    }

    /// Writes a slot's value.
    pub(crate) fn write(&mut self, id: AllocId, value: ConstValue) -> Result<(), FaultKind> {
        match self.cells.get_mut(id) {
            Some(Cell::Slot(slot)) => {
                slot.value = Some(value);
                slot.moved.clear();
                Ok(())
            }
            _ => Err(FaultKind::InvalidPlace),
        }
    }

    /// Moves a slot's value out, leaving it uninitialized.
    pub(crate) fn take(&mut self, id: AllocId) -> Result<ConstValue, FaultKind> {
        match self.cells.get_mut(id) {
            Some(Cell::Slot(slot)) => {
                slot.moved.clear();
                slot.value.take().ok_or(FaultKind::UninitializedPlace)
            }
            _ => Err(FaultKind::InvalidPlace),
        }
    }

    /// Records that a move took `path` out of a slot's value.
    pub(crate) fn mark_moved(&mut self, id: AllocId, path: &[Step]) {
        if let Some(Cell::Slot(slot)) = self.cells.get_mut(id) {
            slot.moved.push(path.to_vec());
        }
    }

    /// Records that a move took the value at `offset` out of a region.
    pub(crate) fn mark_moved_offset(&mut self, id: AllocId, offset: u64) {
        if let Some(Cell::Heap { moved, .. }) = self.cells.get_mut(id) {
            if !moved.contains(&offset) {
                moved.push(offset);
            }
        }
    }

    /// Returns whether a move took the value at `offset` out of a region.
    pub(crate) fn is_moved_offset(&self, id: AllocId, offset: u64) -> bool {
        match self.cells.get(id) {
            Some(Cell::Heap { moved, .. }) => moved.contains(&offset),
            _ => false,
        }
    }

    /// Revives one offset of a region a write re-initialized.
    pub(crate) fn clear_moved_offset(&mut self, id: AllocId, offset: u64) {
        if let Some(Cell::Heap { moved, .. }) = self.cells.get_mut(id) {
            moved.retain(|moved| *moved != offset);
        }
    }

    /// Returns whether a move took `path` out of a slot's value.
    ///
    /// A path is dead when it is a moved path or lives under one, because moving
    /// a value moves everything inside it.
    pub(crate) fn is_moved(&self, id: AllocId, path: &[Step]) -> bool {
        match self.cells.get(id) {
            Some(Cell::Slot(slot)) => slot.moved.iter().any(|moved| path.starts_with(moved)),
            _ => false,
        }
    }

    /// Revives a path a write re-initialized, and everything under it.
    pub(crate) fn clear_moved(&mut self, id: AllocId, path: &[Step]) {
        if let Some(Cell::Slot(slot)) = self.cells.get_mut(id) {
            slot.moved.retain(|moved| !moved.starts_with(path));
        }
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

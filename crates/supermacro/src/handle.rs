//! Handles: what the boundary passes instead of pointers.
//!
//! A handle is a `(kind, index, generation)` triple packed into one word. The
//! kind keeps a token from being used as a stream; the generation keeps a slot
//! from being silently reused after it was freed, which is what turns "the macro
//! kept a stale stream" into `E2327` instead of a wrong answer.
//!
//! The tables are dense and append-only within an invocation, so slot order is
//! creation order, and iteration over them is deterministic. Nothing here
//! depends on an address, a hash, or the allocator.

use std::marker::PhantomData;

/// Which table a handle indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HandleKind {
    /// A token stream.
    Stream,
    /// One token, which may be a group.
    Token,
    /// A source span.
    Span,
    /// A cursor over one stream.
    Cursor,
    /// A diagnostic a macro built.
    Diagnostic,
    /// A list of streams a macro built, for `quote!` repetition.
    StreamList,
    /// One node of a lossless syntax tree.
    Syntax,
    /// A list of syntax nodes a macro built.
    SyntaxList,
    /// A declaration builder a macro is filling in.
    Builder,
    /// A type the front end resolved.
    Type,
    /// The answer to one type question, which carries either the type or the
    /// reason there is none.
    Query,
    /// One definition a query answered.
    Def,
    /// A list of definitions a query answered, in declaration order.
    DefList,
    /// A value a constant query answered.
    Const,
    /// A value a configuration query answered.
    Config,
    /// The helper attributes one derive group claimed on a target.
    HelperGroup,
    /// One position's helper attributes.
    HelperList,
    /// One helper attribute.
    HelperAttribute,
    /// A macro a programmatic expansion resolved.
    MacroRef,
    /// The facts of one resolved macro.
    MacroInfo,
    /// The answer to one programmatic expansion.
    ExpandOutcome,
    /// The diagnostics one callee reported.
    DiagnosticList,
    /// A syntax context a macro built or received.
    Context,
}

impl HandleKind {
    /// Returns every handle kind, in table order.
    pub const ALL: [Self; 23] = [
        Self::Stream,
        Self::Token,
        Self::Span,
        Self::Cursor,
        Self::Diagnostic,
        Self::StreamList,
        Self::Syntax,
        Self::SyntaxList,
        Self::Builder,
        Self::Type,
        Self::Query,
        Self::Def,
        Self::DefList,
        Self::Const,
        Self::Config,
        Self::HelperGroup,
        Self::HelperList,
        Self::HelperAttribute,
        Self::MacroRef,
        Self::MacroInfo,
        Self::ExpandOutcome,
        Self::DiagnosticList,
        Self::Context,
    ];

    /// Returns the tag this kind occupies in a packed handle.
    const fn tag(self) -> u64 {
        match self {
            Self::Stream => 1,
            Self::Token => 2,
            Self::Span => 3,
            Self::Cursor => 4,
            Self::Diagnostic => 5,
            Self::StreamList => 6,
            Self::Syntax => 7,
            Self::SyntaxList => 8,
            Self::Builder => 9,
            Self::Type => 10,
            Self::Query => 11,
            Self::Def => 12,
            Self::DefList => 13,
            Self::Const => 14,
            Self::Config => 15,
            Self::HelperGroup => 16,
            Self::HelperList => 17,
            Self::HelperAttribute => 18,
            Self::MacroRef => 19,
            Self::MacroInfo => 20,
            Self::ExpandOutcome => 21,
            Self::DiagnosticList => 22,
            Self::Context => 23,
        }
    }

    /// Returns the kind with this tag, or `None` for a forged word.
    const fn from_tag(tag: u64) -> Option<Self> {
        Some(match tag {
            1 => Self::Stream,
            2 => Self::Token,
            3 => Self::Span,
            4 => Self::Cursor,
            5 => Self::Diagnostic,
            6 => Self::StreamList,
            7 => Self::Syntax,
            8 => Self::SyntaxList,
            9 => Self::Builder,
            10 => Self::Type,
            11 => Self::Query,
            12 => Self::Def,
            13 => Self::DefList,
            14 => Self::Const,
            15 => Self::Config,
            16 => Self::HelperGroup,
            17 => Self::HelperList,
            18 => Self::HelperAttribute,
            19 => Self::MacroRef,
            20 => Self::MacroInfo,
            21 => Self::ExpandOutcome,
            22 => Self::DiagnosticList,
            23 => Self::Context,
            _ => return None,
        })
    }
}

/// Bits reserved for the slot index.
const INDEX_BITS: u32 = 32;
/// Bits reserved for the slot generation. Two tables never share slots, so a
/// 16-bit generation is enough to catch every realistic stale handle, and its
/// exhaustion is reported rather than silently wrapping.
const GENERATION_BITS: u32 = 16;
/// The largest slot index a handle can name.
pub const MAX_INDEX: u32 = u32::MAX;
/// The generation at which a slot is retired instead of reused.
pub const MAX_GENERATION: u32 = u16::MAX as u32;

/// One handle into a [`HandleTable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Handle {
    kind: HandleKind,
    index: u32,
    generation: u32,
}

impl Handle {
    /// Creates a handle. Only a table produces these, so the fields are checked
    /// where they are set.
    const fn new(kind: HandleKind, index: u32, generation: u32) -> Self {
        Self {
            kind,
            index,
            generation,
        }
    }

    /// Returns which table this handle indexes.
    pub const fn kind(self) -> HandleKind {
        self.kind
    }

    /// Returns the slot index.
    pub const fn index(self) -> u32 {
        self.index
    }

    /// Returns the slot generation.
    pub const fn generation(self) -> u32 {
        self.generation
    }

    /// Packs the handle into the word that crosses the boundary.
    pub const fn to_word(self) -> u64 {
        (self.kind.tag() << (INDEX_BITS + GENERATION_BITS))
            | ((self.generation as u64) << INDEX_BITS)
            | (self.index as u64)
    }

    /// Unpacks a word, or `None` when it names no table.
    ///
    /// An unknown tag means the macro made the number up, which the kernel
    /// reports as an invalid handle rather than reading a table with it.
    pub const fn from_word(word: u64) -> Option<Self> {
        let tag = word >> (INDEX_BITS + GENERATION_BITS);
        let Some(kind) = HandleKind::from_tag(tag) else {
            return None;
        };
        let generation = ((word >> INDEX_BITS) & (MAX_GENERATION as u64)) as u32;
        let index = (word & (MAX_INDEX as u64)) as u32;
        Some(Self::new(kind, index, generation))
    }
}

/// Why a handle could not be resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleError {
    /// The slot exists but belongs to a freed object.
    ///
    /// This is the "used after its expansion finished" case: the table was
    /// cleared, or the object was released, and the generation moved on.
    Stale,
    /// The word names no slot, or names a slot of another kind.
    ///
    /// A forged handle and a handle of the wrong kind are the same mistake from
    /// the kernel's point of view: the value was not produced by this table.
    Invalid,
}

/// One slot in a [`HandleTable`].
#[derive(Clone, Debug)]
struct Slot<T> {
    value: Option<T>,
    generation: u32,
}

/// A dense table of objects one invocation owns.
///
/// Slots are created in order and never reordered, so handle order is creation
/// order. A freed slot keeps its generation and is only reused once, which is
/// why a stale handle can never resolve to the next object.
#[derive(Clone, Debug)]
pub struct HandleTable<T> {
    kind: HandleKind,
    slots: Vec<Slot<T>>,
    /// Freed slots that can be reused, in ascending index order.
    free: Vec<u32>,
    /// Objects that were retired because their generation was exhausted.
    retired: u32,
    marker: PhantomData<T>,
}

impl<T> HandleTable<T> {
    /// Creates an empty table for one handle kind.
    pub fn new(kind: HandleKind) -> Self {
        Self {
            kind,
            slots: Vec::new(),
            free: Vec::new(),
            retired: 0,
            marker: PhantomData,
        }
    }

    /// Inserts `value` and returns its handle.
    ///
    /// A freed slot is reused first, with a fresh generation. A slot whose
    /// generation reached [`MAX_GENERATION`] is retired, so a handle from before
    /// the wrap can never resolve again.
    pub fn insert(&mut self, value: T) -> Handle {
        while let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            if slot.generation >= MAX_GENERATION {
                self.retired += 1;
                continue;
            }
            slot.value = Some(value);
            return Handle::new(self.kind, index, slot.generation);
        }
        let index =
            u32::try_from(self.slots.len()).expect("a table cannot hold more than u32 slots");
        self.slots.push(Slot {
            value: Some(value),
            generation: 0,
        });
        Handle::new(self.kind, index, 0)
    }

    /// Resolves a handle to its object.
    pub fn get(&self, handle: Handle) -> Result<&T, HandleError> {
        if handle.kind() != self.kind {
            return Err(HandleError::Invalid);
        }
        let Some(slot) = self.slots.get(handle.index() as usize) else {
            return Err(HandleError::Invalid);
        };
        if slot.generation != handle.generation() {
            return Err(HandleError::Stale);
        }
        slot.value.as_ref().ok_or(HandleError::Stale)
    }

    /// Resolves a handle, treating a freed slot as stale.
    ///
    /// A slot is freed by [`HandleTable::remove`] or by clearing the table; both
    /// bump the generation, so the same handle cannot resolve to a later object.
    pub fn get_mut(&mut self, handle: Handle) -> Result<&mut T, HandleError> {
        if handle.kind() != self.kind {
            return Err(HandleError::Invalid);
        }
        let Some(slot) = self.slots.get_mut(handle.index() as usize) else {
            return Err(HandleError::Invalid);
        };
        if slot.generation != handle.generation() {
            return Err(HandleError::Stale);
        }
        slot.value.as_mut().ok_or(HandleError::Stale)
    }

    /// Frees one slot and returns its object.
    pub fn remove(&mut self, handle: Handle) -> Result<T, HandleError> {
        if handle.kind() != self.kind {
            return Err(HandleError::Invalid);
        }
        let Some(slot) = self.slots.get_mut(handle.index() as usize) else {
            return Err(HandleError::Invalid);
        };
        if slot.generation != handle.generation() {
            return Err(HandleError::Stale);
        }
        let value = slot.value.take().ok_or(HandleError::Stale)?;
        slot.generation += 1;
        self.free.push(handle.index());
        Ok(value)
    }

    /// Frees every slot, which ends the invocation.
    ///
    /// Each slot keeps its generation, so a handle the macro kept resolves as
    /// stale rather than naming the next invocation's object.
    pub fn clear(&mut self) {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.value.take().is_some() {
                slot.generation = slot.generation.saturating_add(1);
                self.free.push(index as u32);
            }
        }
    }

    /// Returns how many objects are live.
    pub fn len(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| slot.value.is_some())
            .count()
    }

    /// Returns whether no object is live.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns how many slots exist, live or free.
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Returns how many slots were retired at generation exhaustion.
    pub fn retired(&self) -> u32 {
        self.retired
    }

    /// Iterates the live objects in slot order.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().filter_map(|slot| slot.value.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::{Handle, HandleError, HandleKind, HandleTable, MAX_GENERATION};

    fn streams() -> HandleTable<u32> {
        HandleTable::new(HandleKind::Stream)
    }

    #[test]
    fn handles_are_dense_and_order_stable() {
        let mut table = streams();
        let first = table.insert(10);
        let second = table.insert(20);
        let third = table.insert(30);
        assert_eq!((first.index(), second.index(), third.index()), (0, 1, 2));
        assert_eq!(table.iter().copied().collect::<Vec<_>>(), [10, 20, 30]);
        assert_eq!(table.get(second), Ok(&20));
        assert_eq!(table.capacity(), 3);
    }

    #[test]
    fn a_freed_handle_is_stale_and_its_slot_is_not_reused_unchanged() {
        let mut table = streams();
        let first = table.insert(10);
        let second = table.insert(20);
        assert_eq!(table.remove(first), Ok(10));
        assert_eq!(table.get(first), Err(HandleError::Stale));
        // The slot is reused, but with a generation the old handle does not have.
        let third = table.insert(30);
        assert_eq!(third.index(), first.index());
        assert_ne!(third.generation(), first.generation());
        assert_eq!(table.get(third), Ok(&30));
        assert_eq!(table.get(second), Ok(&20));
    }

    #[test]
    fn a_handle_of_another_kind_is_invalid() {
        let mut streams = streams();
        let mut spans = HandleTable::new(HandleKind::Span);
        let stream = streams.insert(1);
        let span = spans.insert(2);
        assert_eq!(spans.get(stream), Err(HandleError::Invalid));
        assert_eq!(streams.get(span), Err(HandleError::Invalid));
    }

    #[test]
    fn clearing_the_table_makes_every_handle_stale() {
        let mut table = streams();
        let handle = table.insert(10);
        table.clear();
        assert!(table.is_empty());
        assert_eq!(table.get(handle), Err(HandleError::Stale));
        // The next invocation gets the same slot with a new generation.
        let next = table.insert(11);
        assert_eq!(next.index(), handle.index());
        assert_eq!(table.get(handle), Err(HandleError::Stale));
        assert_eq!(table.get(next), Ok(&11));
    }

    #[test]
    fn a_forged_word_names_no_handle() {
        assert_eq!(Handle::from_word(0), None);
        assert_eq!(Handle::from_word(u64::MAX), None);
        let table = streams();
        let handle = Handle::from_word(1 << 48).expect("stream tag");
        assert_eq!(table.get(handle), Err(HandleError::Invalid));
        assert_eq!(Handle::from_word(handle.to_word()), Some(handle));
    }

    #[test]
    fn a_generation_wrap_retires_the_slot() {
        let mut table = streams();
        table.insert(1);
        table.slots[0].generation = MAX_GENERATION;
        let handle = Handle::new(HandleKind::Stream, 0, MAX_GENERATION);
        assert_eq!(table.remove(handle), Ok(1));
        let next = table.insert(2);
        assert_eq!(next.index(), 1, "the exhausted slot is not reused");
        assert_eq!(table.retired(), 1);
        assert_eq!(table.get(handle), Err(HandleError::Stale));
    }
}

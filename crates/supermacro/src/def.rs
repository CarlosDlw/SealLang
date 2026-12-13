//! Compiled macro definitions.
//!
//! A `@supermacro` function is a declaration whose body is compiled at build
//! time, between the header phase and the rest of lowering. The result is a
//! [`MacroDef`]: the lowered body, the mode and form it serves, the authority its
//! declaration grants, the API version it was written against, and a fingerprint
//! over all of it.
//!
//! The definition is not part of the program. It has no address, no call at run
//! time, and no value: a body that refers to a macro as a value is rejected where
//! the reference is written. What a definition has is an identity the compiler
//! hands back to the front end ([`MacroDefId`]) and a place in one unit's
//! [`MacroTable`].
//!
//! Everything here is pure data. Compiling a definition needs the type checker
//! and MIR lowering, which live above this crate; this crate only owns what a
//! compiled definition *is*, so the front end can stay free of the value model.

use std::sync::Arc;

use seal_hash::Fingerprint;
use seal_mir::Body;

use crate::BudgetLimits;

use crate::Capability;

/// The opaque identity of one compiled definition inside its unit.
///
/// The front end hands the id out when it asks for a definition to be compiled
/// and keeps it in the definition table, so a call site can name the definition
/// it expands without the front end knowing what a macro definition contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MacroDefId(u32);

impl MacroDefId {
    /// Builds the id of the definition at `index` in its unit.
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    /// Returns the index the id was built from.
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// The invocation surface a definition serves.
///
/// A form is a property of the definition, not of the namespace: two macros with
/// the same name are a duplicate whatever their forms, and a call through the
/// wrong form is rejected at the invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Form {
    /// `name!(...)` in expression, statement, type, or pattern position.
    Bang,
    /// `@name(...)` on a declaration.
    Attribute,
    /// `@derive(Name)` on a struct, union, or enum.
    Derive,
}

impl Form {
    /// Returns the spelling a diagnostic uses.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bang => "bang",
            Self::Attribute => "attribute",
            Self::Derive => "derive",
        }
    }

    /// Returns whether the form annotates an item.
    pub const fn is_item(self) -> bool {
        matches!(self, Self::Attribute | Self::Derive)
    }

    /// Returns the stable tag the boundary carries.
    pub const fn tag(self) -> u64 {
        match self {
            Self::Bang => 0,
            Self::Attribute => 1,
            Self::Derive => 2,
        }
    }

    /// Returns the form with this tag, or `None` for a forged tag.
    pub const fn from_tag(tag: u64) -> Option<Self> {
        Some(match tag {
            0 => Self::Bang,
            1 => Self::Attribute,
            2 => Self::Derive,
            _ => return None,
        })
    }
}

/// The grammar a definition produces, read from its `Outcome<M>` return type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    /// An expression.
    Expr,
    /// An item.
    Item,
    /// A statement.
    Stmt,
    /// A type.
    Ty,
    /// A pattern.
    Pat,
    /// The item list an attribute or derive form replaces or appends.
    Items,
    /// Raw tokens whose grammar is the position of the call.
    Tokens,
}

/// The syntactic position a bang invocation occupies.
///
/// The parser knows where the call stood, and the definition declares what it
/// produces; the two are compared before the macro runs, so a misplaced call
/// costs a diagnostic instead of an execution. The type is the engine's own
/// vocabulary: the front end has its own equivalent, because it names no type
/// from this crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Position {
    /// An expression.
    Expr,
    /// A type.
    Ty,
    /// A pattern.
    Pat,
    /// A statement in a block.
    Stmt,
    /// An item of a module.
    Item,
}

impl Position {
    /// Returns the position as a diagnostic names it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Expr => "an expression",
            Self::Ty => "a type",
            Self::Pat => "a pattern",
            Self::Stmt => "a statement",
            Self::Item => "an item",
        }
    }
}

impl Mode {
    /// Returns the name written inside `Outcome<...>`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Expr => "Expr",
            Self::Item => "Item",
            Self::Stmt => "Stmt",
            Self::Ty => "Ty",
            Self::Pat => "Pat",
            Self::Items => "Items",
            Self::Tokens => "Tokens",
        }
    }

    /// Returns whether a call in `position` may produce this mode.
    ///
    /// The pairing is one-to-one for the value positions and folds the two
    /// item-shaped modes into the item position: a bang macro declared
    /// `Outcome<Items>` appends declarations, and one declared `Outcome<Item>`
    /// produces a single declaration.
    pub const fn accepts(self, position: Position) -> bool {
        matches!(
            (self, position),
            (Self::Expr, Position::Expr)
                | (Self::Ty, Position::Ty)
                | (Self::Pat, Position::Pat)
                | (Self::Stmt, Position::Stmt)
                | (Self::Item, Position::Item)
                | (Self::Items, Position::Item)
                | (Self::Tokens, _)
        )
    }

    /// Returns the stable tag the boundary carries.
    pub const fn tag(self) -> u64 {
        match self {
            Self::Expr => 0,
            Self::Item => 1,
            Self::Stmt => 2,
            Self::Ty => 3,
            Self::Pat => 4,
            Self::Items => 5,
            Self::Tokens => 6,
        }
    }

    /// Returns the mode with this tag, or `None` for a forged tag.
    pub const fn from_tag(tag: u64) -> Option<Self> {
        Some(match tag {
            0 => Self::Expr,
            1 => Self::Item,
            2 => Self::Stmt,
            3 => Self::Ty,
            4 => Self::Pat,
            5 => Self::Items,
            6 => Self::Tokens,
            _ => return None,
        })
    }

    /// Returns the mode a spelled name names.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Expr" => Some(Self::Expr),
            "Item" => Some(Self::Item),
            "Stmt" => Some(Self::Stmt),
            "Ty" => Some(Self::Ty),
            "Pat" => Some(Self::Pat),
            "Items" => Some(Self::Items),
            "Tokens" => Some(Self::Tokens),
            _ => None,
        }
    }

    /// Returns whether the mode is produced by an item-shaped form.
    pub const fn is_items(self) -> bool {
        matches!(self, Self::Items)
    }
}

/// One compiled `@supermacro` definition.
#[derive(Clone, Debug)]
pub struct MacroDef {
    /// The declaration's name, as the diagnostic spells it.
    pub name: String,
    /// The invocation surface the declaration selects.
    pub form: Form,
    /// The grammar the definition produces.
    pub mode: Mode,
    /// The authority the declaration grants, deduplicated and in declaration
    /// order.
    pub capabilities: Vec<Capability>,
    /// The API version the definition was written against.
    pub api: u32,
    /// The limits the declaration asks for.
    ///
    /// They are already clamped to the language ceiling when the definition
    /// compiles; the invoking package may still cap them lower.
    pub limits: BudgetLimits,
    /// The definition's semantic identity: two compilations with equal
    /// fingerprints produced the same macro.
    pub fingerprint: Fingerprint,
    /// The macro's body, type-checked and lowered to MIR.
    ///
    /// The body is shared with the interpreter's table, which appends it rather
    /// than copying it: a definition compiled after the table was built hands over
    /// the allocation it already owns.
    pub body: Arc<Body>,
    /// Whether a run of this definition can leave the lowering pass.
    ///
    /// The unit calls no operation that needs the live pass — no `query.*`, no
    /// `expand.*`, no `context.*` — so a run reads only the bodies, definitions
    /// and types it was handed, and a batch of such runs may share a frozen view
    /// of the program on another thread (design D13). A definition that asks the
    /// front end anything is false, and its runs stay on the pass's own thread.
    pub parallel_safe: bool,
}

impl MacroDef {
    /// Returns whether the declaration grants `capability`.
    ///
    /// Always-on capabilities are granted without being written, which is what
    /// keeps a definition from having to list the authority every macro needs.
    pub fn grants(&self, capability: Capability) -> bool {
        Capability::ALWAYS.contains(&capability) || self.capabilities.contains(&capability)
    }
}

/// The definitions one unit compiled.
///
/// The table is append-only inside a compilation and keyed by [`MacroDefId`], so
/// the front end's handles and the driver's values never have to agree on an
/// ordering. A definition whose compilation failed has no entry: the call that
/// expands it reports the definition's own diagnostic instead of repeating it.
#[derive(Clone, Debug, Default)]
pub struct MacroTable {
    entries: Vec<(MacroDefId, MacroDef)>,
}

impl MacroTable {
    /// Creates an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a compiled definition.
    ///
    /// Inserting the same id twice replaces the previous value, which is what a
    /// recompilation of one definition does.
    pub fn insert(&mut self, id: MacroDefId, definition: MacroDef) {
        match self.entries.binary_search_by_key(&id, |(entry, _)| *entry) {
            Ok(index) => self.entries[index] = (id, definition),
            Err(index) => self.entries.insert(index, (id, definition)),
        }
    }

    /// Returns the definition `id` names.
    pub fn get(&self, id: MacroDefId) -> Option<&MacroDef> {
        self.entries
            .binary_search_by_key(&id, |(entry, _)| *entry)
            .ok()
            .map(|index| &self.entries[index].1)
    }

    /// Returns every compiled definition in id order.
    pub fn iter(&self) -> impl Iterator<Item = (MacroDefId, &MacroDef)> + '_ {
        self.entries
            .iter()
            .map(|(id, definition)| (*id, definition))
    }

    /// Returns how many definitions the table holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether no definition compiled.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

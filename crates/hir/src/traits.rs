//! Trait implementations and method lookup.
//!
//! An `impl Trait for Type` block binds one concrete function per trait method,
//! so a call through a value of that type lowers to a direct call. Object-safe
//! traits can also be used behind `dyn`, where dispatch is dynamic. A type may
//! implement several traits as long as no static call or trait-object method
//! becomes ambiguous.

use seal_def::DefId;
use seal_hash::FxHashMap;
use seal_symbol::Symbol;
use seal_ty::{TraitRef, TyId};

/// The outcome of looking up a trait method for one nominal type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TraitMethodLookup {
    /// No trait implemented by the type declares the name.
    Missing,
    /// Exactly one trait implemented by the type declares the name.
    Found {
        /// The trait declaration that requires the method.
        trait_def: DefId,
        /// The implemented trait reference, in template form.
        trait_ref: TraitRef,
        /// The function that implements the method for the type.
        function: DefId,
    },
    /// The implementation omits the name and the trait supplies a default body.
    Default {
        /// The implemented trait reference, in template form.
        trait_ref: TraitRef,
        /// The trait function declaration carrying the default body.
        function: DefId,
    },
    /// Several implemented traits declare the name, so the call is ambiguous.
    ///
    /// The trait definitions are listed in implementation order so the caller
    /// can report the same set every run.
    Ambiguous(Vec<DefId>),
}

/// The outcome of looking up a trait constant for one nominal type.
///
/// The four outcomes match [`TraitMethodLookup`]: a constant and an associated
/// function live in the same value namespace, so the same type may be ambiguous
/// for one and unique for the other, and both lookups must agree on which trait
/// supplies the definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TraitConstLookup {
    /// No trait implemented by the type declares the name.
    Missing,
    /// Exactly one trait implemented by the type declares the name and the
    /// implementation defines it.
    Found {
        /// The trait declaration that declares the constant.
        trait_def: DefId,
        /// The implemented trait reference, in template form.
        trait_ref: TraitRef,
        /// The constant the implementation defines.
        constant: DefId,
    },
    /// The implementation omits the name and the trait supplies a default value.
    Default {
        /// The implemented trait reference, in template form.
        trait_ref: TraitRef,
        /// The trait constant declaration carrying the default value.
        constant: DefId,
    },
    /// Several implemented traits declare the name, so the read is ambiguous.
    ///
    /// The trait definitions are listed in implementation order so the caller
    /// can report the same set every run.
    Ambiguous(Vec<DefId>),
}

impl TraitConstLookup {
    /// Returns the trait the constant belongs to, when exactly one declares it.
    ///
    /// An ambiguous lookup has no single owner, which is what the caller
    /// reports.
    pub fn trait_def(&self) -> Option<DefId> {
        match self {
            Self::Found { trait_def, .. } => Some(*trait_def),
            Self::Default { trait_ref, .. } => Some(trait_ref.trait_def),
            Self::Missing | Self::Ambiguous(_) => None,
        }
    }
}

/// Every trait implementation in one file, in declaration order.
#[derive(Clone, Debug, Default)]
pub(crate) struct TraitImpls {
    entries: Vec<TraitImpl>,
}

/// What an implementation block implements.
///
/// The owner decides which reads can reach the block: a nominal type is compared
/// by identity, a primitive by its canonical type, and a blanket implementation
/// applies to every type its parameter unifies with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImplOwner {
    /// A declared struct, union, or enum.
    Type(DefId),
    /// A built-in primitive type, named by its canonical type.
    Primitive(TyId),
    /// A bare parameter: `impl<T> Trait for T`.
    Blanket,
}

/// One `impl Trait for Type` block.
#[derive(Clone, Debug)]
struct TraitImpl {
    trait_ref: TraitRef,
    owner: ImplOwner,
    functions: FxHashMap<Symbol, DefId>,
    constants: FxHashMap<Symbol, DefId>,
}

impl TraitImpls {
    /// Records an implementation.
    ///
    /// The caller rules out a duplicate first. Several impls may exist for one
    /// nominal type with disjoint arguments, so entries are kept in order and
    /// every one is consulted by [`TraitImpls::lookup`].
    pub(crate) fn insert(
        &mut self,
        trait_ref: TraitRef,
        owner: ImplOwner,
        functions: FxHashMap<Symbol, DefId>,
        constants: FxHashMap<Symbol, DefId>,
    ) {
        self.entries.push(TraitImpl {
            trait_ref,
            owner,
            functions,
            constants,
        });
    }

    /// Returns the entries that can implement a member of `type_def`.
    ///
    /// A concrete entry is more specific than a blanket one, so every concrete
    /// entry comes first; the blanket entries follow in declaration order. Both
    /// kinds are returned, because resolving which one applies is the caller's
    /// job: it needs the type arguments to unify the implementation's self type.
    fn matching(&self, owner: ImplOwner) -> impl Iterator<Item = &TraitImpl> {
        let concrete = self
            .entries
            .iter()
            .filter(move |entry| entry.owner == owner);
        let blanket = self
            .entries
            .iter()
            .filter(move |entry| entry.owner == ImplOwner::Blanket && owner != ImplOwner::Blanket);
        concrete.chain(blanket)
    }

    /// Counts the implementations of `trait_def` that may apply to `owner`.
    ///
    /// Several implementations for one type can carry different trait
    /// arguments, so the caller may need to keep an associated function call
    /// symbolic until the argument types select one of them.
    pub(crate) fn impl_count(&self, owner: ImplOwner, trait_def: DefId) -> usize {
        self.matching(owner)
            .filter(|entry| entry.trait_ref.trait_def == trait_def)
            .count()
    }

    /// Returns the function implementing `name` for `type_def`.
    ///
    /// `default` receives an implemented trait reference and returns the trait
    /// declaration carrying a default body for `name`, when one exists. The
    /// callback keeps the registry independent from the trait definition table.
    pub(crate) fn lookup(
        &self,
        type_def: DefId,
        name: Symbol,
        default: impl Fn(TraitRef, Symbol) -> Option<DefId>,
    ) -> TraitMethodLookup {
        let mut matches = self
            .matching(ImplOwner::Type(type_def))
            .filter_map(|entry| {
                if let Some(function) = entry.functions.get(&name).copied() {
                    return Some((entry.trait_ref, function, false));
                }
                default(entry.trait_ref, name).map(|function| (entry.trait_ref, function, true))
            });
        let Some((trait_ref, function, is_default)) = matches.next() else {
            return TraitMethodLookup::Missing;
        };
        // One trait may match through more than one implementation (a concrete
        // one and a blanket one), so the declarations are deduplicated: the
        // ambiguity is about how many traits declare the name.
        let mut traits = vec![trait_ref.trait_def];
        for (trait_ref, _, _) in matches {
            if !traits.contains(&trait_ref.trait_def) {
                traits.push(trait_ref.trait_def);
            }
        }
        if traits.len() != 1 {
            return TraitMethodLookup::Ambiguous(traits);
        }
        if is_default {
            TraitMethodLookup::Default {
                trait_ref,
                function,
            }
        } else {
            TraitMethodLookup::Found {
                trait_def: trait_ref.trait_def,
                trait_ref,
                function,
            }
        }
    }

    /// Returns the constant `name` for `type_def`.
    ///
    /// `default` receives an implemented trait reference and returns the trait
    /// declaration carrying a default value for `name`, when one exists. The
    /// callback keeps the registry independent from the trait definition table,
    /// exactly as [`TraitImpls::lookup`] does for methods.
    pub(crate) fn lookup_const(
        &self,
        type_def: DefId,
        name: Symbol,
        default: impl Fn(TraitRef, Symbol) -> Option<DefId>,
    ) -> TraitConstLookup {
        self.lookup_const_of(ImplOwner::Type(type_def), name, default)
    }

    /// Returns the constant `name` for the primitive type `primitive`.
    ///
    /// A primitive owns no declaration, so the implemented type is the interned
    /// primitive type itself; the search otherwise matches
    /// [`TraitImpls::lookup_const`], including blanket implementations.
    pub(crate) fn lookup_const_primitive(
        &self,
        primitive: TyId,
        name: Symbol,
        default: impl Fn(TraitRef, Symbol) -> Option<DefId>,
    ) -> TraitConstLookup {
        self.lookup_const_of(ImplOwner::Primitive(primitive), name, default)
    }

    /// Returns the constant `name` for the implemented type `owner`.
    fn lookup_const_of(
        &self,
        owner: ImplOwner,
        name: Symbol,
        default: impl Fn(TraitRef, Symbol) -> Option<DefId>,
    ) -> TraitConstLookup {
        let mut matches = self.matching(owner).filter_map(|entry| {
            if let Some(constant) = entry.constants.get(&name).copied() {
                return Some((entry.trait_ref, constant, false));
            }
            default(entry.trait_ref, name).map(|constant| (entry.trait_ref, constant, true))
        });
        let Some((trait_ref, constant, is_default)) = matches.next() else {
            return TraitConstLookup::Missing;
        };
        // One trait may match through more than one implementation (a concrete
        // one and a blanket one), so the declarations are deduplicated: the
        // ambiguity is about how many traits declare the name.
        let mut traits = vec![trait_ref.trait_def];
        for (trait_ref, _, _) in matches {
            if !traits.contains(&trait_ref.trait_def) {
                traits.push(trait_ref.trait_def);
            }
        }
        if traits.len() != 1 {
            return TraitConstLookup::Ambiguous(traits);
        }
        if is_default {
            TraitConstLookup::Default {
                trait_ref,
                constant,
            }
        } else {
            TraitConstLookup::Found {
                trait_def: trait_ref.trait_def,
                trait_ref,
                constant,
            }
        }
    }
}

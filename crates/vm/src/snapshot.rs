//! A frozen copy of the program a batch of runs may read off the pass.
//!
//! The lowering pass owns tables behind `RefCell` and `Cell`, so a worker thread
//! cannot borrow them. A snapshot is the other half of that contract: the same
//! answers, owned by the worker, so [`crate::Env`] can be implemented over tables
//! that are `Send` and never change while the batch runs.
//!
//! The copy is exact, not partial. The type context, its arena, and the
//! declaration tables are cloned as they are, so an id means the same type or
//! definition in every worker that holds a copy, and a run cannot meet a body or
//! a type its snapshot lacks. The cost is one clone per worker per batch — the
//! tables of the package — instead of a `Missing*` answer at every read, which is
//! the trade this design takes (decision D50).
//!
//! Two things are deliberately shared: the bodies (an `Arc` each, so a batch of
//! two hundred invocations of one definition holds one copy of every body) and
//! the interner, whose locks make a symbol interned on a worker readable on the
//! pass.

use std::collections::HashMap;
use std::sync::Arc;

use seal_def::{DefId, Definitions};
use seal_hir::{ExternFunction, Hir, HostFunction};
use seal_mir::{Body, Mir};
use seal_symbol::{Interner, Symbol};
use seal_ty::{AdtId, TraitDef, TyCtxt, VariantIdx};

use crate::env::{DefinitionFacts, Env};

/// The program, frozen for a batch of runs.
///
/// The view is shared by value: a worker owns its copy, and the tables are plain
/// data, so two copies of one snapshot answer every question identically.
#[derive(Clone)]
pub struct Snapshot {
    /// The type context, copied whole.
    ty: TyCtxt,
    /// The declaration table, copied whole.
    definitions: Definitions,
    /// Every body the batch may call, shared with the table it came from.
    bodies: HashMap<DefId, Arc<Body>>,
    /// The host operations the program declares.
    hosts: HashMap<DefId, HostFunction>,
    /// The external declarations the program names.
    externs: HashMap<DefId, ExternFunction>,
    /// The aggregate each variant name belongs to.
    variants: HashMap<(DefId, Symbol), VariantIdx>,
    /// The closure that owns each aggregate, when one does.
    closures: HashMap<AdtId, DefId>,
    /// The interner every run in the batch and the front end share.
    interner: Arc<Interner>,
}

impl Snapshot {
    /// Freezes one package's program.
    ///
    /// `mir` may be the whole package's table or the unit's own; the snapshot
    /// holds every body it names, so a caller that passes the package's table
    /// makes every reachable body available to the batch.
    pub fn new(hir: &Hir, mir: &Mir, interner: Arc<Interner>) -> Self {
        let bodies = mir
            .bodies()
            .iter()
            .map(|body| (body.owner, Arc::clone(body)))
            .collect();
        let mut snapshot = Self::of_tables(hir, interner);
        snapshot.bodies = bodies;
        snapshot
    }

    /// Returns a frozen view of the tables, with no unit body.
    ///
    /// A macro definition's body belongs to the definition, not to the unit, so a
    /// run that only executes definitions reads the tables and the hosts and never
    /// asks for a unit body.
    pub fn of_tables(hir: &Hir, interner: Arc<Interner>) -> Self {
        Self {
            ty: hir.ty_ctxt().clone(),
            definitions: hir.definitions().clone(),
            bodies: HashMap::new(),
            hosts: hir
                .host_function_table()
                .iter()
                .map(|(def, host)| (*def, host.clone()))
                .collect(),
            externs: hir
                .extern_function_table()
                .iter()
                .map(|(def, declaration)| (*def, declaration.clone()))
                .collect(),
            variants: hir
                .variant_table()
                .iter()
                .map(|(key, variant)| (*key, *variant))
                .collect(),
            closures: hir
                .closure_adt_table()
                .iter()
                .map(|(adt, def)| (*adt, *def))
                .collect(),
            interner,
        }
    }

    /// Returns the number of bodies the snapshot holds.
    pub fn body_count(&self) -> usize {
        self.bodies.len()
    }
}

impl Env for Snapshot {
    fn ty(&self) -> &TyCtxt {
        &self.ty
    }

    fn interner(&self) -> &Interner {
        &self.interner
    }

    fn body_of(&self, def: DefId) -> Option<&Body> {
        self.bodies.get(&def).map(AsRef::as_ref)
    }

    fn definition(&self, def: DefId) -> DefinitionFacts {
        let data = self.definitions.get(def);
        DefinitionFacts {
            span: data.span,
            name: data.name,
            parent: data.parent,
        }
    }

    fn host_function(&self, def: DefId) -> Option<&HostFunction> {
        self.hosts.get(&def)
    }

    fn extern_function(&self, def: DefId) -> Option<&ExternFunction> {
        self.externs.get(&def)
    }

    fn closure_for_adt(&self, adt: AdtId) -> Option<DefId> {
        self.closures.get(&adt).copied()
    }

    fn trait_definition(&self, trait_def: DefId) -> Option<TraitDef> {
        self.ty.trait_def(trait_def)
    }

    fn definitions(&self) -> &Definitions {
        &self.definitions
    }

    fn variant(&self, def: DefId, name: Symbol) -> Option<VariantIdx> {
        self.variants.get(&(def, name)).copied()
    }
}

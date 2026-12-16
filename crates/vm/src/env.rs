//! The program a run reads.
//!
//! A run needs four things from the compiler: the types of the program, the
//! bodies it may call, the definitions those bodies name, and the names of the
//! strings they carry. The live front end has them in pieces — the type context,
//! the MIR table, the HIR tables, the interner — and a run that leaves the
//! lowering pass has them frozen into one `Snapshot` instead.
//!
//! [`Env`] is that read interface. Both implementations answer the same
//! questions from the same data, so the machine cannot tell which one it has,
//! and a definition that runs on a worker runs exactly as it does on the pass.

use seal_def::{DefId, Definitions};
use seal_hir::{ExternFunction, Hir, HostFunction};
use seal_mir::{Body, Mir};
use seal_span::Span;
use seal_symbol::{Interner, Symbol};
use seal_ty::{AdtId, GenericArg, TraitDef, TraitImplDef, TraitRef, TyCtxt, TypeView, VariantIdx};

/// What a run can say about a definition without the table that holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefinitionFacts {
    /// Where the declaration was written.
    pub span: Span,
    /// Its declared name.
    pub name: Symbol,
    /// The trait or aggregate that declares it, when it is an item of one.
    pub parent: Option<DefId>,
}

/// The read interface a run has on the program.
///
/// Every method answers what the interpreter asks of the compiler while it runs:
/// the type of a value, the body of a callee, the declaration behind a name. A
/// type that the program cannot have built and a body the program cannot call
/// are the two answers a frozen view may refuse, and the machine reports them as
/// a fault instead of inventing one.
pub trait Env {
    /// The type questions the program answers.
    ///
    /// The interface is a view, not a context: a frozen program answers from a
    /// context it owns behind a lock, so one frozen program can serve every
    /// worker at once, and the live pass answers from its own context without a
    /// lock at all.
    fn types(&self) -> &dyn TypeView;

    /// Runs `ask` on the type context itself.
    ///
    /// Text formatting asks dozens of type questions about nested kinds and
    /// names, which the view does not carry. A frozen program holds its context
    /// behind a lock, so the work happens inside one borrow of it. The callback
    /// takes no return value because an object-safe method cannot be generic:
    /// what it produces, it leaves in the caller's own capture.
    fn with_types(&self, ask: &mut dyn FnMut(&TyCtxt));

    /// The table that resolves the strings the program carries.
    ///
    /// Interning is shared state even in a frozen view: a macro that emits a new
    /// identifier makes a symbol the caller must be able to read, so the table is
    /// the same one the front end uses.
    fn interner(&self) -> &Interner;

    /// Returns the body of `def`, when the program has one.
    fn body_of(&self, def: DefId) -> Option<&Body>;

    /// Returns what the program says about `def`.
    ///
    /// # Panics
    ///
    /// Panics if `def` did not come from this program. An id from another
    /// compilation is a programming error, exactly as it is for the table the
    /// live view reads.
    fn definition(&self, def: DefId) -> DefinitionFacts;

    /// Returns the host operation `def` declares, when it declares one.
    fn host_function(&self, def: DefId) -> Option<&HostFunction>;

    /// Returns the external declaration `def` names, when it names one.
    fn extern_function(&self, def: DefId) -> Option<&ExternFunction>;

    /// Returns the closure that owns the aggregate `adt`, when one does.
    fn closure_for_adt(&self, adt: AdtId) -> Option<DefId>;

    /// Returns the trait declaration `trait_def` names.
    fn trait_definition(&self, trait_def: DefId) -> Option<TraitDef>;

    /// Returns the table of declared items.
    fn definitions(&self) -> &Definitions;

    /// Returns the index of the variant `name` in the aggregate `def`, when the
    /// aggregate declares one under that name.
    fn variant(&self, def: DefId, name: Symbol) -> Option<VariantIdx>;

    /// Returns the definition of the trait `trait_def`'s method `name`.
    ///
    /// A call through a vtable that the implementation inherits runs the trait's
    /// own body, so this is how the machine finds it.
    fn trait_method(&self, trait_def: DefId, name: Symbol) -> Option<DefId> {
        let definition = self.trait_definition(trait_def)?;
        Some(definition.method(name)?.def)
    }

    /// Selects the unique implementation whose header unifies with `trait_ref`.
    fn select_trait_impl(&self, trait_ref: TraitRef) -> Option<(TraitImplDef, Vec<GenericArg>)> {
        self.types().select_trait_impl(trait_ref)
    }
}

/// The live front end, as a run reads it.
///
/// The three references are the pieces a lowering pass owns while it runs: the
/// HIR tables, the MIR bodies it lowered, and the interner. Nothing is copied,
/// so a run inside the pass sees every body and type the pass has produced so
/// far, including the ones it produced for this very run.
pub struct Program<'a> {
    hir: &'a Hir,
    mir: &'a Mir,
    interner: &'a Interner,
}

impl<'a> Program<'a> {
    /// Creates a view over one lowering's tables.
    pub fn new(hir: &'a Hir, mir: &'a Mir, interner: &'a Interner) -> Self {
        Self { hir, mir, interner }
    }

    /// Returns the definition table.
    pub fn definitions(&self) -> &Definitions {
        self.hir.definitions()
    }
}

impl Env for Program<'_> {
    fn types(&self) -> &dyn TypeView {
        self.hir.ty_ctxt()
    }

    fn with_types(&self, ask: &mut dyn FnMut(&TyCtxt)) {
        ask(self.hir.ty_ctxt());
    }

    fn interner(&self) -> &Interner {
        self.interner
    }

    fn body_of(&self, def: DefId) -> Option<&Body> {
        self.mir.body_of(def)
    }

    fn definition(&self, def: DefId) -> DefinitionFacts {
        let data = self.hir.definitions().get(def);
        DefinitionFacts {
            span: data.span,
            name: data.name,
            parent: data.parent,
        }
    }

    fn host_function(&self, def: DefId) -> Option<&HostFunction> {
        self.hir.host_function(def)
    }

    fn extern_function(&self, def: DefId) -> Option<&ExternFunction> {
        self.hir.extern_function(def)
    }

    fn closure_for_adt(&self, adt: AdtId) -> Option<DefId> {
        self.hir.closure_for_adt(adt)
    }

    fn trait_definition(&self, trait_def: DefId) -> Option<TraitDef> {
        self.hir.trait_definition(trait_def)
    }

    fn definitions(&self) -> &Definitions {
        self.hir.definitions()
    }

    fn variant(&self, def: DefId, name: Symbol) -> Option<VariantIdx> {
        self.hir.variant(def, name)
    }
}

/// A reference to a view is a view.
///
/// The machine holds one read interface for both the live front end and a frozen
/// snapshot; this delegation is what lets a caller pass either by reference
/// without a wrapper type of its own.
impl<T: Env + ?Sized> Env for &T {
    fn types(&self) -> &dyn TypeView {
        (**self).types()
    }

    fn with_types(&self, ask: &mut dyn FnMut(&TyCtxt)) {
        (**self).with_types(ask);
    }

    fn interner(&self) -> &Interner {
        (**self).interner()
    }

    fn body_of(&self, def: DefId) -> Option<&Body> {
        (**self).body_of(def)
    }

    fn definition(&self, def: DefId) -> DefinitionFacts {
        (**self).definition(def)
    }

    fn host_function(&self, def: DefId) -> Option<&HostFunction> {
        (**self).host_function(def)
    }

    fn extern_function(&self, def: DefId) -> Option<&ExternFunction> {
        (**self).extern_function(def)
    }

    fn closure_for_adt(&self, adt: AdtId) -> Option<DefId> {
        (**self).closure_for_adt(adt)
    }

    fn trait_definition(&self, trait_def: DefId) -> Option<TraitDef> {
        (**self).trait_definition(trait_def)
    }

    fn definitions(&self) -> &Definitions {
        (**self).definitions()
    }

    fn variant(&self, def: DefId, name: Symbol) -> Option<VariantIdx> {
        (**self).variant(def, name)
    }
}

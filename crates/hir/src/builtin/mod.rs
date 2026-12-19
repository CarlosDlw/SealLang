//! Compiler-provided declarations installed into every HIR.
//!
//! The language reserves a handful of names for behavior the compiler itself
//! relies on: the operator and propagation protocols, `ControlFlow`, `Drop`,
//! and the `Copy` marker. Installing them before user items are collected
//! means ordinary lookup, implementation validation, method dispatch, and
//! object safety treat them like any other declaration, without a prelude or a
//! second type system.

pub(crate) mod coerce_unsized;
pub(crate) mod control_flow;
pub(crate) mod copy;
pub(crate) mod drop;
pub(crate) mod fn_traits;
pub(crate) mod functions;
pub(crate) mod iterator;
pub(crate) mod protocols;
pub(crate) mod try_protocol;
pub(crate) mod wrappers;

use seal_def::{DefData, DefId, DefKind, Visibility};
use seal_span::Span;
use seal_symbol::{Interner, Symbol};
use seal_ty::{
    AssocTypeDef, Bound, GenericParamDef, GenericSignature, Generics, TraitDef, TraitMethodDef,
    TraitMethodReceiver, TraitRef, TyId,
};

use crate::Hir;

/// The stable definition IDs of every compiler-provided trait.
#[derive(Clone, Debug)]
pub(crate) struct BuiltinTraits {
    /// The iteration, indexing, and propagation protocols.
    pub(crate) protocols: protocols::ProtocolDefs,
    /// The `ControlFlow` enum used by the propagation protocol.
    pub(crate) control_flow: control_flow::ControlFlowDefs,
    /// The `Drop` trait.
    pub(crate) drop: drop::DropDefs,
    /// The `Copy` marker trait.
    pub(crate) copy: copy::CopyDefs,
    /// The `CoerceUnsized` owning-pointer marker trait.
    pub(crate) coerce_unsized: coerce_unsized::CoerceUnsizedDefs,
    /// The function traits.
    pub(crate) fn_traits: fn_traits::FnTraits,
    /// The built-in opaque `c_void` type.
    pub(crate) c_void: DefId,
    /// Compiler-owned iterator default bodies that the body phase installs.
    ///
    /// The header phase declares the methods and queues their bodies here.
    /// Emptying this list in the body phase keeps the header free of bodies
    /// while still giving the macro host and type checker the same defaults.
    pub(crate) pending_iterator_bodies: Vec<iterator::PendingBody>,
}

/// Installs every compiler-provided trait into an empty HIR.
pub(crate) fn install(hir: &mut Hir, interner: &Interner) -> BuiltinTraits {
    let fn_traits = fn_traits::install(hir, interner);
    let (protocols, control_flow, pending_iterator_bodies) =
        protocols::install(hir, interner, &fn_traits);
    let drop = drop::install(hir, interner);
    let copy = copy::install(hir, interner);
    let coerce_unsized = coerce_unsized::install(hir, interner);
    let c_void = install_c_void(hir, interner);
    BuiltinTraits {
        protocols,
        control_flow,
        drop,
        copy,
        coerce_unsized,
        fn_traits,
        c_void,
        pending_iterator_bodies,
    }
}

/// Builds the compiler-owned iterator default bodies queued by the header phase.
///
/// No-op once the queue is empty, so the body phase can call it on every path.
pub(crate) fn install_pending_bodies(hir: &mut Hir, interner: &Interner) {
    let pending = std::mem::take(&mut hir.builtin_traits_mut().pending_iterator_bodies);
    iterator::install_pending_bodies(hir, interner, pending);
}

/// Appends iterator default bodies queued after the core `Option` is known.
pub(crate) fn extend_pending_iterator_bodies(hir: &mut Hir, pending: Vec<iterator::PendingBody>) {
    hir.builtin_traits_mut()
        .pending_iterator_bodies
        .extend(pending);
}

/// Installs the built-in `c_void` opaque type.
///
/// C uses `void` as the pointee of an untyped pointer. The type has no size and
/// only appears behind a raw pointer, exactly like a user `extern type`.
fn install_c_void(hir: &mut Hir, interner: &Interner) -> DefId {
    let name = interner.intern("c_void");
    hir.define(public(DefData::new(
        DefKind::OpaqueType,
        name,
        Span::default(),
        Span::default(),
        None,
        false,
    )))
}

/// Makes a compiler-provided declaration visible wherever it is in scope.
///
/// Built-ins live in the compiler's root package rather than a source module,
/// so a private visibility would restrict them to that synthetic module. They
/// are part of the language contract and every package may name them.
pub(super) fn public(mut data: DefData) -> DefData {
    data.visibility = Visibility::Public;
    data
}

/// Creates a reserved trait, its implicit `Self`, and its declared parameters.
pub(super) fn create_trait(
    hir: &mut Hir,
    interner: &Interner,
    trait_name: &str,
    arguments: &[&str],
) -> (DefId, Generics) {
    let name = interner.intern(trait_name);
    let trait_def = hir.define(public(DefData::new(
        DefKind::Trait,
        name,
        Span::default(),
        Span::default(),
        None,
        false,
    )));

    let mut params = Vec::with_capacity(arguments.len() + 1);
    params.push(define_param(hir, trait_def, interner.intern("Self"), 0).as_self());
    for (index, argument) in arguments.iter().enumerate() {
        params.push(define_param(
            hir,
            trait_def,
            interner.intern(argument),
            (index + 1) as u32,
        ));
    }
    let generics = Generics::new(trait_def, None, params);
    hir.ty_ctxt_mut().insert_generics(generics.clone());
    hir.insert_trait_name(name, trait_def);
    (trait_def, generics)
}

/// Creates one compiler-provided trait that declares a region parameter.
///
/// A protocol whose method returns a view of `Self` names a region for it, so
/// the return type is `*'a Target` rather than `*Target` with an erased region.
/// The parameter lives on the trait, exactly as it does for a source trait, so
/// implementing types write the same contract and the checks do not learn a
/// second shape.
pub(super) fn create_region_trait(
    hir: &mut Hir,
    interner: &Interner,
    trait_name: &str,
    arguments: &[&str],
    region_name: &str,
) -> (DefId, Generics) {
    let (trait_def, generics) = create_trait(hir, interner, trait_name, arguments);
    let name = interner.intern(region_name);
    let region = seal_ty::RegionParamDef::new(
        seal_ty::RegionParamId::new(trait_def, 0, name),
        seal_symbol::SyntaxContextId::ROOT,
        seal_span::Span::default(),
    );
    let generics = generics.with_regions(vec![region]);
    hir.ty_ctxt_mut().insert_generics(generics.clone());
    (trait_def, generics)
}

/// Returns the region parameter a compiler-provided trait declares.
///
/// The region lives on the trait, so a method that returns a view of `Self`
/// names it the same way a source trait does.
pub(super) fn region_param(
    interner: &Interner,
    trait_def: DefId,
    name: &str,
) -> seal_ty::RegionKind {
    seal_ty::RegionKind::Param(seal_ty::RegionParamId::new(
        trait_def,
        0,
        interner.intern(name),
    ))
}

/// Creates one trait method definition, including its own empty generics.
pub(super) fn build_method(
    hir: &mut Hir,
    interner: &Interner,
    trait_def: DefId,
    name: &str,
    receiver: Option<TraitMethodReceiver>,
    params: Vec<TyId>,
    ret: TyId,
) -> (DefId, TraitMethodDef) {
    let name = interner.intern(name);
    let method_def = hir.define(public(DefData::new(
        DefKind::TraitMethod,
        name,
        Span::default(),
        Span::default(),
        Some(trait_def),
        false,
    )));
    let generics = Generics::new(method_def, Some(trait_def), Vec::new());
    hir.ty_ctxt_mut().insert_generics(generics.clone());
    let definition = TraitMethodDef::new(
        method_def,
        name,
        GenericSignature::new(params, ret),
        generics,
        receiver,
    )
    .with_body(false);
    (method_def, definition)
}

/// Creates one associated-type declaration of a compiler-provided trait.
///
/// A compiler-provided trait declares an associated type the same way a source
/// trait does, so a reserved protocol can name `Self::Item` without the
/// installer learning a second shape. `Deref::Target` uses this entry point.
pub(super) fn create_assoc_type(
    hir: &mut Hir,
    interner: &Interner,
    trait_def: DefId,
    name: &str,
    bounds: Vec<Bound>,
) -> AssocTypeDef {
    let name = interner.intern(name);
    let definition = hir.define(public(DefData::new(
        DefKind::AssocType,
        name,
        Span::default(),
        Span::default(),
        Some(trait_def),
        false,
    )));
    let generics = Generics::new(definition, Some(trait_def), Vec::new());
    hir.ty_ctxt_mut().insert_generics(generics.clone());
    bounds.into_iter().fold(
        AssocTypeDef::new(definition, name, generics),
        |definition, bound| definition.with_bound(bound),
    )
}

/// Adds an associated-type declaration to an installed compiler-provided trait.
///
/// The trait declaration is replaced, which also indexes the associated type by
/// its own definition. Installing after the trait keeps the existing protocol
/// installers unchanged.
pub(super) fn install_assoc_type(hir: &mut Hir, trait_def: DefId, declaration: AssocTypeDef) {
    let mut definition = hir
        .ty_ctxt()
        .trait_def(trait_def)
        .expect("a compiler-provided trait is installed before its associated types");
    definition.assoc_types.push(declaration);
    hir.ty_ctxt_mut().insert_trait_def(definition);
}

/// Stores the completed semantic trait declaration.
pub(super) fn install_trait_definition(
    hir: &mut Hir,
    interner: &Interner,
    trait_name: &str,
    trait_def: DefId,
    generics: Generics,
    supertraits: Vec<TraitRef>,
    methods: Vec<TraitMethodDef>,
) {
    let name = interner.intern(trait_name);
    hir.ty_ctxt_mut().insert_trait_def(TraitDef::new(
        trait_def,
        name,
        generics,
        supertraits,
        methods,
    ));
}

/// Declares one generic parameter of a compiler-provided trait.
pub(super) fn define_param(
    hir: &mut Hir,
    owner: DefId,
    name: Symbol,
    index: u32,
) -> GenericParamDef {
    let definition = hir.define(DefData::new(
        DefKind::GenericParam,
        name,
        Span::default(),
        Span::default(),
        Some(owner),
        false,
    ));
    let param = hir.ty_ctxt_mut().push_param(definition, owner, index, name);
    GenericParamDef::new(definition, param, name, index)
}

/// Returns the lowered type of a compiler-provided trait parameter.
pub(super) fn param_ty(hir: &Hir, trait_def: DefId, index: usize) -> TyId {
    let generics = hir
        .ty_ctxt()
        .generics(trait_def)
        .expect("builtin trait has generics");
    hir.ty_ctxt().param_ty(
        generics.params[index]
            .ty_param()
            .expect("builtin trait parameter is a type parameter"),
    )
}

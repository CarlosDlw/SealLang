//! Generic parameters, substitutions, trait references, and instances.
//!
//! These are semantic values, not syntax. The parser and HIR own source spans
//! and declaration sites; this module owns the identities and relationships that
//! type checking, layout, and monomorphization compare.
//!
//! A [`ParamTy`] is a declared type parameter. It is rigid while a generic body
//! is checked and is replaced by [`TyCtxt::substitute`](crate::TyCtxt::substitute)
//! when the declaration is instantiated. A [`SubstsId`] is an interned ordered
//! list of type arguments; a [`TraitRef`] records the implementing type and the
//! trait's own arguments.

use seal_def::DefId;
use seal_symbol::{Symbol, SyntaxContextId};

use crate::const_arg::GenericArg;
use crate::id::{BindingsId, ConstParamId, ParamTyId, SubstsId, TyId};
use crate::kind::RefKind;
use crate::region::{RegionList, RegionParamId};

/// The identity and display data of one declared type parameter.
///
/// Two parameters with the same name in different owners are different
/// parameters. Equality is therefore by declaration, not by spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParamTy {
    /// The parameter's declaration.
    pub def: DefId,
    /// The owner that declares the parameter, for diagnostics and scope.
    pub owner: DefId,
    /// The parameter's flattened position in its owner's generic list.
    pub index: u32,
    /// The source-level name, used for display.
    pub name: Symbol,
}

/// The identity and display data of one declared const parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ConstParam {
    /// The parameter's declaration.
    pub def: DefId,
    /// The owner that declares the parameter.
    pub owner: DefId,
    /// The parameter's flattened position in its owner's generic list.
    pub index: u32,
    /// The source-level name, used for display.
    pub name: Symbol,
    /// The scalar type the value must have.
    pub ty: TyId,
}

/// The kind of one declared generic parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GenericParamKind {
    /// A type parameter, identified by its interned parameter type.
    Type(ParamTyId),
    /// A const parameter, with its scalar type.
    Const {
        /// The interned const parameter identity.
        param: ConstParamId,
        /// The declared scalar type.
        ty: TyId,
    },
}

/// One declared generic parameter and its bounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenericParamDef {
    /// The definition created for this parameter.
    pub def: DefId,
    /// Whether this parameter is a type or a const.
    pub kind: GenericParamKind,
    /// The source-level name.
    pub name: Symbol,
    /// The syntax context the name was written in.
    ///
    /// A parameter a macro expansion declares carries the expansion's context,
    /// which is what keeps the body the template wrote naming it and a caller's
    /// `T` naming the caller's.
    pub ctx: SyntaxContextId,
    /// The flattened position, outermost first.
    pub index: u32,
    /// Bounds that every instantiation must satisfy.
    pub bounds: Vec<Bound>,
    /// The default argument, lowered in the declaration's generic scope.
    ///
    /// A use site substitutes the arguments resolved for earlier parameters
    /// into this type. `None` means the parameter has no default.
    pub default: Option<GenericArg>,
    /// Whether this is a trait's implicit `Self` parameter.
    pub is_self: bool,
}

impl GenericParamDef {
    /// Records the context the parameter's name was written in.
    #[must_use]
    pub fn with_ctx(mut self, ctx: SyntaxContextId) -> Self {
        self.ctx = ctx;
        self
    }

    /// Creates a type parameter definition with no bounds.
    pub fn new(def: DefId, param: ParamTyId, name: Symbol, index: u32) -> Self {
        Self {
            def,
            kind: GenericParamKind::Type(param),
            name,
            ctx: SyntaxContextId::ROOT,
            index,
            bounds: Vec::new(),
            default: None,
            is_self: false,
        }
    }

    /// Creates a const parameter definition with no default.
    pub fn new_const(def: DefId, param: ConstParamId, ty: TyId, name: Symbol, index: u32) -> Self {
        Self {
            def,
            kind: GenericParamKind::Const { param, ty },
            name,
            ctx: SyntaxContextId::ROOT,
            index,
            bounds: Vec::new(),
            default: None,
            is_self: false,
        }
    }

    /// Returns the interned type parameter identity for a type parameter.
    pub fn ty_param(&self) -> Option<ParamTyId> {
        match self.kind {
            GenericParamKind::Type(param) => Some(param),
            GenericParamKind::Const { .. } => None,
        }
    }

    /// Returns the interned const parameter identity for a const parameter.
    pub fn const_param(&self) -> Option<ConstParamId> {
        match self.kind {
            GenericParamKind::Const { param, .. } => Some(param),
            GenericParamKind::Type(_) => None,
        }
    }

    /// Returns whether this parameter is a const parameter.
    pub fn is_const(&self) -> bool {
        matches!(self.kind, GenericParamKind::Const { .. })
    }

    /// Marks this parameter as the implicit `Self` of a trait.
    pub fn as_self(mut self) -> Self {
        self.is_self = true;
        self
    }

    /// Adds a bound to this parameter.
    pub fn with_bound(mut self, bound: Bound) -> Self {
        self.bounds.push(bound);
        self
    }

    /// Records the declared default type argument.
    pub fn with_default(mut self, default: TyId) -> Self {
        self.default = Some(GenericArg::Type(default));
        self
    }

    /// Records the declared default argument.
    pub fn with_default_arg(mut self, default: GenericArg) -> Self {
        self.default = Some(default);
        self
    }
}

/// The generic parameters declared by one owner.
///
/// A function inside an impl has the impl as [`Generics::parent`]; its flattened
/// parameter indices start after the parent's parameters. The `params` field
/// contains only the owner's own declarations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Generics {
    /// The definition that owns these parameters.
    pub owner: DefId,
    /// The enclosing generic owner, if any.
    pub parent: Option<DefId>,
    /// The owner's own parameters, in declaration order.
    pub params: Vec<GenericParamDef>,
    /// The region parameters declared by this owner, in declaration order.
    ///
    /// Regions are not type parameters: they are not counted by [`Generics::len`]
    /// and never appear in a [`SubstsId`]. They are kept beside the type
    /// parameters so one lookup answers both, and so an outlives bound can name
    /// them.
    pub regions: Vec<crate::region::RegionParamDef>,
    /// Outlives bounds stated by the declaration, as `(longer, shorter)`.
    ///
    /// The pair promises that every loan of `longer` is a loan of `shorter`, so
    /// a value that borrows for `longer` may be used where `shorter` is promised.
    pub outlives: Vec<(RegionParamId, RegionParamId)>,
}

impl Generics {
    /// Creates a generic-parameter list for `owner`.
    pub fn new(owner: DefId, parent: Option<DefId>, params: Vec<GenericParamDef>) -> Self {
        Self {
            owner,
            parent,
            params,
            regions: Vec::new(),
            outlives: Vec::new(),
        }
    }

    /// Records the region parameters this owner declares.
    #[must_use]
    pub fn with_regions(mut self, regions: Vec<crate::region::RegionParamDef>) -> Self {
        self.regions = regions;
        self
    }

    /// Returns the number of parameters declared by this owner.
    pub fn len(&self) -> usize {
        self.params.len()
    }

    /// Returns `true` if this owner declares no parameters of its own.
    pub fn is_empty(&self) -> bool {
        self.params.is_empty()
    }

    /// Returns the region parameter written with `name` in `ctx`, if this owner
    /// declares it.
    pub fn region_by_name(&self, name: Symbol, ctx: SyntaxContextId) -> Option<RegionParamId> {
        self.regions
            .iter()
            .find(|region| region.id.name == name && region.ctx == ctx)
            .map(|region| region.id)
    }

    /// Returns the region parameter with the given identity, if it belongs here.
    pub fn region(&self, id: RegionParamId) -> Option<&crate::region::RegionParamDef> {
        self.regions.iter().find(|region| region.id == id)
    }

    /// Returns the parameters written in source, excluding a trait's implicit
    /// `Self`.
    ///
    /// `Self`, when present, is the first parameter. The debug assertion keeps
    /// every consumer aligned with that invariant instead of silently skipping
    /// a user-declared parameter.
    pub fn explicit_params(&self) -> &[GenericParamDef] {
        match self.params.first() {
            Some(first) if first.is_self => {
                debug_assert!(self.params[1..].iter().all(|param| !param.is_self));
                &self.params[1..]
            }
            _ => &self.params,
        }
    }

    /// Returns the type parameter with the given interned type, if it belongs here.
    pub fn param(&self, param: ParamTyId) -> Option<&GenericParamDef> {
        self.params
            .iter()
            .find(|data| data.kind == GenericParamKind::Type(param))
    }

    /// Returns the const parameter with the given interned identity, if it
    /// belongs here.
    pub fn const_param(&self, param: ConstParamId) -> Option<&GenericParamDef> {
        self.params
            .iter()
            .find(|data| data.const_param() == Some(param))
    }

    /// Returns the parameter with the given name, if it belongs here.
    pub fn param_by_name(&self, name: Symbol) -> Option<&GenericParamDef> {
        self.params.iter().find(|data| data.name == name)
    }
}

/// Whether a generic parameter may be instantiated with an unsized type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sizedness {
    /// The parameter requires a sized argument. This is the default.
    Sized,
    /// The parameter accepts both sized and unsized arguments.
    MaybeUnsized,
}

/// A requirement placed on a generic parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bound {
    /// The argument must be a type that can be copied bitwise.
    ///
    /// `Copy` entails `Sized`.
    Copy,
    /// The built-in `Sized` requirement, or the `?Sized` relaxation.
    Sized {
        /// Whether the source wrote `?Sized`.
        relaxed: bool,
    },
    /// The argument must implement the referenced trait.
    Trait(TraitRef),
}

#[cfg(test)]
mod const_tests;
#[cfg(test)]
mod tests;

/// One associated type declared by a trait.
///
/// The declaration has no source span here: this module stores semantic data,
/// and the HIR keeps the span of every item for diagnostics. `generics` is
/// registered with the trait as parent and has no own parameters until generic
/// associated types exist; `bounds` is what every implementation definition
/// must satisfy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssocTypeDef {
    /// The declaration's own definition.
    pub def: DefId,
    /// The source-level name, used for display and lookup.
    pub name: Symbol,
    /// The declaration's generic parameters, with the trait as parent.
    pub generics: Generics,
    /// Bounds that every definition must satisfy.
    pub bounds: Vec<Bound>,
}

impl AssocTypeDef {
    /// Creates an associated-type declaration with no bounds.
    pub fn new(def: DefId, name: Symbol, generics: Generics) -> Self {
        Self {
            def,
            name,
            generics,
            bounds: Vec::new(),
        }
    }

    /// Adds a bound to the declaration.
    pub fn with_bound(mut self, bound: Bound) -> Self {
        self.bounds.push(bound);
        self
    }

    /// Returns whether the declaration requires its definitions to be sized.
    ///
    /// The answer is `Sized` unless the declaration writes `?Sized`, exactly
    /// like a generic parameter.
    pub fn sizedness(&self) -> Sizedness {
        for bound in &self.bounds {
            if let Bound::Sized { relaxed } = bound {
                return if *relaxed {
                    Sizedness::MaybeUnsized
                } else {
                    Sizedness::Sized
                };
            }
        }
        Sizedness::Sized
    }

    /// Returns whether the declaration requires its definitions to be `Copy`.
    pub fn has_copy(&self) -> bool {
        self.bounds.iter().any(|bound| matches!(bound, Bound::Copy))
    }
}

/// One associated constant declared by a trait.
///
/// A declaration has no value here: an implementation supplies the value, or
/// the trait's default body does, and the value is a compile-time constant
/// produced by evaluation, not a type. What type checking needs from the
/// declaration is its declared type, which a required declaration has nowhere
/// else to live: the declaration has no HIR body, so this record is the only
/// place the type survives lowering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssocConstDef {
    /// The declaration's own definition.
    pub def: DefId,
    /// The source-level name, used for display and lookup.
    pub name: Symbol,
    /// The declared type, written over `Self` and the trait's parameters.
    pub ty: TyId,
}

impl AssocConstDef {
    /// Creates an associated-constant declaration.
    pub fn new(def: DefId, name: Symbol, ty: TyId) -> Self {
        Self { def, name, ty }
    }
}

/// A trait applied to a self type with the trait's own type arguments.
///
/// `Self` is stored separately in [`TraitRef::self_ty`] and is not part of
/// `args`. This keeps `impl<T> Trait<T> for Pair<T>` unambiguous: the trait has
/// one own argument, while `Self` is `Pair<T>`.
#[derive(Clone, Copy, Debug)]
pub struct TraitRef {
    /// The trait declaration.
    pub trait_def: DefId,
    /// The type implementing the trait.
    pub self_ty: TyId,
    /// The trait's own type arguments, excluding `Self`.
    pub args: SubstsId,
    /// The associated types this reference constrains to a concrete type.
    ///
    /// An empty list means the reference constrains no associated type, which is
    /// what an unconstrained bound and every implementation header use.
    pub bindings: BindingsId,
    /// The regions the reference names for the trait's region parameters.
    ///
    /// The list is positional, exactly like
    /// [`TyKind::Adt`](crate::TyKind::Adt)'s region list, and it is empty for a
    /// trait that declares no region parameter. It is a contract about loans and
    /// never part of identity: two references that differ only in this list
    /// select the same implementation and share one vtable.
    pub regions: RegionList,
}

impl TraitRef {
    /// Creates a trait reference that constrains no associated type.
    pub fn new(trait_def: DefId, self_ty: TyId, args: SubstsId) -> Self {
        Self {
            trait_def,
            self_ty,
            args,
            bindings: BindingsId::EMPTY,
            regions: RegionList::EMPTY,
        }
    }

    /// Records the associated types this reference constrains.
    pub fn with_bindings(mut self, bindings: BindingsId) -> Self {
        self.bindings = bindings;
        self
    }

    /// Records the regions this reference names.
    pub fn with_regions(mut self, regions: RegionList) -> Self {
        self.regions = regions;
        self
    }
}

/// Compares two references by identity, which excludes the region list.
///
/// Regions are a contract about loans, never part of type identity, so a
/// reference that names one region is the same reference as one that names
/// another. Selection, coherence, and vtable lookup all compare this way.
impl PartialEq for TraitRef {
    fn eq(&self, other: &Self) -> bool {
        self.trait_def == other.trait_def
            && self.self_ty == other.self_ty
            && self.args == other.args
            && self.bindings == other.bindings
    }
}

impl Eq for TraitRef {}

impl std::hash::Hash for TraitRef {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.trait_def.hash(state);
        self.self_ty.hash(state);
        self.args.hash(state);
        self.bindings.hash(state);
    }
}

/// A function signature expressed with declared parameters and type arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenericSignature {
    /// Parameter types in declaration order.
    pub params: Vec<TyId>,
    /// The return type; `()` when no return type is written.
    pub ret: TyId,
}

impl GenericSignature {
    /// Creates a generic signature.
    pub fn new(params: Vec<TyId>, ret: TyId) -> Self {
        Self { params, ret }
    }
}

/// A semantic trait declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraitDef {
    /// The trait's definition.
    pub def: DefId,
    /// The trait's source name.
    pub name: Symbol,
    /// The implicit `Self` plus the trait's own parameters.
    pub generics: Generics,
    /// Traits that every implementor must also implement.
    pub supertraits: Vec<TraitRef>,
    /// Required methods in declaration order.
    pub methods: Vec<TraitMethodDef>,
    /// Required associated types in declaration order.
    pub assoc_types: Vec<AssocTypeDef>,
    /// Required associated constants in declaration order.
    pub assoc_consts: Vec<AssocConstDef>,
}

impl TraitDef {
    /// Creates a trait declaration with no associated types.
    pub fn new(
        def: DefId,
        name: Symbol,
        generics: Generics,
        supertraits: Vec<TraitRef>,
        methods: Vec<TraitMethodDef>,
    ) -> Self {
        Self {
            def,
            name,
            generics,
            supertraits,
            methods,
            assoc_types: Vec::new(),
            assoc_consts: Vec::new(),
        }
    }

    /// Records the associated types the trait declares, in declaration order.
    pub fn with_assoc_types(mut self, assoc_types: Vec<AssocTypeDef>) -> Self {
        self.assoc_types = assoc_types;
        self
    }

    /// Records the associated constants the trait declares, in declaration
    /// order.
    pub fn with_assoc_consts(mut self, assoc_consts: Vec<AssocConstDef>) -> Self {
        self.assoc_consts = assoc_consts;
        self
    }

    /// Returns the associated constant with the given name, if the trait
    /// declares it.
    pub fn assoc_const(&self, name: Symbol) -> Option<&AssocConstDef> {
        self.assoc_consts
            .iter()
            .find(|assoc_const| assoc_const.name == name)
    }

    /// Returns the method with the given name, if the trait declares it.
    pub fn method(&self, name: Symbol) -> Option<&TraitMethodDef> {
        self.methods.iter().find(|method| method.name == name)
    }

    /// Returns the associated type with the given name, if the trait declares it.
    pub fn assoc_type(&self, name: Symbol) -> Option<&AssocTypeDef> {
        self.assoc_types
            .iter()
            .find(|assoc_type| assoc_type.name == name)
    }
}

/// One method declared by a trait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraitMethodDef {
    /// The method's definition.
    pub def: DefId,
    /// The method's source name.
    pub name: Symbol,
    /// The declared signature, with `Self` left as a parameter.
    pub signature: GenericSignature,
    /// The method's own generic parameters, with the trait as parent.
    pub generics: Generics,
    /// How the method takes its receiver, or `None` for an associated function.
    pub receiver: Option<TraitMethodReceiver>,
    /// Whether the trait declaration supplies a default body.
    pub has_body: bool,
    /// Whether the method is declared `unsafe func`.
    pub is_unsafe: bool,
}

/// The receiver declared by a trait method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraitMethodReceiver {
    /// The reference kind used around `Self`, or `None` for a by-value receiver.
    pub reference: Option<RefKind>,
}

impl TraitMethodDef {
    /// Creates a trait method declaration.
    pub fn new(
        def: DefId,
        name: Symbol,
        signature: GenericSignature,
        generics: Generics,
        receiver: Option<TraitMethodReceiver>,
    ) -> Self {
        Self {
            def,
            name,
            signature,
            generics,
            receiver,
            has_body: false,
            is_unsafe: false,
        }
    }

    /// Records whether the declaration has a default body.
    pub fn with_body(mut self, has_body: bool) -> Self {
        self.has_body = has_body;
        self
    }

    /// Records whether the declaration is `unsafe func`.
    pub fn with_unsafe(mut self, is_unsafe: bool) -> Self {
        self.is_unsafe = is_unsafe;
        self
    }
}

/// One concrete implementation of a trait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraitImplDef {
    /// The impl block's definition.
    pub def: DefId,
    /// The trait and self type this impl provides.
    pub trait_ref: TraitRef,
    /// The impl's own generic parameters.
    pub generics: Generics,
    /// Method names bound to their implementation functions.
    pub methods: Vec<(Symbol, DefId)>,
    /// Associated-type definitions, keyed by the declaration they implement.
    ///
    /// A definition written in the impl body and a binding written in the impl
    /// header both land here. The list is ordered by declaration order of the
    /// trait, so selection and diagnostics are deterministic.
    pub assoc_types: Vec<(DefId, TyId)>,
    /// Associated-constant definitions, keyed by the declaration they define.
    ///
    /// An implementation always writes the value, so each entry names the
    /// definition whose body the value is evaluated from. A declaration the
    /// implementation omits is absent and is inherited from the trait's default;
    /// a definition the trait never declares has no key and is rejected during
    /// lowering. The list is ordered by the trait's declaration order, like
    /// [`TraitImplDef::assoc_types`].
    pub assoc_consts: Vec<(DefId, DefId)>,
}

impl TraitImplDef {
    /// Creates a trait implementation record with no associated-type definitions.
    pub fn new(
        def: DefId,
        trait_ref: TraitRef,
        generics: Generics,
        methods: Vec<(Symbol, DefId)>,
    ) -> Self {
        Self {
            def,
            trait_ref,
            generics,
            methods,
            assoc_types: Vec::new(),
            assoc_consts: Vec::new(),
        }
    }

    /// Records the associated types the implementation defines.
    pub fn with_assoc_types(mut self, assoc_types: Vec<(DefId, TyId)>) -> Self {
        self.assoc_types = assoc_types;
        self
    }

    /// Records the associated-constant definitions of the implementation.
    pub fn with_assoc_consts(mut self, assoc_consts: Vec<(DefId, DefId)>) -> Self {
        self.assoc_consts = assoc_consts;
        self
    }

    /// Returns the definition this implementation writes for `declaration`.
    pub fn assoc_const(&self, declaration: DefId) -> Option<DefId> {
        self.assoc_consts
            .iter()
            .find_map(|(candidate, def)| (*candidate == declaration).then_some(*def))
    }

    /// Returns the declaration `definition` writes a value for.
    ///
    /// The reverse lookup answers for a read that resolved to an implementation
    /// constant before it knew which declaration that definition belongs to.
    pub fn assoc_const_declaration(&self, definition: DefId) -> Option<DefId> {
        self.assoc_consts
            .iter()
            .find_map(|(declaration, def)| (*def == definition).then_some(*declaration))
    }

    /// Returns the implementation function for `name`, if present.
    pub fn method(&self, name: Symbol) -> Option<DefId> {
        self.methods
            .iter()
            .find_map(|(candidate, def)| (*candidate == name).then_some(*def))
    }

    /// Returns the type this implementation chooses for `assoc`, if it defines it.
    pub fn assoc_ty(&self, assoc: DefId) -> Option<TyId> {
        self.assoc_types
            .iter()
            .find_map(|(candidate, ty)| (*candidate == assoc).then_some(*ty))
    }
}

/// A complete monomorphization instance: a definition plus all its type args.
///
/// `args` are flattened outermost first. For a method inside an impl, they
/// include the impl's parameters followed by the method's own. This is the key
/// used to deduplicate instances, never an index into a hash map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Instance {
    /// The function or method being instantiated.
    pub def: DefId,
    /// The complete ordered type arguments.
    pub args: SubstsId,
}

impl Instance {
    /// Creates an instance key.
    pub fn new(def: DefId, args: SubstsId) -> Self {
        Self { def, args }
    }
}

/// The bounds visible while checking one generic body.
///
/// Entries are kept in insertion order so diagnostics and solver iteration are
/// deterministic. A parameter may have several bounds; [`ParamEnv::has_copy`]
/// looks only for the built-in `Copy` bound. `Sized` and `?Sized` are also
/// recorded so consumers never have to infer sizedness from the absence of a
/// bound.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParamEnv {
    entries: Vec<(ParamTyId, Vec<Bound>)>,
}

impl ParamEnv {
    /// Creates an empty environment.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds bounds for `param`, preserving previously recorded bounds.
    pub fn insert(&mut self, param: ParamTyId, bounds: Vec<Bound>) {
        if let Some((_, existing)) = self
            .entries
            .iter_mut()
            .find(|(candidate, _)| *candidate == param)
        {
            existing.extend(bounds);
        } else {
            self.entries.push((param, bounds));
        }
    }

    /// Returns the bounds recorded for `param`, or an empty slice.
    pub fn bounds(&self, param: ParamTyId) -> &[Bound] {
        self.entries
            .iter()
            .find_map(|(candidate, bounds)| (*candidate == param).then_some(bounds.as_slice()))
            .unwrap_or(&[])
    }

    /// Returns `true` if `param` carries the built-in `Copy` bound.
    pub fn has_copy(&self, param: ParamTyId) -> bool {
        self.bounds(param)
            .iter()
            .any(|bound| matches!(bound, Bound::Copy))
    }

    /// Returns the number of parameters with recorded bounds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no parameter has bounds.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

//! Generic parameters, their scopes, and implementation records.
//!
//! The semantic identities live in [`seal_ty`]; this module owns the HIR view
//! that lowering needs while a declaration is being processed. A scope stack
//! makes an impl's parameters visible to its methods while keeping two methods'
//! own parameters distinct.

use seal_def::DefId;
use seal_hash::FxHashMap;
use seal_symbol::{Symbol, SyntaxContextId};
use seal_ty::{
    ConstParamId, GenericParamDef, GenericParamKind, Generics, ParamTyId, RegionParamDef,
    RegionParamId, TyId,
};

/// One implementation block with a nominal target.
///
/// Trait implementations are recorded as [`seal_ty::TraitImplDef`] in the type
/// context because they participate in trait lookup. Inherent implementations
/// have no trait ref, so they are recorded here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InherentImpl {
    /// The definition created for the impl block.
    pub def: DefId,
    /// The target type.
    pub self_ty: TyId,
    /// The impl's own generic parameters.
    pub generics: Generics,
    /// Function names bound to their definitions, in source order.
    pub methods: Vec<(Symbol, DefId)>,
    /// Associated constant names bound to their definitions, in source order.
    pub constants: Vec<(Symbol, DefId)>,
}

/// A stack of generic-parameter ribs, innermost last.
#[derive(Clone, Debug, Default)]
pub(crate) struct GenericScopes {
    ribs: Vec<GenericRib>,
}

/// One owner's parameters, in both namespaces.
#[derive(Clone, Debug, Default)]
struct GenericRib {
    types: FxHashMap<(Symbol, SyntaxContextId), ParamTyId>,
    consts: FxHashMap<(Symbol, SyntaxContextId), ConstParamId>,
    regions: FxHashMap<(Symbol, SyntaxContextId), RegionParamId>,
}

impl GenericScopes {
    /// Enters one owner's scope and records its parameters.
    ///
    /// Each parameter keeps the context its name was written in, so a name the
    /// declaration's own body spells finds it, and a template name never finds a
    /// caller's parameter of the same spelling.
    pub(crate) fn push(&mut self, params: &[GenericParamDef], regions: &[RegionParamDef]) {
        let mut rib = GenericRib::default();
        for def in params {
            let key = (def.name, def.ctx);
            match def.kind {
                GenericParamKind::Type(param) => {
                    rib.types.insert(key, param);
                }
                GenericParamKind::Const { param, .. } => {
                    rib.consts.insert(key, param);
                }
            }
        }
        for region in regions {
            rib.regions.insert((region.id.name, region.ctx), region.id);
        }
        self.ribs.push(rib);
    }

    /// Returns the region parameter named `name` and written in `ctx`,
    /// searching outward.
    pub(crate) fn lookup_region(
        &self,
        name: Symbol,
        ctx: SyntaxContextId,
    ) -> Option<RegionParamId> {
        self.ribs
            .iter()
            .rev()
            .find_map(|rib| rib.regions.get(&(name, ctx)).copied())
    }

    /// Returns the const parameter named `name` and written in `ctx`,
    /// searching outward.
    pub(crate) fn lookup_const(&self, name: Symbol, ctx: SyntaxContextId) -> Option<ConstParamId> {
        self.ribs
            .iter()
            .rev()
            .find_map(|rib| rib.consts.get(&(name, ctx)).copied())
    }

    /// Leaves the innermost owner's scope.
    pub(crate) fn pop(&mut self) {
        self.ribs.pop();
    }

    /// Returns the parameter named `name` and written in `ctx`, searching
    /// outward.
    pub(crate) fn lookup(&self, name: Symbol, ctx: SyntaxContextId) -> Option<ParamTyId> {
        self.ribs
            .iter()
            .rev()
            .find_map(|rib| rib.types.get(&(name, ctx)).copied())
    }

    /// Returns the parameter named `name` in any context.
    ///
    /// Only `Self` uses this: it is lexical to the enclosing trait or impl, not
    /// a name a template can capture, so a generated body sees the invocation's
    /// `Self` (M5).
    pub(crate) fn lookup_ignoring_ctx(&self, name: Symbol) -> Option<ParamTyId> {
        self.ribs.iter().rev().find_map(|rib| {
            rib.types
                .iter()
                .find_map(|((key, _), param)| (*key == name).then_some(*param))
        })
    }
}

#[cfg(test)]
mod tests {
    use seal_def::{DefData, DefKind, Definitions};
    use seal_span::Span;
    use seal_symbol::{Interner, SyntaxContextId};
    use seal_ty::{GenericParamDef, ParamTyId};

    use super::GenericScopes;

    fn param(
        defs: &mut Definitions,
        interner: &Interner,
        param: ParamTyId,
        name: &str,
        index: u32,
    ) -> GenericParamDef {
        let def = defs.push(DefData::new(
            DefKind::GenericParam,
            interner.intern(name),
            Span::default(),
            Span::default(),
            None,
            false,
        ));
        GenericParamDef::new(def, param, interner.intern(name), index)
    }

    #[test]
    fn inner_scopes_shadow_outer_parameters() {
        let interner = Interner::new();
        let mut definitions = Definitions::new();
        let outer = param(
            &mut definitions,
            &interner,
            ParamTyId::from_u32(0).expect("small index"),
            "T",
            0,
        );
        let inner = param(
            &mut definitions,
            &interner,
            ParamTyId::from_u32(1).expect("small index"),
            "T",
            1,
        );

        let mut scopes = GenericScopes::default();
        scopes.push(std::slice::from_ref(&outer), &[]);
        scopes.push(std::slice::from_ref(&inner), &[]);
        let root = SyntaxContextId::ROOT;
        let inner_param = inner.ty_param().expect("inner is a type parameter");
        assert_eq!(scopes.lookup(outer.name, root), Some(inner_param));
        assert_eq!(scopes.lookup_ignoring_ctx(outer.name), Some(inner_param));
        assert_eq!(
            scopes.lookup(outer.name, SyntaxContextId::from_index(1)),
            None
        );

        scopes.pop();
        let outer_param = outer.ty_param().expect("outer is a type parameter");
        assert_eq!(scopes.lookup(outer.name, root), Some(outer_param));
        scopes.pop();
        assert_eq!(scopes.lookup(outer.name, root), None);
    }
}

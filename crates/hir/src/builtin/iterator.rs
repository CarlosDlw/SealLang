//! The compiler-provided `Iterator` protocol and its default cursor methods.
//!
//! `Iterator` is a cursor protocol: `has_next(self: *Self)` observes whether an
//! item remains, and `next(self: *mut Self)` removes it. The default methods
//! advance the same cursor, so they need only `has_next` and `next` from each
//! implementation.
//!
//! Generic default methods carry `Self: Sized` so they do not take a slot in a
//! trait object vtable. Non-generic methods remain dispatchable through
//! `*dyn Iterator`.

use seal_ast::{AssignOp, Literal, UnaryOp};
use seal_def::{DefData, DefId, DefKind};
use seal_span::Span;
use seal_symbol::Interner;
use seal_ty::{
    AdtId, Bound, GenericParamDef, GenericSignature, Generics, RefKind, TraitMethodDef,
    TraitMethodReceiver, TraitRef, TyId, UintTy, VariantIdx,
};

use super::fn_traits::FnTraits;
use super::{
    build_method, create_assoc_type, create_trait, define_param, install_assoc_type,
    install_trait_definition, param_ty, public,
};
use crate::Hir;
use crate::body::{Block, Body, BodyKind, ParamData, Stmt, StmtKind};
use crate::expr::{Expr, ExprKind};
use crate::id::{HirBlockId, HirExprId, HirStmtId};
use crate::pattern::{Pattern, PatternKind};
use crate::res::Res;

mod body;

/// Core-library `Option` definitions needed by iterator methods that return it.
///
/// The interface is discovered after the core enums are lowered; it is absent
/// when compiling without the core library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OptionSupport {
    pub(crate) def: DefId,
    pub(crate) adt: AdtId,
    pub(crate) some_variant: VariantIdx,
    pub(crate) none_variant: VariantIdx,
    pub(crate) some_field: DefId,
}

/// The definition IDs created for the `Iterator` protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IteratorDefs {
    pub(super) trait_def: DefId,
    pub(super) item: DefId,
    pub(super) has_next: DefId,
    pub(super) next: DefId,
    pub(super) all: DefId,
    pub(super) any: DefId,
    pub(super) count: DefId,
    pub(super) fold: DefId,
    pub(super) for_each: DefId,
}

/// One declared default method with its parameter definitions allocated.
struct Declaration {
    def: DefId,
    declaration: TraitMethodDef,
    receiver_def: DefId,
    receiver_param: ParamData,
    param_data: Vec<ParamData>,
}

/// Installs `Iterator` with `Item`, `has_next`, `next`, and the default methods.
///
/// The declarations are complete when this returns. The bodies are built by
/// [`install_pending_bodies`] in the body phase: the header phase owns
/// declarations and no bodies.
pub(super) fn install(
    hir: &mut Hir,
    interner: &Interner,
    fn_traits: &FnTraits,
) -> (IteratorDefs, Vec<PendingBody>) {
    let mut pending = Vec::new();
    let (trait_def, generics) = create_trait(hir, interner, "Iterator", &[]);
    let self_ty = param_ty(hir, trait_def, 0);
    let item = create_assoc_type(hir, interner, trait_def, "Item", Vec::new());
    let item_ty = hir
        .ty_ctxt()
        .projection_ty(item.def, self_ty, hir.ty_ctxt().empty_substs());
    let bool_ty = hir.ty_ctxt().bool_ty();
    let unit_ty = hir.ty_ctxt().unit_ty();
    let usize_ty = hir.ty_ctxt().uint_ty(UintTy::Usize);
    let exclusive_self = hir.ty_ctxt().ref_ty_with(RefKind::Exclusive, self_ty);

    let (has_next, has_next_def) = build_method(
        hir,
        interner,
        trait_def,
        "has_next",
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Shared),
        }),
        Vec::new(),
        bool_ty,
    );
    let (next, next_def) = build_method(
        hir,
        interner,
        trait_def,
        "next",
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Exclusive),
        }),
        Vec::new(),
        item_ty,
    );

    let (all_def, all_generics) = start_method(hir, interner, trait_def, "all", &["P"]);
    let all_p = param_type(hir, &all_generics[0]);
    let mut all = finish_method(
        hir,
        interner,
        all_def,
        all_generics,
        &[("predicate", all_p)],
        bool_ty,
        exclusive_self,
    );
    bind_fn_mut(hir, fn_traits, &mut all, 0, all_p, &[item_ty], bool_ty);

    let (any_def, any_generics) = start_method(hir, interner, trait_def, "any", &["P"]);
    let any_p = param_type(hir, &any_generics[0]);
    let mut any = finish_method(
        hir,
        interner,
        any_def,
        any_generics,
        &[("predicate", any_p)],
        bool_ty,
        exclusive_self,
    );
    bind_fn_mut(hir, fn_traits, &mut any, 0, any_p, &[item_ty], bool_ty);

    let (count_def, count_generics) = start_method(hir, interner, trait_def, "count", &[]);
    let count = finish_method(
        hir,
        interner,
        count_def,
        count_generics,
        &[],
        usize_ty,
        exclusive_self,
    );

    let (fold_def, fold_generics) = start_method(hir, interner, trait_def, "fold", &["B", "P"]);
    let fold_b = param_type(hir, &fold_generics[0]);
    let fold_p = param_type(hir, &fold_generics[1]);
    let mut fold = finish_method(
        hir,
        interner,
        fold_def,
        fold_generics,
        &[("init", fold_b), ("f", fold_p)],
        fold_b,
        exclusive_self,
    );
    bind_fn_mut(
        hir,
        fn_traits,
        &mut fold,
        1,
        fold_p,
        &[fold_b, item_ty],
        fold_b,
    );

    let (for_each_def, for_each_generics) =
        start_method(hir, interner, trait_def, "for_each", &["P"]);
    let for_each_p = param_type(hir, &for_each_generics[0]);
    let mut for_each = finish_method(
        hir,
        interner,
        for_each_def,
        for_each_generics,
        &[("f", for_each_p)],
        unit_ty,
        exclusive_self,
    );
    bind_fn_mut(
        hir,
        fn_traits,
        &mut for_each,
        0,
        for_each_p,
        &[item_ty],
        unit_ty,
    );

    let mut methods = vec![has_next_def, next_def];
    methods.extend([
        all.declaration.clone(),
        any.declaration.clone(),
        count.declaration.clone(),
        fold.declaration.clone(),
        for_each.declaration.clone(),
    ]);
    install_trait_definition(
        hir,
        interner,
        "Iterator",
        trait_def,
        generics,
        Vec::new(),
        methods,
    );
    install_assoc_type(hir, trait_def, item.clone());

    let self_param = hir
        .ty_ctxt()
        .generics(trait_def)
        .expect("the Iterator trait has generics")
        .params
        .first()
        .and_then(GenericParamDef::ty_param)
        .expect("Iterator has an implicit Self parameter");
    let iterator_ref = TraitRef::new(trait_def, self_ty, hir.ty_ctxt().empty_substs());

    // Every method sees the implicit `Self: Iterator` bound, matching a source
    // trait. Generic methods also require `Self: Sized` so they stay out of
    // trait-object vtables.
    for (def, sized) in [
        (has_next, false),
        (next, false),
        (all.def, true),
        (any.def, true),
        (count.def, false),
        (fold.def, true),
        (for_each.def, true),
    ] {
        let mut env = hir.param_env(def);
        let mut self_bounds = vec![Bound::Trait(iterator_ref)];
        if sized {
            self_bounds.push(Bound::Sized { relaxed: false });
        }
        env.insert(self_param, self_bounds);
        hir.ty_ctxt_mut().set_param_env(def, env);
    }

    queue_body(
        &mut pending,
        &all,
        hir.ty_ctxt().bool_ty(),
        DefaultBody::All,
        None,
    );
    queue_body(
        &mut pending,
        &any,
        hir.ty_ctxt().bool_ty(),
        DefaultBody::Any,
        None,
    );
    queue_body(
        &mut pending,
        &count,
        hir.ty_ctxt().uint_ty(UintTy::Usize),
        DefaultBody::Count,
        None,
    );
    queue_body(&mut pending, &fold, fold_b, DefaultBody::Fold, None);
    queue_body(
        &mut pending,
        &for_each,
        hir.ty_ctxt().unit_ty(),
        DefaultBody::ForEach,
        None,
    );

    (
        IteratorDefs {
            trait_def,
            item: item.def,
            has_next,
            next,
            all: all.def,
            any: any.def,
            count: count.def,
            fold: fold.def,
            for_each: for_each.def,
        },
        pending,
    )
}

/// Adds the iterator methods that return the core `Option` to an installed
/// `Iterator` trait.
///
/// Installation runs after core enums are lowered so the `Option` variants are
/// known. Builds without the core library keep only the `Option`-free methods.
pub(crate) fn install_core_methods(
    hir: &mut Hir,
    interner: &Interner,
    fn_traits: &FnTraits,
    trait_def: DefId,
    option: OptionSupport,
) -> Vec<PendingBody> {
    let mut pending = Vec::new();
    let Some(mut definition) = hir.trait_definition(trait_def) else {
        return pending;
    };
    let find_name = interner.intern("find");
    if definition
        .methods
        .iter()
        .any(|method| method.name == find_name)
    {
        return pending;
    }

    let self_ty = param_ty(hir, trait_def, 0);
    let item = hir.protocol_defs().iterator_item();
    let item_ty = hir
        .ty_ctxt()
        .projection_ty(item, self_ty, hir.ty_ctxt().empty_substs());
    let bool_ty = hir.ty_ctxt().bool_ty();
    let usize_ty = hir.ty_ctxt().uint_ty(UintTy::Usize);
    let exclusive_self = hir.ty_ctxt().ref_ty_with(RefKind::Exclusive, self_ty);
    let shared_item = hir.ty_ctxt().ref_ty(item_ty);
    let option_item = option_ty(hir, option, item_ty);
    let option_usize = option_ty(hir, option, usize_ty);

    let (find_def, find_generics) = start_method(hir, interner, trait_def, "find", &["P"]);
    let find_p = param_type(hir, &find_generics[0]);
    let mut find = finish_method(
        hir,
        interner,
        find_def,
        find_generics,
        &[("predicate", find_p)],
        option_item,
        exclusive_self,
    );
    bind_fn_mut(
        hir,
        fn_traits,
        &mut find,
        0,
        find_p,
        &[shared_item],
        bool_ty,
    );
    gate_cursor_method(hir, trait_def, &find, true);

    let (find_map_def, find_map_generics) =
        start_method(hir, interner, trait_def, "find_map", &["B", "P"]);
    let find_map_b = param_type(hir, &find_map_generics[0]);
    let find_map_p = param_type(hir, &find_map_generics[1]);
    let option_b = option_ty(hir, option, find_map_b);
    let mut find_map = finish_method(
        hir,
        interner,
        find_map_def,
        find_map_generics,
        &[("f", find_map_p)],
        option_b,
        exclusive_self,
    );
    bind_fn_mut(
        hir,
        fn_traits,
        &mut find_map,
        1,
        find_map_p,
        &[item_ty],
        option_b,
    );
    gate_cursor_method(hir, trait_def, &find_map, true);

    let (position_def, position_generics) =
        start_method(hir, interner, trait_def, "position", &["P"]);
    let position_p = param_type(hir, &position_generics[0]);
    let mut position = finish_method(
        hir,
        interner,
        position_def,
        position_generics,
        &[("predicate", position_p)],
        option_usize,
        exclusive_self,
    );
    bind_fn_mut(
        hir,
        fn_traits,
        &mut position,
        0,
        position_p,
        &[shared_item],
        bool_ty,
    );
    gate_cursor_method(hir, trait_def, &position, true);

    let (last_def, last_generics) = start_method(hir, interner, trait_def, "last", &[]);
    let last = finish_method(
        hir,
        interner,
        last_def,
        last_generics,
        &[],
        option_item,
        exclusive_self,
    );
    gate_cursor_method(hir, trait_def, &last, false);

    let (nth_def, nth_generics) = start_method(hir, interner, trait_def, "nth", &[]);
    let nth = finish_method(
        hir,
        interner,
        nth_def,
        nth_generics,
        &[("n", usize_ty)],
        option_item,
        exclusive_self,
    );
    gate_cursor_method(hir, trait_def, &nth, false);

    let (reduce_def, reduce_generics) = start_method(hir, interner, trait_def, "reduce", &["P"]);
    let reduce_p = param_type(hir, &reduce_generics[0]);
    let mut reduce = finish_method(
        hir,
        interner,
        reduce_def,
        reduce_generics,
        &[("f", reduce_p)],
        option_item,
        exclusive_self,
    );
    bind_fn_mut(
        hir,
        fn_traits,
        &mut reduce,
        0,
        reduce_p,
        &[item_ty, item_ty],
        item_ty,
    );
    gate_cursor_method(hir, trait_def, &reduce, true);

    queue_body(
        &mut pending,
        &find,
        option_item,
        DefaultBody::Find,
        Some((option, item_ty)),
    );
    queue_body(
        &mut pending,
        &find_map,
        option_b,
        DefaultBody::FindMap,
        Some((option, find_map_b)),
    );
    queue_body(
        &mut pending,
        &position,
        option_usize,
        DefaultBody::Position,
        Some((option, usize_ty)),
    );
    queue_body(
        &mut pending,
        &last,
        option_item,
        DefaultBody::Last,
        Some((option, item_ty)),
    );
    queue_body(
        &mut pending,
        &nth,
        option_item,
        DefaultBody::Nth,
        Some((option, item_ty)),
    );
    queue_body(
        &mut pending,
        &reduce,
        option_item,
        DefaultBody::Reduce,
        Some((option, item_ty)),
    );

    definition.methods.extend([
        find.declaration,
        find_map.declaration,
        position.declaration,
        last.declaration,
        nth.declaration,
        reduce.declaration,
    ]);
    hir.ty_ctxt_mut().insert_trait_def(definition);
    pending
}

fn option_ty(hir: &Hir, option: OptionSupport, payload: TyId) -> TyId {
    let args = hir.ty_ctxt().substs(&[payload]);
    hir.ty_ctxt().adt_ty_with(option.adt, args)
}

/// Records the implicit `Self: Iterator` bound and, for generic defaults, the
/// `Self: Sized` gate that keeps the method out of trait-object vtables.
fn gate_cursor_method(hir: &mut Hir, trait_def: DefId, method: &Declaration, sized: bool) {
    let self_param = hir
        .ty_ctxt()
        .generics(trait_def)
        .expect("the Iterator trait has generics")
        .params
        .first()
        .and_then(GenericParamDef::ty_param)
        .expect("Iterator has an implicit Self parameter");
    let self_ty = param_ty(hir, trait_def, 0);
    let iterator_ref = TraitRef::new(trait_def, self_ty, hir.ty_ctxt().empty_substs());
    let mut bounds = vec![Bound::Trait(iterator_ref)];
    if sized {
        bounds.push(Bound::Sized { relaxed: false });
    }
    let mut env = hir.param_env(method.def);
    env.insert(self_param, bounds);
    hir.ty_ctxt_mut().set_param_env(method.def, env);
}

/// Defines a compiler-provided trait method and its own generic parameters.
fn start_method(
    hir: &mut Hir,
    interner: &Interner,
    trait_def: DefId,
    name: &str,
    generic_names: &[&str],
) -> (DefId, Vec<GenericParamDef>) {
    let name_sym = interner.intern(name);
    let def = hir.define(public(DefData::new(
        DefKind::TraitMethod,
        name_sym,
        Span::default(),
        Span::default(),
        Some(trait_def),
        false,
    )));
    let base = hir.ty_ctxt().flattened_generics(trait_def).len() as u32;
    let generic_defs = generic_names
        .iter()
        .enumerate()
        .map(|(index, generic)| {
            define_param(hir, def, interner.intern(generic), base + index as u32)
        })
        .collect();
    (def, generic_defs)
}

/// Completes a method declaration and allocates its receiver and parameters.
fn finish_method(
    hir: &mut Hir,
    interner: &Interner,
    def: DefId,
    generic_defs: Vec<GenericParamDef>,
    parameters: &[(&str, TyId)],
    ret: TyId,
    receiver_ty: TyId,
) -> Declaration {
    let (trait_def, name_sym) = {
        let definition = hir.definitions().get(def);
        (
            definition
                .parent
                .expect("builtin trait method has a trait parent"),
            definition.name,
        )
    };
    let generics = Generics::new(def, Some(trait_def), generic_defs);
    hir.ty_ctxt_mut().insert_generics(generics.clone());
    let declaration = TraitMethodDef::new(
        def,
        name_sym,
        GenericSignature::new(parameters.iter().map(|(_, ty)| *ty).collect(), ret),
        generics,
        Some(TraitMethodReceiver {
            reference: Some(RefKind::Exclusive),
        }),
    )
    .with_body(true);
    let receiver_def = define_local_param(hir, interner, def, "self");
    let receiver_param = ParamData {
        def: receiver_def,
        ty: receiver_ty,
        pattern: None,
    };
    let mut param_data = Vec::with_capacity(parameters.len());
    for &(param_name, ty) in parameters {
        let param_def = define_local_param(hir, interner, def, param_name);
        param_data.push(ParamData {
            def: param_def,
            ty,
            pattern: None,
        });
    }
    Declaration {
        def,
        declaration,
        receiver_def,
        receiver_param,
        param_data,
    }
}

fn define_local_param(hir: &mut Hir, interner: &Interner, owner: DefId, name: &str) -> DefId {
    hir.define(DefData::new(
        DefKind::Param,
        interner.intern(name),
        Span::default(),
        Span::default(),
        Some(owner),
        false,
    ))
}

fn param_type(hir: &Hir, parameter: &GenericParamDef) -> TyId {
    hir.ty_ctxt().param_ty(
        parameter
            .ty_param()
            .expect("builtin method generic parameter is a type parameter"),
    )
}

/// Adds an `FnMut(args) -> output` bound to a method generic parameter.
fn bind_fn_mut(
    hir: &mut Hir,
    fn_traits: &FnTraits,
    method: &mut Declaration,
    generic_index: usize,
    callable_ty: TyId,
    argument_tys: &[TyId],
    output_ty: TyId,
) {
    let args_tuple = hir.ty_ctxt().tuple_ty(argument_tys);
    let substs = hir.ty_ctxt().substs(&[args_tuple, output_ty]);
    let bound = Bound::Trait(TraitRef::new(fn_traits.fn_mut_def, callable_ty, substs));
    let mut generics = hir
        .generics(method.def)
        .expect("the declared method has generic parameters");
    generics.params[generic_index].bounds.push(bound);
    let param = generics.params[generic_index]
        .ty_param()
        .expect("method parameter is a type parameter");
    let mut env = hir.param_env(method.def);
    env.insert(param, vec![bound]);
    hir.ty_ctxt_mut().insert_generics(generics.clone());
    hir.ty_ctxt_mut().set_param_env(method.def, env);
    method.declaration.generics = generics;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DefaultBody {
    All,
    Any,
    Count,
    Fold,
    ForEach,
    Find,
    FindMap,
    Position,
    Last,
    Nth,
    Reduce,
}

/// One compiler-owned default body waiting for the body phase.
///
/// The header phase installs the method declarations and records what their
/// bodies need. The body phase builds and installs these bodies; a consumer
/// that reads only declarations never creates one.
#[derive(Clone, Debug)]
pub(crate) struct PendingBody {
    owner: DefId,
    receiver_def: DefId,
    receiver_param: ParamData,
    params: Vec<ParamData>,
    ret: TyId,
    kind: DefaultBody,
    option: Option<(OptionSupport, TyId)>,
}

fn queue_body(
    pending: &mut Vec<PendingBody>,
    method: &Declaration,
    ret: TyId,
    kind: DefaultBody,
    option: Option<(OptionSupport, TyId)>,
) {
    pending.push(PendingBody {
        owner: method.def,
        receiver_def: method.receiver_def,
        receiver_param: method.receiver_param,
        params: method.param_data.clone(),
        ret,
        kind,
        option,
    });
}

/// Builds and installs every pending compiler-owned iterator body.
pub(crate) fn install_pending_bodies(
    hir: &mut Hir,
    interner: &Interner,
    pending: Vec<PendingBody>,
) {
    for body in pending {
        install_body(hir, interner, body);
    }
}

fn install_body(hir: &mut Hir, interner: &Interner, pending: PendingBody) {
    let kind = pending.kind;
    let mut builder = BodyBuilder::new(hir, interner, &pending);
    let tail = match kind {
        DefaultBody::All => builder.build_all(),
        DefaultBody::Any => builder.build_any(),
        DefaultBody::Count => builder.build_count(),
        DefaultBody::Fold => builder.build_fold(),
        DefaultBody::ForEach => builder.build_for_each(),
        DefaultBody::Find => builder.build_find(),
        DefaultBody::FindMap => builder.build_find_map(),
        DefaultBody::Position => builder.build_position(),
        DefaultBody::Last => builder.build_last(),
        DefaultBody::Nth => builder.build_nth(),
        DefaultBody::Reduce => builder.build_reduce(),
    };
    builder.finish(tail);
}

struct BodyBuilder<'a> {
    hir: &'a mut Hir,
    interner: &'a Interner,
    body: Body,
    self_def: DefId,
    params: Vec<DefId>,
    root_statements: Vec<HirStmtId>,
    option: Option<(OptionSupport, TyId)>,
}

impl<'a> BodyBuilder<'a> {
    fn new(hir: &'a mut Hir, interner: &'a Interner, pending: &PendingBody) -> Self {
        let mut body = Body::unfinished(pending.owner, BodyKind::Function);
        body.ret = Some(pending.ret);
        body.params.push(pending.receiver_param);
        body.params.extend_from_slice(&pending.params);
        Self {
            hir,
            interner,
            body,
            self_def: pending.receiver_def,
            params: pending.params.iter().map(|param| param.def).collect(),
            root_statements: Vec::new(),
            option: pending.option,
        }
    }

    fn finish(mut self, tail: Option<HirExprId>) {
        let statements = std::mem::take(&mut self.root_statements);
        let root = self.block(statements, tail);
        self.body.root = root;
        let BodyBuilder { hir, body, .. } = self;
        let owner = body.owner;
        let id = hir.push_body(body);
        hir.set_body_of(owner, id);
    }

    fn build_all(&mut self) -> Option<HirExprId> {
        let predicate_param = self.params[0];
        let predicate = self.local("predicate", true);
        let init = self.path(predicate_param);
        let init_stmt = self.let_stmt(predicate, None, init);
        self.root_statements.push(init_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let item = builder.local("item", false);
            let item_stmt = builder.let_stmt(item, None, next);
            let item_path = builder.path(item);
            let call = builder.call_local(predicate, vec![item_path]);
            let test = builder.not(call);
            let value = builder.lit_bool(false);
            let ret = builder.stmt(StmtKind::Return(Some(value)));
            let then_block = builder.block(vec![ret], None);
            let if_expr = builder.expr(ExprKind::If {
                condition: test,
                then_branch: then_block,
                else_branch: None,
            });
            let if_stmt = builder.expr_stmt(if_expr);
            builder.block(vec![item_stmt, if_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        Some(self.lit_bool(true))
    }

    fn build_any(&mut self) -> Option<HirExprId> {
        let predicate_param = self.params[0];
        let predicate = self.local("predicate", true);
        let init = self.path(predicate_param);
        let init_stmt = self.let_stmt(predicate, None, init);
        self.root_statements.push(init_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let item = builder.local("item", false);
            let item_stmt = builder.let_stmt(item, None, next);
            let item_path = builder.path(item);
            let call = builder.call_local(predicate, vec![item_path]);
            let value = builder.lit_bool(true);
            let ret = builder.stmt(StmtKind::Return(Some(value)));
            let then_block = builder.block(vec![ret], None);
            let if_expr = builder.expr(ExprKind::If {
                condition: call,
                then_branch: then_block,
                else_branch: None,
            });
            let if_stmt = builder.expr_stmt(if_expr);
            builder.block(vec![item_stmt, if_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        Some(self.lit_bool(false))
    }

    fn build_count(&mut self) -> Option<HirExprId> {
        let usize_ty = self.hir.ty_ctxt().uint_ty(UintTy::Usize);
        let count = self.local("count", true);
        let zero = self.lit_usize(0);
        let init_stmt = self.let_stmt(count, Some(usize_ty), zero);
        self.root_statements.push(init_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let next_stmt = builder.expr_stmt(next);
            let one = builder.lit_usize(1);
            let target = builder.path(count);
            let increment = builder.expr(ExprKind::Assign {
                op: AssignOp::AddAssign,
                target,
                value: one,
            });
            let inc_stmt = builder.expr_stmt(increment);
            builder.block(vec![next_stmt, inc_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        Some(self.path(count))
    }

    fn build_fold(&mut self) -> Option<HirExprId> {
        let init_param = self.params[0];
        let f_param = self.params[1];
        let f = self.local("f", true);
        let init = self.path(f_param);
        let f_stmt = self.let_stmt(f, None, init);
        self.root_statements.push(f_stmt);
        let acc = self.local("acc", true);
        let init = self.path(init_param);
        let acc_stmt = self.let_stmt(acc, None, init);
        self.root_statements.push(acc_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let acc_path = builder.path(acc);
            let call = builder.call_local(f, vec![acc_path, next]);
            let next_acc = builder.local("next_acc", false);
            let let_next = builder.let_stmt(next_acc, None, call);
            let target = builder.path(acc);
            let value = builder.path(next_acc);
            let assign = builder.expr(ExprKind::Assign {
                op: AssignOp::Assign,
                target,
                value,
            });
            let assign_stmt = builder.expr_stmt(assign);
            builder.block(vec![let_next, assign_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        Some(self.path(acc))
    }

    fn build_for_each(&mut self) -> Option<HirExprId> {
        let f_param = self.params[0];
        let f = self.local("f", true);
        let init = self.path(f_param);
        let f_stmt = self.let_stmt(f, None, init);
        self.root_statements.push(f_stmt);
        let loop_stmt = self.while_has_next(|builder| {
            let next = builder.next_call();
            let call = builder.call_local(f, vec![next]);
            let call_stmt = builder.expr_stmt(call);
            builder.block(vec![call_stmt], None)
        });
        self.root_statements.push(loop_stmt);
        None
    }

    fn while_has_next(&mut self, build_body: impl FnOnce(&mut Self) -> HirBlockId) -> HirStmtId {
        let condition = self.has_next_call();
        let body = build_body(self);
        self.stmt(StmtKind::While { condition, body })
    }

    fn has_next_call(&mut self) -> HirExprId {
        let receiver = self.path(self.self_def);
        self.method_call(receiver, "has_next", Vec::new())
    }

    fn next_call(&mut self) -> HirExprId {
        let receiver = self.path(self.self_def);
        self.method_call(receiver, "next", Vec::new())
    }

    fn not(&mut self, operand: HirExprId) -> HirExprId {
        self.expr(ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        })
    }

    fn block(&mut self, statements: Vec<HirStmtId>, tail: Option<HirExprId>) -> HirBlockId {
        self.body.push_block(Block {
            statements,
            tail,
            span: Span::default(),
        })
    }

    fn local(&mut self, name: &str, mutable: bool) -> DefId {
        let owner = self.body.owner;
        self.hir.define(DefData::new(
            DefKind::Binding,
            self.interner.intern(name),
            Span::default(),
            Span::default(),
            Some(owner),
            mutable,
        ))
    }

    fn expr(&mut self, kind: ExprKind) -> HirExprId {
        self.body.push_expr(Expr {
            kind,
            span: Span::default(),
        })
    }

    fn stmt(&mut self, kind: StmtKind) -> HirStmtId {
        self.body.push_stmt(Stmt {
            kind,
            span: Span::default(),
        })
    }

    fn expr_stmt(&mut self, expr: HirExprId) -> HirStmtId {
        self.stmt(StmtKind::Expr(expr))
    }

    fn let_stmt(&mut self, local: DefId, ty: Option<TyId>, init: HirExprId) -> HirStmtId {
        let (name, span) = {
            let definition = self.hir.definitions().get(local);
            (definition.name, definition.span)
        };
        let pattern = self.body.push_pattern(Pattern {
            kind: PatternKind::Binding {
                name,
                def: local,
                by_ref: None,
                pattern: None,
            },
            span,
        });
        self.stmt(StmtKind::Let {
            pattern,
            ty,
            init: Some(init),
            else_block: None,
        })
    }

    fn path(&mut self, local: DefId) -> HirExprId {
        self.expr(ExprKind::Path {
            res: Res::Local(local),
            args: None,
            function_args: None,
        })
    }

    fn lit_bool(&mut self, value: bool) -> HirExprId {
        self.expr(ExprKind::Lit(Literal::Bool(value)))
    }

    fn lit_usize(&mut self, value: u128) -> HirExprId {
        self.expr(ExprKind::Lit(Literal::Int {
            value,
            base: 10,
            suffix: Some(self.interner.intern("usize")),
        }))
    }

    fn method_call(&mut self, receiver: HirExprId, name: &str, args: Vec<HirExprId>) -> HirExprId {
        let name = self.interner.intern(name);
        self.expr(ExprKind::MethodCall {
            receiver,
            name,
            name_span: Span::default(),
            generic_args: None,
            args,
            trait_ref: None,
        })
    }

    fn call_local(&mut self, callee: DefId, args: Vec<HirExprId>) -> HirExprId {
        let callee = self.path(callee);
        self.expr(ExprKind::Call { callee, args })
    }
}

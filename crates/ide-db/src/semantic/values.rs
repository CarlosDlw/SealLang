//! On-demand constant evaluation for hover.
//!
//! Evaluation is requested for one declaration at a time. Building MIR for the
//! package is the expensive part, so this module runs only when a hover needs a
//! value and its caller caches the rendered text for the revision. A value is
//! returned only when the compiler produced one; an error, an unresolved type,
//! or a body outside the supported forms yields no value.

use std::sync::Arc;

use seal_const_eval::{ConstProgram, ConstValue, evaluate_def, evaluate_instances};
use seal_def::{DefId, DefKind};
use seal_diagnostics::{DiagCtxt, Level};
use seal_hir::{ExprKind, Hir, lower_package_headers_borrowed};
use seal_span::{SourceMap, Span};
use seal_symbol::Interner;
use seal_ty::{
    CAbiProperties, FloatTy, Instance, IntTy, RefKind, TraitRef, TyCtxt, TyKind, UintTy,
};

use super::Prepared;
use super::declaration::DeclKey;
use super::snapshot::{POINTER_WIDTH, declarations_keys, hir_display_name};

/// The largest number of elements rendered from one aggregate.
const MAX_ITEMS: usize = 8;

/// The largest aggregate nesting depth rendered.
const MAX_DEPTH: u8 = 4;

/// Evaluates the value named by `key`, when it is a `const`, `static`, or an
/// associated constant whose initializer does not depend on an open parameter.
pub(crate) fn evaluate(db: &dyn crate::Db, prepared: Prepared, key: &DeclKey) -> Option<String> {
    let Prepared {
        plan, asts, files, ..
    } = prepared;
    let recorder = crate::compiler::Recording::default();
    let dcx = DiagCtxt::new(Box::new(recorder.clone()), Arc::new(SourceMap::new()));
    let views: Vec<(seal_span::FileId, &seal_ast::Ast)> = asts
        .iter()
        .map(|(span, parse)| (*span, parse.ast.as_ref()))
        .collect();
    let headers = lower_package_headers_borrowed(
        &plan,
        &views,
        &dcx,
        db.symbols().as_ref(),
        CAbiProperties::default(),
    );
    let hir = headers.finish();
    let keys = declarations_keys(&hir, &files);
    let def = keys
        .iter()
        .find_map(|(def, candidate)| (*candidate == *key).then_some(*def))?;
    let instance = match hir.definitions().get(def).kind {
        DefKind::Const | DefKind::Static => None,
        DefKind::AssocConst => Some(constant_instance(&hir, def)?),
        _ => return None,
    };
    let body = hir.body_id_of(def)?;
    let target = {
        let body = hir.body(body);
        body.block(body.root).span
    };
    let mut results =
        seal_typeck::check_declarations(&hir, &dcx, db.symbols().as_ref(), POINTER_WIDTH);
    if has_errors(&recorder.take(), target) {
        return None;
    }

    // Only value bodies and the constant functions they may call need checks
    // and MIR. Checking an ordinary body here would either do work evaluation
    // never reads or reject the value because of an unrelated body.
    let mut bodies = Vec::new();
    for (def, data) in hir.definitions().iter_enumerated() {
        let value_item = matches!(
            data.kind,
            DefKind::Const | DefKind::Static | DefKind::AssocConst
        );
        let constant_function = hir.body_of(def).is_some_and(|body| body.is_const);
        if !value_item && !constant_function {
            continue;
        }
        let Some(body_id) = hir.body_id_of(def) else {
            continue;
        };
        if hir.body(body_id).kind == seal_hir::BodyKind::Closure {
            continue;
        }
        let checked = seal_typeck::check_body(
            &hir,
            &dcx,
            db.symbols().as_ref(),
            POINTER_WIDTH,
            &results,
            body_id,
        );
        results.merge(checked);
        bodies.push(body_id);
    }
    if has_errors(&recorder.take(), target) {
        return None;
    }
    // MIR lowering requires every method call to have a resolved target. An
    // incomplete package can leave a call unresolved without an error inside
    // the value body (for example when an import is missing), so the evaluator
    // declines instead of reaching the compiler's invariant.
    for body_id in &bodies {
        let body = hir.body(*body_id);
        if body.exprs().iter_enumerated().any(|(expr, data)| {
            matches!(data.kind, ExprKind::MethodCall { .. }) && results.method(body, expr).is_none()
        }) {
            return None;
        }
    }
    let mut mir = seal_mir::Mir::new();
    for body_id in bodies {
        mir.push_body(seal_mir::lower_body(&hir, &results, hir.body(body_id)));
    }
    seal_mir::elaborate_drops(&hir, &mut mir).ok()?;
    mir.validate_with(&hir).ok()?;

    let program = match instance {
        Some(instance) => evaluate_instances(
            &hir,
            &mir,
            &dcx,
            db.symbols().as_ref(),
            POINTER_WIDTH,
            ConstProgram::default(),
            &[instance],
        ),
        None => evaluate_def(&hir, &mir, &dcx, db.symbols().as_ref(), POINTER_WIDTH, def),
    };
    if has_errors(&recorder.take(), target) {
        return None;
    }
    let value = match instance {
        Some(instance) => program.instance_value(instance)?,
        None => program.value(def)?,
    };
    Some(render(&hir, db.symbols().as_ref(), value))
}

/// Returns the instance whose initializer produces the constant named by `def`.
///
/// An implementation constant is evaluated with the arguments of the
/// implementation that owns it. An implementation with generic parameters has
/// no such arguments at its declaration, and a trait's declaration has none
/// either: its value depends on the `Self` type the reader chooses. Both return
/// `None`, so hover shows the declaration instead of a value that would be a
/// guess. A trait *default* is still evaluated, because a body that mentions no
/// parameter produces the same value for every implementation: the evaluator
/// itself fails when the body does mention one, and the caller then shows no
/// value.
fn constant_instance(hir: &Hir, def: DefId) -> Option<Instance> {
    let ctxt = hir.ty_ctxt();
    if hir
        .definitions()
        .get(def)
        .parent
        .is_some_and(|parent| hir.trait_definition(parent).is_some())
    {
        hir.body_of(def)?;
        return Some(Instance::new(def, ctxt.empty_substs()));
    }
    // An implementation constant is declared inside a block, which the
    // parameter record of the constant names as its parent. A trait constant
    // is registered with the trait instead, so only an implementation reaches
    // this point.
    let owner = hir.generics(def)?.parent?;
    if !hir
        .generics(owner)
        .is_some_and(|generics| generics.params.is_empty())
    {
        return None;
    }
    Some(Instance::new(def, ctxt.empty_substs()))
}

fn has_errors(diagnostics: &[seal_diagnostics::Diagnostic], target: Span) -> bool {
    diagnostics.iter().any(|diagnostic| {
        matches!(diagnostic.level(), Level::Bug | Level::Fatal | Level::Error)
            && diagnostic.labels().iter().any(|label| {
                let span = label.span;
                span.file() == target.file() && span.lo() >= target.lo() && span.hi() <= target.hi()
            })
    })
}

/// Renders one evaluated value in source syntax.
fn render(hir: &Hir, interner: &Interner, value: &ConstValue) -> String {
    render_value(hir, interner, value, 0)
}

fn render_value(hir: &Hir, interner: &Interner, value: &ConstValue, depth: u8) -> String {
    if depth > MAX_DEPTH {
        return "…".to_owned();
    }
    match value {
        ConstValue::Int { bits, ty } => {
            if is_pointer_type(hir.ty_ctxt(), *ty) {
                display(hir, interner, *ty)
            } else {
                render_int(hir.ty_ctxt(), *bits, *ty)
            }
        }
        ConstValue::Float { bits, ty } => render_float(hir.ty_ctxt(), *bits, *ty),
        ConstValue::Bool(value) => value.to_string(),
        ConstValue::Char(value) => format!("{value:?}"),
        ConstValue::Unit => "()".to_owned(),
        ConstValue::Tuple(elements) => render_sequence(elements, "(", ")", hir, interner, depth)
            .tap_single_tuple(elements.len()),
        ConstValue::Array(elements) => render_sequence(elements, "[", "]", hir, interner, depth),
        ConstValue::Struct { adt, fields, .. } => {
            let name = adt_name(hir, interner, *adt);
            render_named(&name, fields, hir, interner, depth)
        }
        ConstValue::Union {
            adt, field, value, ..
        } => {
            let name = adt_name(hir, interner, *adt);
            let field = hir_display_name(interner, hir.definitions().get(*field).name);
            format!(
                "{name} {{ {field}: {} }}",
                render_value(hir, interner, value, depth + 1)
            )
        }
        ConstValue::Variant {
            adt,
            variant,
            fields,
            ..
        } => render_variant(hir, interner, *adt, *variant, fields, depth),
        ConstValue::Str { value, .. } => quote(interner, *value),
        ConstValue::RawStr { value, .. } => quote(interner, *value),
        ConstValue::RawStrData { mutable, .. } => {
            if *mutable {
                "*raw mut u8".to_owned()
            } else {
                "*raw u8".to_owned()
            }
        }
        ConstValue::Ref { pointee, kind, .. } => {
            let mutable = if matches!(kind, RefKind::Exclusive) {
                "mut "
            } else {
                ""
            };
            format!("*{mutable}{}", display(hir, interner, *pointee))
        }
        ConstValue::RawPtr {
            pointee, mutable, ..
        } => {
            let mutable = if *mutable { "mut " } else { "" };
            format!("*raw {mutable}{}", display(hir, interner, *pointee))
        }
        ConstValue::Slice { element, .. } => {
            format!("*[{}]", display(hir, interner, *element))
        }
        ConstValue::RawSlice {
            element, mutable, ..
        } => {
            let mutable = if *mutable { "mut " } else { "" };
            format!("*raw {mutable}[{}]", display(hir, interner, *element))
        }
        ConstValue::Dyn { trait_ref, .. } => {
            format!("*dyn {}", render_trait_ref(hir, interner, trait_ref))
        }
        ConstValue::RawDyn {
            trait_ref, mutable, ..
        } => {
            let mutable = if *mutable { "mut " } else { "" };
            format!(
                "*raw {mutable}dyn {}",
                render_trait_ref(hir, interner, trait_ref)
            )
        }
    }
}

fn render_variant(
    hir: &Hir,
    interner: &Interner,
    adt: DefId,
    variant: seal_ty::VariantIdx,
    fields: &[(DefId, ConstValue)],
    depth: u8,
) -> String {
    let ctxt = hir.ty_ctxt();
    let Some(data) = hir.adt(adt) else {
        return "…".to_owned();
    };
    let definition = ctxt.adt(data);
    let Some(variant_data) = definition.variant(variant) else {
        return "…".to_owned();
    };
    let name = format!(
        "{}::{}",
        adt_name(hir, interner, adt),
        hir_display_name(interner, variant_data.name)
    );
    if fields.is_empty() {
        return name;
    }
    if fields.iter().all(|(field, _)| {
        hir_display_name(interner, hir.definitions().get(*field).name)
            .parse::<u32>()
            .is_ok()
    }) {
        let rendered = fields
            .iter()
            .take(MAX_ITEMS)
            .map(|(_, value)| render_value(hir, interner, value, depth + 1))
            .collect::<Vec<_>>();
        let mut rendered = rendered.join(", ");
        if fields.len() > MAX_ITEMS {
            rendered.push_str(", …");
        }
        format!("{name}({rendered})")
    } else {
        render_named(&name, fields, hir, interner, depth)
    }
}

fn render_named(
    name: &str,
    fields: &[(DefId, ConstValue)],
    hir: &Hir,
    interner: &Interner,
    depth: u8,
) -> String {
    if fields.is_empty() {
        return name.to_owned();
    }
    let rendered = fields
        .iter()
        .take(MAX_ITEMS)
        .map(|(field, value)| {
            let field = hir_display_name(interner, hir.definitions().get(*field).name);
            format!("{field}: {}", render_value(hir, interner, value, depth + 1))
        })
        .collect::<Vec<_>>();
    let mut rendered = rendered.join(", ");
    if fields.len() > MAX_ITEMS {
        rendered.push_str(", …");
    }
    format!("{name} {{ {rendered} }}")
}

fn render_sequence(
    elements: &[ConstValue],
    open: &str,
    close: &str,
    hir: &Hir,
    interner: &Interner,
    depth: u8,
) -> String {
    let mut rendered = elements
        .iter()
        .take(MAX_ITEMS)
        .map(|value| render_value(hir, interner, value, depth + 1))
        .collect::<Vec<_>>()
        .join(", ");
    if elements.len() > MAX_ITEMS {
        rendered.push_str(", …");
    }
    format!("{open}{rendered}{close}")
}

fn adt_name(hir: &Hir, interner: &Interner, adt: DefId) -> String {
    hir_display_name(interner, hir.definitions().get(adt).name)
}

fn quote(interner: &Interner, value: seal_symbol::Symbol) -> String {
    format!("{:?}", interner.resolve(value))
}

fn is_pointer_type(ctxt: &TyCtxt, ty: seal_ty::TyId) -> bool {
    matches!(ctxt.kind(ty), TyKind::Ref { .. } | TyKind::RawPtr { .. })
}

fn display(hir: &Hir, interner: &Interner, ty: seal_ty::TyId) -> String {
    hir.ty_ctxt().display_with(ty, interner).to_string()
}

fn render_trait_ref(hir: &Hir, interner: &Interner, reference: &TraitRef) -> String {
    let ctxt = hir.ty_ctxt();
    let data = hir.definitions().get(reference.trait_def);
    let name = hir_display_name(interner, data.name);
    let mut arguments: Vec<String> = ctxt
        .substs_args(reference.args)
        .into_iter()
        .map(|argument| ctxt.display_generic_arg_with(argument, interner))
        .collect();
    for (assoc, ty) in ctxt.bindings_entries(reference.bindings) {
        let assoc = hir_display_name(interner, hir.definitions().get(assoc).name);
        arguments.push(format!("{assoc} = {}", display(hir, interner, ty)));
    }
    if arguments.is_empty() {
        name
    } else {
        format!("{name}<{}>", arguments.join(", "))
    }
}

fn render_int(ctxt: &TyCtxt, bits: u128, ty: seal_ty::TyId) -> String {
    match ctxt.kind(ty) {
        TyKind::Int(int) => {
            let width = int_width(int);
            let value = sign_extend(bits, width);
            value.to_string()
        }
        TyKind::Uint(uint) => {
            let width = uint_width(uint);
            let value = mask(bits, width);
            value.to_string()
        }
        _ => bits.to_string(),
    }
}

fn render_float(ctxt: &TyCtxt, bits: u64, ty: seal_ty::TyId) -> String {
    match ctxt.kind(ty) {
        TyKind::Float(FloatTy::F32) => format!("{:?}", f32::from_bits(bits as u32)),
        TyKind::Float(FloatTy::F64) => format!("{:?}", f64::from_bits(bits)),
        _ => format!("{bits}"),
    }
}

fn int_width(int: IntTy) -> u32 {
    int.bits().map_or(u32::from(POINTER_WIDTH), u32::from)
}

fn uint_width(uint: UintTy) -> u32 {
    uint.bits().map_or(u32::from(POINTER_WIDTH), u32::from)
}

fn mask(bits: u128, width: u32) -> u128 {
    if width >= 128 {
        bits
    } else {
        bits & ((1u128 << width) - 1)
    }
}

fn sign_extend(bits: u128, width: u32) -> i128 {
    if width >= 128 {
        bits as i128
    } else {
        let shift = 128 - width;
        ((bits << shift) as i128) >> shift
    }
}

/// Adds the trailing comma a one-element tuple requires.
trait TupleSuffix {
    fn tap_single_tuple(self, length: usize) -> String;
}

impl TupleSuffix for String {
    fn tap_single_tuple(mut self, length: usize) -> String {
        if length == 1 {
            self.insert(self.len() - 1, ',');
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{mask, sign_extend};

    #[test]
    fn signed_values_keep_their_sign_across_widths() {
        assert_eq!(sign_extend(0xff, 8), -1);
        assert_eq!(sign_extend(0x7f, 8), 127);
        assert_eq!(sign_extend(0xffff_ffff, 32), -1);
        assert_eq!(sign_extend(7, 8), 7);
    }

    #[test]
    fn unsigned_values_truncate_to_their_width() {
        assert_eq!(mask(0x1ff, 8), 0xff);
        assert_eq!(mask(0x1ff, 16), 0x1ff);
        assert_eq!(mask(u128::MAX, 128), u128::MAX);
    }
}

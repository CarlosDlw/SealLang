//! Binding a macro's parameter from its invocation.
//!
//! A bang macro declares exactly one parameter, and the compiler builds its
//! value before the body runs. The parameter is one of two things:
//!
//! - a token handle — `Invocation` or `TokenStream` — which the compiler
//!   builds from the stream it handed out, with no parse: the macro receives
//!   the call's tokens exactly as they were written.
//! - a type that implements `MacroInput`, which the compiler builds by running
//!   the language's parser over those tokens. The implementation is the
//!   author's, and `Parse` supplies it for a type that parses with the
//!   grammar, so an author writes the parser once.
//!
//! The surface named here is the standard library's: the two handle types are
//! declared in `supermacro::invocation` and `supermacro::stream`, and the
//! entry that parses is `supermacro::input::parse_input`. The compiler reads
//! the declarations instead of guessing from a shape, because an author's
//! struct that happens to hold one `usize` is not an invocation.
//!
//! The entry exists for one reason: the compiler holds a handle, not a cursor,
//! and only code compiled into the unit can turn one into the other. The
//! protocol takes the cursor by value, so the entry passes it along instead of
//! handing out a place the callee would have to borrow, and the parse is one
//! ordinary call inside the invocation's unit and budget.

use seal_def::{DefId, ModuleId};
use seal_hir::{Hir, Namespace};
use seal_interp::ConstValue;
use seal_supermacro::Form;
use seal_symbol::{Interner, Symbol};
use seal_ty::{Instance, TyId, TyKind};

/// The standard library's binding surface.
///
/// The declarations are found once per invocation and per definition, by
/// package fact and by path, never by a name a package could shadow: a
/// declaration called `Invocation` in a user's package is that package's.
#[derive(Clone, Copy)]
pub struct Surface {
    /// `supermacro::invocation::Invocation`.
    invocation: DefId,
    /// `supermacro::stream::TokenStream`.
    stream: DefId,
    /// `supermacro::attr::AttributeInput`.
    attribute_input: DefId,
    /// `supermacro::attr::DeriveInput`.
    derive_input: DefId,
    /// `supermacro::input::parse_input`.
    parser: DefId,
}

/// What the compiler does with a definition's parameter.
pub enum Binding {
    /// The parameter receives the invocation's tokens themselves.
    Stream,
    /// The parameter receives the annotated target and the attribute arguments.
    Attribute,
    /// The parameter receives the annotated type, the derive's name, and the
    /// helper attributes the group claimed.
    Derive,
    /// The parameter is built by the language's parser.
    Parsed(Instance),
}

/// Returns the standard library's surface, when the compilation has it.
///
/// `None` means no standard library is part of the compilation, so no
/// definition has a contract the compiler can keep.
pub fn surface(hir: &Hir, interner: &Interner) -> Option<Surface> {
    // The standard library is more than one package (`core` and `std`), and the
    // surface is in exactly one of them: the one that declares the module.
    for package in hir.packages().iter().filter(|package| package.stdlib) {
        let Some(module) = hir.child_module(package.root, interner.intern("supermacro")) else {
            continue;
        };
        let invocation = declared(
            hir,
            module,
            Namespace::Type,
            "invocation",
            "Invocation",
            interner,
        );
        let stream = declared(
            hir,
            module,
            Namespace::Type,
            "stream",
            "TokenStream",
            interner,
        );
        let attribute_input = declared(
            hir,
            module,
            Namespace::Type,
            "attr",
            "AttributeInput",
            interner,
        );
        let derive_input = declared(
            hir,
            module,
            Namespace::Type,
            "attr",
            "DeriveInput",
            interner,
        );
        let parser = declared(
            hir,
            module,
            Namespace::Value,
            "input",
            "parse_input",
            interner,
        );
        if let (
            Some(invocation),
            Some(stream),
            Some(attribute_input),
            Some(derive_input),
            Some(parser),
        ) = (invocation, stream, attribute_input, derive_input, parser)
        {
            return Some(Surface {
                invocation,
                stream,
                attribute_input,
                derive_input,
                parser,
            });
        }
    }
    None
}

/// Returns the declaration of `name` inside `parent::child`.
fn declared(
    hir: &Hir,
    parent: ModuleId,
    namespace: Namespace,
    child: &str,
    name: &str,
    interner: &Interner,
) -> Option<DefId> {
    let module = hir.child_module(parent, child_symbol(interner, child))?;
    hir.module_scope(module)?
        .get(namespace, child_symbol(interner, name))
}

/// Returns the symbol `name` is interned as.
fn child_symbol(interner: &Interner, name: &str) -> Symbol {
    interner.intern(name)
}

/// Returns what the compiler does with `parameter`.
///
/// A handle type receives the invocation's tokens; every other type is parsed
/// by the language, because that is the only way a value of it can be built
/// from tokens.
pub fn binding(hir: &Hir, surface: &Surface, parameter: TyId, form: Form) -> Binding {
    if form == Form::Attribute && is_attribute_input(hir, surface, parameter) {
        return Binding::Attribute;
    }
    if form == Form::Derive && is_handle_of(hir, surface.derive_input, parameter) {
        return Binding::Derive;
    }
    if is_handle(hir, surface, parameter) {
        return Binding::Stream;
    }
    Binding::Parsed(Instance::new(
        surface.parser,
        hir.ty_ctxt().substs(&[parameter]),
    ))
}

/// Returns whether `ty` is the standard library's attribute input.
fn is_attribute_input(hir: &Hir, surface: &Surface, ty: TyId) -> bool {
    is_handle_of(hir, surface.attribute_input, ty)
}

/// Returns whether `ty` is the declaration `def` names.
fn is_handle_of(hir: &Hir, def: DefId, ty: TyId) -> bool {
    let TyKind::Adt { adt, .. } = hir.ty_ctxt().kind(ty) else {
        return false;
    };
    hir.ty_ctxt().adt(adt).def == def
}

/// Returns whether `ty` is one of the two token handles.
fn is_handle(hir: &Hir, surface: &Surface, ty: TyId) -> bool {
    let tcx = hir.ty_ctxt();
    let TyKind::Adt { adt, .. } = tcx.kind(ty) else {
        return false;
    };
    let declaration = tcx.adt(adt);
    declaration.def == surface.invocation || declaration.def == surface.stream
}

/// Builds the value a handle parameter receives from the stream's handle.
///
/// The representation is the standard library's: `TokenStream` holds the
/// number, and `Invocation` holds a stream. `None` means the type is not a
/// handle the compiler recognized, which is an internal invariant: a stream
/// binding is only chosen for one of the two.
pub fn stream_value(
    hir: &Hir,
    surface: &Surface,
    ty: TyId,
    handle: u64,
) -> Option<ConstValue> {
    let tcx = hir.ty_ctxt();
    let TyKind::Adt { adt, args, .. } = tcx.kind(ty) else {
        return None;
    };
    let declaration = tcx.adt(adt);
    let field = *declaration.fields.first()?;
    let value = if declaration.def == surface.stream {
        ConstValue::Int {
            bits: u128::from(handle),
            ty: tcx.substitute(field.ty, args),
        }
    } else if declaration.def == surface.invocation {
        stream_value(hir, surface, tcx.substitute(field.ty, args), handle)?
    } else {
        return None;
    };
    Some(ConstValue::Struct {
        adt: declaration.def,
        args,
        fields: vec![(field.def, value)],
    })
}

/// The four handles an `AttributeInput` binds, in declaration order.
pub struct AttributeInputs {
    /// The handle of the caller's argument stream.
    pub arguments: u64,
    /// The handle of the annotated item's declaration.
    pub target: u64,
    /// The handle of the attribute's span.
    pub span: u64,
    /// The handle of the item's helper declarations.
    pub helpers: u64,
}

/// Builds the `AttributeInput` an attribute macro's parameter receives.
///
/// The fields are the standard library's: the argument stream, the parsed
/// target node, the attribute's span handle, and the helper group the attribute
/// claimed. The compiler reads the field declarations instead of assuming an
/// order, so the type can grow without silently shifting a handle into the
/// wrong field.
pub fn attribute_value(
    hir: &Hir,
    interner: &Interner,
    surface: &Surface,
    ty: TyId,
    inputs: AttributeInputs,
) -> Option<ConstValue> {
    let tcx = hir.ty_ctxt();
    let TyKind::Adt { adt, args, .. } = tcx.kind(ty) else {
        return None;
    };
    let declaration = tcx.adt(adt);
    if declaration.def != surface.attribute_input {
        return None;
    }
    let mut fields = Vec::with_capacity(4);
    for field in &declaration.fields {
        let name = field.name?;
        let spelling = interner.resolve(name);
        let field_ty = tcx.substitute(field.ty, args);
        let value = match spelling {
            "arguments" => stream_value(hir, surface, field_ty, inputs.arguments)?,
            "target" => handle_value(hir, field_ty, inputs.target)?,
            "span" => ConstValue::Int {
                bits: u128::from(inputs.span),
                ty: field_ty,
            },
            "helpers" => ConstValue::Int {
                bits: u128::from(inputs.helpers),
                ty: field_ty,
            },
            _ => return None,
        };
        fields.push((field.def, value));
    }
    if fields.len() != 4 {
        return None;
    }
    Some(ConstValue::Struct {
        adt: declaration.def,
        args,
        fields,
    })
}

/// The four handles a `DeriveInput` binds, in declaration order.
pub struct DeriveInputs {
    /// The handle of the derived item's declaration.
    pub target: u64,
    /// The handle of the item's name.
    pub name: u64,
    /// The handle of the derive's span.
    pub span: u64,
    /// The handle of the item's helper declarations.
    pub helpers: u64,
}

/// Builds the `DeriveInput` a derive macro's parameter receives.
///
/// The fields are the standard library's, read by name: the target node, the
/// name stream, the name's span, and the handle of the helper group the compiler
/// built from the target's source.
pub fn derive_value(
    hir: &Hir,
    interner: &Interner,
    surface: &Surface,
    ty: TyId,
    inputs: DeriveInputs,
) -> Option<ConstValue> {
    let tcx = hir.ty_ctxt();
    let TyKind::Adt { adt, args, .. } = tcx.kind(ty) else {
        return None;
    };
    let declaration = tcx.adt(adt);
    if declaration.def != surface.derive_input {
        return None;
    }
    let mut fields = Vec::with_capacity(4);
    for field in &declaration.fields {
        let spelling = interner.resolve(field.name?);
        let field_ty = tcx.substitute(field.ty, args);
        let value = match spelling {
            "target" => handle_value(hir, field_ty, inputs.target)?,
            "name" => stream_value(hir, surface, field_ty, inputs.name)?,
            "span" => ConstValue::Int {
                bits: u128::from(inputs.span),
                ty: field_ty,
            },
            "helpers" => ConstValue::Int {
                bits: u128::from(inputs.helpers),
                ty: field_ty,
            },
            _ => return None,
        };
        fields.push((field.def, value));
    }
    if fields.len() != 4 {
        return None;
    }
    Some(ConstValue::Struct {
        adt: declaration.def,
        args,
        fields,
    })
}

/// Builds a one-field handle struct, such as `Node`.
///
/// The standard library hides the word inside the struct; the compiler still
/// has to build the value with the declaration's own field id and type.
fn handle_value(hir: &Hir, ty: TyId, handle: u64) -> Option<ConstValue> {
    let tcx = hir.ty_ctxt();
    let TyKind::Adt { adt, args, .. } = tcx.kind(ty) else {
        return None;
    };
    let declaration = tcx.adt(adt);
    let field = *declaration.fields.first()?;
    let field_ty = tcx.substitute(field.ty, args);
    Some(ConstValue::Struct {
        adt: declaration.def,
        args,
        fields: vec![(
            field.def,
            ConstValue::Int {
                bits: u128::from(handle),
                ty: field_ty,
            },
        )],
    })
}

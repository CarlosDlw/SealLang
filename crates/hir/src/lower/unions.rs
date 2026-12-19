//! Native union declaration lowering.
//!
//! A union names its fields like a struct, but every field shares storage. The
//! declaration is rejected before layout when it has no fields or repeats a
//! field name.

use seal_ast::ItemKind;
use seal_def::{DefData, DefKind};
use seal_error_codes as codes;
use seal_hash::FxHashSet;
use seal_ty::FieldDef;

use super::Lowering;

impl Lowering<'_> {
    /// Lowers every union's fields into its reserved aggregate.
    pub(super) fn lower_unions(&mut self) {
        let items = self.union_items.clone();
        for (item, definition) in items {
            if !self.lowered_types.insert(definition) {
                continue;
            }
            self.enter_unit(item.unit);
            let item_id = item.id;
            let (declaration, span) = {
                let item = self.ast.item(item_id);
                let ItemKind::Union(declaration) = &item.kind else {
                    continue;
                };
                (declaration.clone(), item.span)
            };

            if declaration.fields.is_empty() {
                self.error(
                    codes::E2110,
                    span,
                    format!(
                        "the union `{}` declares no fields",
                        self.interner.resolve(declaration.name)
                    ),
                )
                .help("declare at least one named field")
                .emit();
            }

            let levels = self.push_generic_scope(definition);
            let mut fields = Vec::with_capacity(declaration.fields.len());
            let mut names = FxHashSet::default();
            for field_id in &declaration.fields {
                let (name, name_span, ty, field_span, visibility, docs) = {
                    let field = self.ast.field(*field_id);
                    (
                        field.name,
                        field.name_span,
                        field.ty,
                        field.span,
                        field.visibility,
                        field.docs,
                    )
                };
                let deprecated = self.field_deprecation(*field_id);
                let ty = self.lower_type(ty);
                if !names.insert(name) {
                    self.error(
                        codes::E2006,
                        name_span,
                        format!(
                            "the field `{}` is declared twice",
                            self.interner.resolve(name)
                        ),
                    )
                    .secondary(span, "in this union")
                    .help("rename or remove one of the fields")
                    .emit();
                    continue;
                }
                let field_def = self.define_field(
                    visibility,
                    DefData::new(
                        DefKind::Field,
                        name,
                        name_span,
                        field_span,
                        Some(definition),
                        false,
                    ),
                );
                self.hir_mut()
                    .definitions_mut()
                    .set_doc_span(field_def, docs);
                self.hir_mut()
                    .definitions_mut()
                    .set_deprecated(field_def, deprecated);
                self.attach_field_attributes(field_def, *field_id);
                fields.push(FieldDef {
                    def: field_def,
                    name: Some(name),
                    ty,
                });
            }

            self.pop_generic_scope(levels);
            let types: Vec<seal_ty::TyId> = fields.iter().map(|field| field.ty).collect();
            self.check_region_parameters_used(definition, &types);
            let adt = self
                .hir
                .adt(definition)
                .expect("every union definition reserves an aggregate");
            self.hir.ty_ctxt().fill_adt(adt, fields);
        }
    }

    /// Rejects union fields whose type may run a destructor.
    ///
    /// A union has no drop order over its fields and no tag at drop time, so a
    /// field with drop glue would have no safe history. The check runs after
    /// `impl Drop` is registered: only then does a nominal field type report
    /// its destructor, directly or through one of its own fields.
    pub(super) fn validate_union_field_drops(&mut self) {
        let items = self.union_items.clone();
        for (item, definition) in items {
            self.enter_unit(item.unit);
            let Some(adt) = self.hir.adt(definition) else {
                continue;
            };
            let environment = self.hir.param_env(definition);
            let fields = self.hir.ty_ctxt().adt(adt).fields.clone();
            for (index, field) in fields.iter().enumerate() {
                if !self.hir.ty_ctxt().needs_drop_with(field.ty, &environment) {
                    continue;
                }
                let field_data = self.hir.definitions().get(field.def);
                let field_span = field_data.span;
                let field_name = field
                    .name
                    .map(|name| self.interner.resolve(name))
                    .unwrap_or("<unnamed>");
                let ty = self
                    .hir
                    .ty_ctxt()
                    .display_with(field.ty, &self.interner)
                    .to_string();
                self.error(
                    codes::E2112,
                    field_span,
                    format!(
                        "the union field `{field_name}` has type `{ty}`, which may run a destructor"
                    ),
                )
                .help("use a dropless type or constrain the type parameter with `Copy`")
                .emit();
                let error = self.hir.ty_ctxt().error_ty();
                self.hir.ty_ctxt().set_field_ty(adt, index, error);
            }
        }
    }
}

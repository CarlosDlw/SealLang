//! Struct declaration lowering.

use seal_ast::ItemKind;
use seal_def::{DefData, DefKind};
use seal_error_codes as codes;
use seal_hash::FxHashSet;
use seal_ty::FieldDef;

use super::Lowering;

impl Lowering<'_> {
    /// Lowers every struct's fields into its reserved aggregate.
    pub(super) fn lower_structs(&mut self) {
        let items = self.struct_items.clone();
        for (item, definition) in items {
            if !self.lowered_types.insert(definition) {
                continue;
            }
            self.enter_unit(item.unit);
            let item_id = item.id;
            let (declaration, span) = {
                let item = self.ast.item(item_id);
                let ItemKind::Struct(declaration) = &item.kind else {
                    continue;
                };
                (declaration.clone(), item.span)
            };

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
                    .secondary(span, "in this struct")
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
                .expect("every struct definition reserves an aggregate");
            self.hir.ty_ctxt().fill_adt(adt, fields);
        }
    }
}

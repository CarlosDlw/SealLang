use seal_ast::{TypeId, TypeKind};

use super::Collector;
use crate::kind::NodeKind;

impl Collector<'_> {
    pub(super) fn walk_type(&mut self, id: TypeId) {
        let ty = self.ast.ty(id);
        let detail = match &ty.kind {
            TypeKind::Primitive(_) => "primitive",
            TypeKind::Pointer { .. } => "pointer",
            TypeKind::RawPointer { .. } => "raw pointer",
            TypeKind::Path(_) => "path",
            TypeKind::PathMulti { .. } => "multi path",
            TypeKind::QualifiedPath { .. } => "projection",
            TypeKind::Dyn(_) => "dyn",
            TypeKind::Tuple(_) => "tuple",
            TypeKind::Array { .. } => "array",
            TypeKind::Slice { .. } => "slice",
            TypeKind::FnPtr { .. } => "function pointer",
            TypeKind::FnSig { .. } => "function signature",
            TypeKind::MacroCall(_) => "macro call",
            TypeKind::Error => "error",
        };
        let detail = self.detail(detail);
        self.push(
            Some(seal_ast::ExtentKey::Type(id)),
            NodeKind::Type,
            detail,
            ty.span,
            false,
        );
        match &ty.kind {
            TypeKind::Pointer { pointee, .. }
            | TypeKind::RawPointer { pointee, .. }
            | TypeKind::Slice { element: pointee } => self.walk_type(*pointee),
            TypeKind::Array {
                element, length, ..
            } => {
                self.walk_type(*element);
                self.walk_expr(*length);
            }
            TypeKind::Path(path) => {
                if let Some(args) = &path.args {
                    self.walk_generic_args(args);
                }
            }
            TypeKind::Dyn(path) => {
                if let Some(args) = &path.args {
                    self.walk_generic_args(args);
                }
            }
            TypeKind::Tuple(elements) => {
                for element in elements {
                    self.walk_type(*element);
                }
            }
            TypeKind::FnPtr { params, ret, .. } | TypeKind::FnSig { params, ret, .. } => {
                for param in params {
                    self.walk_type(*param);
                }
                if let Some(ret) = ret {
                    self.walk_type(*ret);
                }
            }
            TypeKind::PathMulti { args, segments, .. } => {
                if let Some(args) = args {
                    self.walk_generic_args(args);
                }
                for segment in segments {
                    if let Some(args) = &segment.args {
                        self.walk_generic_args(args);
                    }
                }
            }
            TypeKind::QualifiedPath {
                self_ty,
                trait_path,
                args,
                ..
            } => {
                self.walk_type(*self_ty);
                self.walk_trait_path(trait_path);
                if let Some(args) = args {
                    self.walk_generic_args(args);
                }
            }
            TypeKind::Primitive(_) | TypeKind::MacroCall(_) | TypeKind::Error => {}
        }
    }
}

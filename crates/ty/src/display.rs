//! Rendering types in source syntax.

use std::fmt;

use seal_symbol::Interner;

use crate::const_arg::{ConstArg, ConstScalar, GenericArg};
use crate::ctxt::TyCtxt;
use crate::id::{BindingsId, SubstsId, TyId};
use crate::kind::TyKind;
use crate::region::{RegionKind, RegionList};

impl TyCtxt {
    /// Returns a display adapter that renders `ty` in Seal syntax.
    ///
    /// Inference variables render as `?T0`, `?T1`, and so on; callers that have
    /// an [`InferCtxt`](crate::InferCtxt) should resolve the type first so the
    /// diagnostic shows what the variable was bound to.
    pub fn display(&self, ty: TyId) -> TyDisplay<'_> {
        TyDisplay {
            ctxt: self,
            ty,
            interner: None,
        }
    }

    /// Returns a display adapter that resolves aggregate names.
    ///
    /// Types are interned without their names, so rendering a struct as the
    /// user wrote it requires the interner that owns the symbol.
    pub fn display_with<'a>(&'a self, ty: TyId, interner: &'a Interner) -> TyDisplay<'a> {
        TyDisplay {
            ctxt: self,
            ty,
            interner: Some(interner),
        }
    }

    /// Renders one generic argument (type or const) in source syntax.
    pub fn display_generic_arg_with(&self, argument: GenericArg, interner: &Interner) -> String {
        let display = TyDisplay {
            ctxt: self,
            ty: self.error_ty(),
            interner: Some(interner),
        };
        match argument {
            GenericArg::Type(ty) => display.display(ty).to_string(),
            GenericArg::Const(value) => display.display_const(value),
        }
    }
}

/// A type rendered in Seal syntax.
#[derive(Clone, Copy, Debug)]
pub struct TyDisplay<'a> {
    ctxt: &'a TyCtxt,
    ty: TyId,
    interner: Option<&'a Interner>,
}

impl fmt::Display for TyDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.ctxt.kind(self.ty) {
            TyKind::Bool => f.write_str("bool"),
            TyKind::Char => f.write_str("char"),
            TyKind::Str => f.write_str("str"),
            TyKind::Slice { element } => write!(f, "[{}]", self.display(element)),
            TyKind::Int(int) => fmt::Display::fmt(&int, f),
            TyKind::Uint(uint) => fmt::Display::fmt(&uint, f),
            TyKind::Float(float) => fmt::Display::fmt(&float, f),
            TyKind::Ref {
                kind,
                region,
                pointee,
            } => {
                f.write_str(kind.prefix())?;
                self.write_region(f, region)?;
                if !region.is_erased() {
                    f.write_str(" ")?;
                }
                write!(f, "{}", self.display(pointee))
            }
            TyKind::RawPtr { kind, pointee } => {
                write!(f, "{}{}", kind.prefix(), self.display(pointee))
            }
            TyKind::Array { element, length } => {
                write!(
                    f,
                    "[{}; {}]",
                    self.display(element),
                    self.display_const(length)
                )
            }
            TyKind::Opaque { name, .. } => match self.interner {
                Some(interner) => f.write_str(interner.resolve(name)),
                None => f.write_str("<opaque>"),
            },
            TyKind::Adt { adt, args, regions } => {
                match self.interner {
                    Some(interner) => f.write_str(interner.resolve(self.ctxt.adt(adt).name))?,
                    None => write!(f, "<struct#{}>", adt.index())?,
                }
                self.write_arguments(f, regions, args, BindingsId::EMPTY)
            }
            TyKind::Dyn {
                trait_def,
                args,
                bindings,
                regions,
                region,
            } => {
                f.write_str("dyn ")?;
                match (self.ctxt.trait_def(trait_def), self.interner) {
                    (Some(definition), Some(interner)) => {
                        f.write_str(interner.resolve(definition.name))?
                    }
                    _ => write!(f, "<trait#{}>", trait_def.index())?,
                }
                self.write_arguments(f, regions, args, bindings)?;
                if !region.is_erased() {
                    f.write_str(" + ")?;
                    self.write_region(f, region)?;
                }
                Ok(())
            }
            TyKind::Projection {
                assoc,
                self_ty,
                args,
            } => {
                write!(f, "<{} as ", self.display(self_ty))?;
                let trait_def = self.ctxt.assoc_type_trait(assoc);
                match (
                    trait_def.and_then(|def| self.ctxt.trait_def(def)),
                    self.interner,
                ) {
                    (Some(definition), Some(interner)) => {
                        f.write_str(interner.resolve(definition.name))?
                    }
                    (_, _) => match trait_def {
                        Some(def) => write!(f, "<trait#{}>", def.index())?,
                        None => f.write_str("<trait>")?,
                    },
                }
                self.write_arguments(f, self.ctxt.empty_region_list(), args, BindingsId::EMPTY)?;
                f.write_str(">::")?;
                match (self.ctxt.assoc_type_def(assoc), self.interner) {
                    (Some(declaration), Some(interner)) => {
                        f.write_str(interner.resolve(declaration.name))
                    }
                    (Some(_), None) => write!(f, "<assoc#{}>", assoc.index()),
                    (None, _) => write!(f, "<assoc#{}>", assoc.index()),
                }
            }
            TyKind::Param(param) => {
                let data = self.ctxt.param_data(param);
                match self.interner {
                    Some(interner) => f.write_str(interner.resolve(data.name)),
                    None => write!(f, "?P{}", data.index),
                }
            }
            TyKind::Tuple(tuple) => {
                let elements = self.ctxt.tuple_elements(tuple);
                f.write_str("(")?;
                for (index, element) in elements.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}", self.display(*element))?;
                }
                if elements.len() == 1 {
                    f.write_str(",")?;
                }
                f.write_str(")")
            }
            TyKind::FnSig(id) => {
                let signature = self.ctxt.fn_sig(id);
                write!(f, "extern \"{}\" func(", signature.abi.as_str())?;
                for (index, parameter) in signature.params.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}", self.display(*parameter))?;
                }
                if signature.variadic {
                    if !signature.params.is_empty() {
                        f.write_str(", ")?;
                    }
                    f.write_str("...")?;
                }
                f.write_str(")")?;
                if !matches!(self.ctxt.kind(signature.ret), TyKind::Unit) {
                    write!(f, " -> {}", self.display(signature.ret))?;
                }
                Ok(())
            }
            TyKind::FnPtr(id) => {
                let definition = self.ctxt.fn_ptr_def(id);
                if definition.is_unsafe {
                    f.write_str("unsafe ")?;
                }
                f.write_str("func(")?;
                for (index, parameter) in definition.params.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}", self.display(*parameter))?;
                }
                f.write_str(")")?;
                if !matches!(self.ctxt.kind(definition.ret), TyKind::Unit) {
                    write!(f, " -> {}", self.display(definition.ret))?;
                }
                Ok(())
            }
            TyKind::Unit => f.write_str("()"),
            TyKind::Never => f.write_str("!"),
            TyKind::Error => f.write_str("<error>"),
            TyKind::Infer(var) => write!(f, "?T{}", var.index()),
        }
    }
}

fn sign_extend(bits: u128, width: u16) -> u128 {
    if width >= 128 {
        return bits;
    }
    let shift = 128 - width;
    ((bits << shift) as i128 >> shift) as u128
}

impl TyDisplay<'_> {
    fn display(&self, ty: TyId) -> TyDisplay<'_> {
        TyDisplay {
            ctxt: self.ctxt,
            ty,
            interner: self.interner,
        }
    }

    /// Renders one const generic argument in source spelling.
    fn display_const(&self, argument: ConstArg) -> String {
        match argument {
            ConstArg::Param(param) => {
                let data = self.ctxt.const_param_data(param);
                match self.interner {
                    Some(interner) => interner.resolve(data.name).to_owned(),
                    None => format!("?C{}", data.index),
                }
            }
            ConstArg::Value { ty, value } => match (self.ctxt.kind(ty), value) {
                (TyKind::Bool, ConstScalar::Bool(value)) => value.to_string(),
                (TyKind::Char, ConstScalar::Char(value)) => format!("{value:?}"),
                (TyKind::Int(int), ConstScalar::Int(bits)) => {
                    let width = int.bits().unwrap_or(u16::from(self.ctxt.pointer_width()));
                    let signed = sign_extend(bits, width) as i128;
                    signed.to_string()
                }
                (_, ConstScalar::Int(bits)) => bits.to_string(),
                (_, ConstScalar::Bool(value)) => value.to_string(),
                (_, ConstScalar::Char(value)) => format!("{value:?}"),
            },
            ConstArg::Unevaluated { def, .. } => match self.ctxt.const_expr_text(def) {
                Some(text) => format!("{{{text}}}"),
                None => "{const}".to_owned(),
            },
            ConstArg::Hole { .. } => "_".to_owned(),
            ConstArg::Infer(var) => format!("?C{}", var.index()),
            ConstArg::Error => "<error>".to_owned(),
        }
    }

    /// Writes one region in source spelling, without a trailing space.
    ///
    /// An erased region writes nothing: the reference keeps the spelling it had
    /// before annotations existed, and `*i32` never becomes `*'_ i32`.
    fn write_region(&self, f: &mut fmt::Formatter<'_>, region: RegionKind) -> fmt::Result {
        match region {
            RegionKind::Erased => Ok(()),
            RegionKind::Static => f.write_str("'static"),
            RegionKind::Infer(_) => f.write_str("'_"),
            RegionKind::Param(param) => match self.interner {
                Some(interner) => write!(f, "'{}", interner.resolve(param.name)),
                None => write!(f, "'r{}", param.index),
            },
        }
    }

    /// Writes `<regions, args, Name = Type>` when the list is non-empty.
    ///
    /// Regions come first, in declaration order, then the type arguments, then
    /// every binding in the canonical order of the binding list. A list with
    /// none renders nothing, so a non-generic trait keeps its bare name.
    fn write_arguments(
        &self,
        f: &mut fmt::Formatter<'_>,
        regions: RegionList,
        args: SubstsId,
        bindings: BindingsId,
    ) -> fmt::Result {
        let region_items = self.ctxt.region_list_items(regions);
        let arguments = self.ctxt.substs_args(args);
        let entries = self.ctxt.bindings_entries(bindings);
        if region_items.is_empty() && arguments.is_empty() && entries.is_empty() {
            return Ok(());
        }
        f.write_str("<")?;
        let mut first = true;
        for region in region_items {
            if !first {
                f.write_str(", ")?;
            }
            first = false;
            self.write_region(f, region)?;
        }
        for argument in arguments {
            if !first {
                f.write_str(", ")?;
            }
            first = false;
            match argument {
                GenericArg::Type(ty) => write!(f, "{}", self.display(ty))?,
                GenericArg::Const(value) => write!(f, "{}", self.display_const(value))?,
            }
        }
        for (assoc, ty) in entries {
            if !first {
                f.write_str(", ")?;
            }
            first = false;
            match (self.ctxt.assoc_type_def(assoc), self.interner) {
                (Some(declaration), Some(interner)) => {
                    f.write_str(interner.resolve(declaration.name))?
                }
                _ => write!(f, "<assoc#{}>", assoc.index())?,
            }
            write!(f, " = {}", self.display(ty))?;
        }
        f.write_str(">")
    }
}

#[cfg(test)]
mod tests {
    use seal_def::DefId;
    use seal_symbol::Interner;

    use crate::generics::{AssocTypeDef, GenericParamDef, Generics, TraitDef};
    use crate::kind::{FloatTy, IntTy, UintTy};
    use crate::{InferCtxt, TyCtxt, TyId};

    #[test]
    fn scalars_render_as_written_in_the_source() {
        let ctxt = TyCtxt::new();
        let cases = [
            (ctxt.int_ty(IntTy::I32), "i32"),
            (ctxt.int_ty(IntTy::Isize), "isize"),
            (ctxt.uint_ty(UintTy::U8), "u8"),
            (ctxt.uint_ty(UintTy::Usize), "usize"),
            (ctxt.float_ty(FloatTy::F64), "f64"),
            (ctxt.bool_ty(), "bool"),
            (ctxt.char_ty(), "char"),
            (ctxt.str_ty(), "str"),
            (ctxt.unit_ty(), "()"),
            (ctxt.never_ty(), "!"),
            (ctxt.error_ty(), "<error>"),
        ];
        for (ty, expected) in cases {
            assert_eq!(ctxt.display(ty).to_string(), expected);
        }
    }

    #[test]
    fn references_nest_with_the_source_syntax() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let pointer = ctxt.ref_ty(int);
        assert_eq!(ctxt.display(pointer).to_string(), "*i32");
        let pointer = ctxt.ref_ty(pointer);
        assert_eq!(ctxt.display(pointer).to_string(), "**i32");
    }

    #[test]
    fn exclusive_references_render_with_mut() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let exclusive = ctxt.mut_ref_ty(int);
        assert_eq!(ctxt.display(exclusive).to_string(), "*mut i32");
        let shared = ctxt.ref_ty(exclusive);
        assert_eq!(ctxt.display(shared).to_string(), "**mut i32");
    }

    #[test]
    fn raw_pointers_render_with_their_own_prefix() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        assert_eq!(ctxt.display(ctxt.raw_ptr_ty(int)).to_string(), "*raw i32");
        assert_eq!(
            ctxt.display(ctxt.raw_mut_ptr_ty(int)).to_string(),
            "*raw mut i32"
        );
        assert_eq!(
            ctxt.display(ctxt.raw_mut_ptr_ty(ctxt.raw_ptr_ty(int)))
                .to_string(),
            "*raw mut *raw i32"
        );
    }

    #[test]
    fn an_unresolved_variable_shows_its_index() {
        let ctxt = TyCtxt::new();
        let mut infer = InferCtxt::new();
        let first = infer.fresh_ty_var(&ctxt);
        let second = infer.fresh_ty_var(&ctxt);
        assert_eq!(ctxt.display(first).to_string(), "?T0");
        assert_eq!(ctxt.display(second).to_string(), "?T1");
    }

    #[test]
    fn slices_render_with_their_element() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        assert_eq!(ctxt.display(ctxt.slice_ty(int)).to_string(), "[i32]");
        assert_eq!(
            ctxt.display(ctxt.ref_ty(ctxt.slice_ty(int))).to_string(),
            "*[i32]"
        );
    }

    #[test]
    fn dyn_display_names_trait_and_arguments() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let def = DefId::from_u32(0).expect("small definition");
        let self_param = ctxt.push_param(def, def, 0, interner.intern("Self"));
        let argument = ctxt.push_param(
            DefId::from_u32(1).expect("small definition"),
            def,
            1,
            interner.intern("T"),
        );
        ctxt.insert_trait_def(TraitDef::new(
            def,
            interner.intern("Convert"),
            Generics::new(
                def,
                None,
                vec![
                    GenericParamDef::new(def, self_param, interner.intern("Self"), 0).as_self(),
                    GenericParamDef::new(
                        DefId::from_u32(1).expect("small definition"),
                        argument,
                        interner.intern("T"),
                        1,
                    ),
                ],
            ),
            Vec::new(),
            Vec::new(),
        ));

        let dyn_ty = ctxt.dyn_ty(def, ctxt.substs(&[ctxt.int_ty(IntTy::I32)]));
        assert_eq!(
            ctxt.display_with(dyn_ty, &interner).to_string(),
            "dyn Convert<i32>"
        );
        let bare = ctxt.dyn_ty(def, ctxt.substs(&[ctxt.bool_ty()]));
        assert_eq!(
            ctxt.display_with(bare, &interner).to_string(),
            "dyn Convert<bool>"
        );
    }

    #[test]
    fn tuples_render_with_source_syntax_and_a_trailing_comma() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let bool_ty = ctxt.bool_ty();
        assert_eq!(
            ctxt.display(ctxt.tuple_ty(&[int, bool_ty])).to_string(),
            "(i32, bool)"
        );
        assert_eq!(ctxt.display(ctxt.tuple_ty(&[int])).to_string(), "(i32,)");
        assert_eq!(ctxt.display(ctxt.tuple_ty(&[])).to_string(), "()");
    }

    #[test]
    fn function_pointers_render_with_their_signature() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let boolean = ctxt.bool_ty();
        let unit = ctxt.unit_ty();
        let plain = ctxt.fn_ptr_ty(crate::FnPtrDef {
            params: vec![int, boolean],
            ret: int,
            is_unsafe: false,
        });
        assert_eq!(ctxt.display(plain).to_string(), "func(i32, bool) -> i32");
        let unit_result = ctxt.fn_ptr_ty(crate::FnPtrDef {
            params: Vec::new(),
            ret: unit,
            is_unsafe: false,
        });
        assert_eq!(ctxt.display(unit_result).to_string(), "func()");
        let unsafe_pointer = ctxt.fn_ptr_ty(crate::FnPtrDef {
            params: vec![int],
            ret: unit,
            is_unsafe: true,
        });
        assert_eq!(ctxt.display(unsafe_pointer).to_string(), "unsafe func(i32)");
    }

    #[test]
    fn arrays_render_with_their_element_and_length() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        assert_eq!(ctxt.display(ctxt.array_ty(int, 4)).to_string(), "[i32; 4]");
        assert_eq!(
            ctxt.display(ctxt.array_ty(ctxt.array_ty(int, 2), 3))
                .to_string(),
            "[[i32; 2]; 3]"
        );
    }

    /// Declares `trait Convert<T> { type Item; }` and returns the trait, the
    /// associated type, and the path's `Self` parameter type.
    fn assoc_trait(ctxt: &TyCtxt, interner: &Interner) -> (DefId, DefId, TyId) {
        let owner = DefId::from_u32(700).expect("small definition");
        let self_param = ctxt.push_param(
            DefId::from_u32(701).expect("small definition"),
            owner,
            0,
            interner.intern("Self"),
        );
        let argument = ctxt.push_param(
            DefId::from_u32(702).expect("small definition"),
            owner,
            1,
            interner.intern("T"),
        );
        let assoc = DefId::from_u32(703).expect("small definition");
        let assoc_generics = Generics::new(assoc, Some(owner), Vec::new());
        ctxt.insert_generics(assoc_generics.clone());
        ctxt.insert_trait_def(
            TraitDef::new(
                owner,
                interner.intern("Convert"),
                Generics::new(
                    owner,
                    None,
                    vec![
                        GenericParamDef::new(
                            DefId::from_u32(701).expect("small definition"),
                            self_param,
                            interner.intern("Self"),
                            0,
                        )
                        .as_self(),
                        GenericParamDef::new(
                            DefId::from_u32(702).expect("small definition"),
                            argument,
                            interner.intern("T"),
                            1,
                        ),
                    ],
                ),
                Vec::new(),
                Vec::new(),
            )
            .with_assoc_types(vec![AssocTypeDef::new(
                assoc,
                interner.intern("Item"),
                assoc_generics,
            )]),
        );
        (owner, assoc, ctxt.param_ty(self_param))
    }

    #[test]
    fn projections_render_as_qualified_paths() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (_, assoc, self_ty) = assoc_trait(&ctxt, &interner);
        let int = ctxt.int_ty(IntTy::I32);
        let uint = ctxt.uint_ty(UintTy::U8);

        let concrete = ctxt.projection_ty(assoc, int, ctxt.substs(&[uint]));
        assert_eq!(
            ctxt.display_with(concrete, &interner).to_string(),
            "<i32 as Convert<u8>>::Item"
        );

        let self_rooted = ctxt.projection_ty(assoc, self_ty, ctxt.substs(&[uint]));
        assert_eq!(
            ctxt.display_with(self_rooted, &interner).to_string(),
            "<Self as Convert<u8>>::Item"
        );

        let no_arguments = ctxt.projection_ty(assoc, int, ctxt.empty_substs());
        assert_eq!(
            ctxt.display_with(no_arguments, &interner).to_string(),
            "<i32 as Convert>::Item"
        );
    }

    #[test]
    fn trait_objects_render_their_bindings() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (trait_def, assoc, _) = assoc_trait(&ctxt, &interner);
        let uint = ctxt.uint_ty(UintTy::U8);
        let bool_ty = ctxt.bool_ty();
        let object = ctxt.dyn_ty_with(
            trait_def,
            ctxt.substs(&[uint]),
            ctxt.bindings(&[(assoc, bool_ty)]),
        );
        assert_eq!(
            ctxt.display_with(object, &interner).to_string(),
            "dyn Convert<u8, Item = bool>"
        );

        let bare = ctxt.dyn_ty(trait_def, ctxt.substs(&[uint]));
        assert_eq!(
            ctxt.display_with(bare, &interner).to_string(),
            "dyn Convert<u8>"
        );
    }
}

//! Structural owning-unsizing plan tests.

use seal_def::DefId;
use seal_symbol::Interner;

use super::{CoerceUnsizeError, TyCtxt, UnsizeTerminal};
use crate::Sizedness;
use crate::adt::{AdtKind, FieldDef};
use crate::id::{AdtId, TyId};
use crate::kind::{IntTy, RawPtrKind};

fn def(index: u32) -> DefId {
    DefId::from_u32(index).expect("test definitions are small")
}

struct Fixture {
    ctxt: TyCtxt,
    interner: Interner,
}

impl Fixture {
    fn new() -> Self {
        Self {
            ctxt: TyCtxt::new(),
            interner: Interner::new(),
        }
    }

    /// Builds `Ptr<T: ?Sized> { value: &T }` and returns the aggregate and its
    /// parameter type.
    fn pointer_wrapper(&self, base: u32) -> (AdtId, TyId) {
        let (adt, param_ty) = self.generic_struct(base, "Ptr", Sizedness::MaybeUnsized);
        self.fill(
            adt,
            vec![self.field(base + 2, "value", self.ctxt.ref_ty(param_ty))],
        );
        (adt, param_ty)
    }

    /// Builds `Owner<T> { ptr: Ptr<T> }` with one changed field at index zero.
    fn owner_wrapper(&self, base: u32, ptr: AdtId) -> (AdtId, TyId) {
        let (adt, param_ty) = self.generic_struct(base, "Owner", Sizedness::MaybeUnsized);
        let inner = self.ctxt.adt_ty_with(ptr, self.ctxt.substs(&[param_ty]));
        self.fill(adt, vec![self.field(base + 2, "ptr", inner)]);
        (adt, param_ty)
    }

    /// Builds `Sibling<T> { head: i32, value: &T }`.
    fn sibling_wrapper(&self, base: u32) -> (AdtId, TyId) {
        let (adt, param_ty) = self.generic_struct(base, "Sibling", Sizedness::MaybeUnsized);
        self.fill(
            adt,
            vec![
                self.field(base + 2, "head", self.ctxt.int_ty(IntTy::I32)),
                self.field(base + 3, "value", self.ctxt.ref_ty(param_ty)),
            ],
        );
        (adt, param_ty)
    }

    /// Builds `TwoPointers<T> { first: Ptr<T>, second: &T }`; both fields change
    /// when `T` changes, which violates the single-changed-field rule.
    fn two_pointer_fields(&self, base: u32, ptr: AdtId) -> (AdtId, TyId) {
        let (adt, param_ty) = self.generic_struct(base, "TwoPointers", Sizedness::MaybeUnsized);
        let first = self.ctxt.adt_ty_with(ptr, self.ctxt.substs(&[param_ty]));
        self.fill(
            adt,
            vec![
                self.field(base + 2, "first", first),
                self.field(base + 3, "second", self.ctxt.ref_ty(param_ty)),
            ],
        );
        (adt, param_ty)
    }

    /// Builds `SliceBox<T: ?Sized> { head: i32, tail: T }` for custom-DST
    /// terminal tests.
    fn slice_box(&self, base: u32) -> (AdtId, TyId) {
        let (adt, param_ty) = self.generic_struct(base, "SliceBox", Sizedness::MaybeUnsized);
        self.fill(
            adt,
            vec![
                self.field(base + 2, "head", self.ctxt.int_ty(IntTy::I32)),
                self.field(base + 3, "tail", param_ty),
            ],
        );
        (adt, param_ty)
    }

    /// Builds `Wrap<T: Sized> { value: T }` for deep-path tests.
    fn sized_wrapper(&self, base: u32) -> (AdtId, TyId) {
        let (adt, param_ty) = self.generic_struct(base, "Wrap", Sizedness::Sized);
        self.fill(adt, vec![self.field(base + 2, "value", param_ty)]);
        (adt, param_ty)
    }

    /// Builds `Loop<T> { next: Loop<T> }` so the changed-field pair repeats.
    fn looping_wrapper(&self, base: u32) -> (AdtId, TyId) {
        let (adt, param_ty) = self.generic_struct(base, "Loop", Sizedness::Sized);
        let next = self.ctxt.adt_ty_with(adt, self.ctxt.substs(&[param_ty]));
        self.fill(adt, vec![self.field(base + 2, "next", next)]);
        (adt, param_ty)
    }

    /// Builds `Slot<T: Sized> { value: T }` for raw-pointer kind tests.
    fn slot_wrapper(&self, base: u32) -> (AdtId, TyId) {
        let (adt, param_ty) = self.generic_struct(base, "Slot", Sizedness::Sized);
        self.fill(adt, vec![self.field(base + 2, "value", param_ty)]);
        (adt, param_ty)
    }

    /// Builds `RawPtr<T: ?Sized> { value: *mut T }`.
    fn mutable_raw_wrapper(&self, base: u32) -> (AdtId, TyId) {
        let (adt, param_ty) = self.generic_struct(base, "RawPtr", Sizedness::MaybeUnsized);
        self.fill(
            adt,
            vec![self.field(
                base + 2,
                "value",
                self.ctxt.raw_ptr_ty_with(RawPtrKind::Mut, param_ty),
            )],
        );
        (adt, param_ty)
    }

    fn generic_struct(&self, base: u32, name: &str, sizedness: Sizedness) -> (AdtId, TyId) {
        let owner = def(base);
        let adt = self
            .ctxt
            .push_adt(owner, self.interner.intern(name), AdtKind::Struct);
        self.ctxt.set_generic_count(adt, 1);
        let param = self
            .ctxt
            .push_param(def(base + 1), owner, 0, self.interner.intern("T"));
        self.ctxt.set_param_sizedness(param, sizedness);
        (adt, self.ctxt.param_ty(param))
    }

    fn fill(&self, adt: AdtId, fields: Vec<FieldDef>) {
        self.ctxt.fill_adt(adt, fields);
    }

    fn field(&self, def: u32, name: &str, ty: TyId) -> FieldDef {
        FieldDef {
            def: seal_def::DefId::from_u32(def).expect("test definitions are small"),
            name: Some(self.interner.intern(name)),
            ty,
        }
    }

    fn applied(&self, adt: AdtId, argument: TyId) -> TyId {
        self.ctxt.adt_ty_with(adt, self.ctxt.substs(&[argument]))
    }

    fn array(&self) -> TyId {
        self.ctxt.array_ty(self.ctxt.int_ty(IntTy::I32), 3)
    }

    fn slice(&self) -> TyId {
        self.ctxt.slice_ty(self.ctxt.int_ty(IntTy::I32))
    }
}

fn array_length(fixture: &Fixture, terminal: UnsizeTerminal) -> u64 {
    match terminal {
        UnsizeTerminal::ArrayToSlice { length } => fixture
            .ctxt
            .const_to_u64(length)
            .expect("the array length is concrete"),
        other => panic!("expected an array-to-slice terminal, got {other:?}"),
    }
}

#[test]
fn a_direct_pointer_wrapper_has_one_changed_field() {
    let fixture = Fixture::new();
    let (ptr, _) = fixture.pointer_wrapper(0);
    let source = fixture.applied(ptr, fixture.array());
    let target = fixture.applied(ptr, fixture.slice());

    let plan = fixture
        .ctxt
        .coerce_unsized_plan(source, target)
        .expect("the same pointer wrapper unsizes");
    assert_eq!(plan.path, vec![0]);
    assert_eq!(array_length(&fixture, plan.terminal), 3);
}

#[test]
fn a_two_level_wrapper_reports_the_full_field_path() {
    let fixture = Fixture::new();
    let (ptr, _) = fixture.pointer_wrapper(0);
    let (owner, _) = fixture.owner_wrapper(10, ptr);
    let source = fixture.applied(owner, fixture.array());
    let target = fixture.applied(owner, fixture.slice());

    let plan = fixture
        .ctxt
        .coerce_unsized_plan(source, target)
        .expect("a nested wrapper unsizes");
    assert_eq!(plan.path, vec![0, 0]);
    assert_eq!(array_length(&fixture, plan.terminal), 3);
}

#[test]
fn a_nested_custom_dst_terminal_reports_the_tail_path() {
    let fixture = Fixture::new();
    let (slice_box, _) = fixture.slice_box(0);
    let (ptr, _) = fixture.pointer_wrapper(10);
    let (owner, _) = fixture.owner_wrapper(20, ptr);
    let source = fixture.applied(owner, fixture.applied(slice_box, fixture.array()));
    let target = fixture.applied(owner, fixture.applied(slice_box, fixture.slice()));

    let plan = fixture
        .ctxt
        .coerce_unsized_plan(source, target)
        .expect("the nested custom DST unsizes through its tail");
    assert_eq!(plan.path, vec![0, 0, 1]);
    assert_eq!(array_length(&fixture, plan.terminal), 3);
}

#[test]
fn an_unchanged_sibling_is_accepted() {
    let fixture = Fixture::new();
    let (sibling, _) = fixture.sibling_wrapper(0);
    let source = fixture.applied(sibling, fixture.array());
    let target = fixture.applied(sibling, fixture.slice());
    let plan = fixture
        .ctxt
        .coerce_unsized_plan(source, target)
        .expect("the integer sibling stays equal");
    assert_eq!(plan.path, vec![1]);
}

#[test]
fn two_changed_fields_are_rejected() {
    let fixture = Fixture::new();
    let (ptr, _) = fixture.pointer_wrapper(0);
    let (two, _) = fixture.two_pointer_fields(10, ptr);
    let source = fixture.applied(two, fixture.array());
    let target = fixture.applied(two, fixture.slice());
    assert_eq!(
        fixture.ctxt.coerce_unsized_plan(source, target),
        Err(CoerceUnsizeError::Incompatible)
    );
}

#[test]
fn equal_types_and_different_definitions_have_no_plan() {
    let fixture = Fixture::new();
    let (ptr, _) = fixture.pointer_wrapper(0);
    let (owner, _) = fixture.owner_wrapper(10, ptr);
    let source = fixture.applied(ptr, fixture.array());
    let different = fixture.applied(owner, fixture.slice());
    let int = fixture.ctxt.int_ty(IntTy::I32);

    assert_eq!(
        fixture.ctxt.coerce_unsized_plan(source, source),
        Err(CoerceUnsizeError::Incompatible)
    );
    assert_eq!(
        fixture.ctxt.coerce_unsized_plan(source, different),
        Err(CoerceUnsizeError::Incompatible)
    );
    assert_eq!(
        fixture.ctxt.coerce_unsized_plan(int, int),
        Err(CoerceUnsizeError::Incompatible)
    );
}

#[test]
fn a_repeating_wrapper_pair_is_a_cycle() {
    let fixture = Fixture::new();
    let (looping, _) = fixture.looping_wrapper(0);
    let source = fixture.applied(looping, fixture.array());
    let target = fixture.applied(looping, fixture.slice());

    assert_eq!(
        fixture
            .ctxt
            .coerce_unsized_plan_inner(source, target, &mut Vec::new(), &mut Vec::new()),
        Err(CoerceUnsizeError::Cycle)
    );
}

#[test]
fn a_path_beyond_the_depth_limit_is_rejected() {
    let fixture = Fixture::new();
    let (ptr, _) = fixture.pointer_wrapper(0);
    let (wrap, _) = fixture.sized_wrapper(10);
    let mut source = fixture.applied(ptr, fixture.array());
    let mut target = fixture.applied(ptr, fixture.slice());
    for _ in 0..17 {
        source = fixture.applied(wrap, source);
        target = fixture.applied(wrap, target);
    }

    assert_eq!(
        fixture.ctxt.coerce_unsized_plan(source, target),
        Err(CoerceUnsizeError::Depth)
    );
}

#[test]
fn a_raw_pointer_wrapper_unsizes() {
    let fixture = Fixture::new();
    let (raw, _) = fixture.mutable_raw_wrapper(0);
    let int = fixture.ctxt.int_ty(IntTy::I32);
    let source = fixture.applied(raw, fixture.ctxt.array_ty(int, 2));
    let target = fixture.applied(raw, fixture.ctxt.slice_ty(int));
    let plan = fixture
        .ctxt
        .coerce_unsized_plan(source, target)
        .expect("a raw mutable pointer wrapper unsizes");
    assert_eq!(plan.path, vec![0]);
}

#[test]
fn a_pointer_kind_mismatch_is_rejected() {
    let fixture = Fixture::new();
    let (slot, _) = fixture.slot_wrapper(0);
    let int = fixture.ctxt.int_ty(IntTy::I32);
    let array = fixture.ctxt.array_ty(int, 2);
    let slice = fixture.ctxt.slice_ty(int);
    let source = fixture.applied(slot, fixture.ctxt.raw_ptr_ty_with(RawPtrKind::Mut, array));
    let target = fixture.applied(slot, fixture.ctxt.raw_ptr_ty_with(RawPtrKind::Const, slice));
    assert_eq!(
        fixture.ctxt.coerce_unsized_plan(source, target),
        Err(CoerceUnsizeError::Incompatible)
    );
}

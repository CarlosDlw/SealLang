//! Monomorphization of owning-wrapper conversions to trait objects.

use seal_index::Idx;

use crate::tests::support::collect_clean;
use crate::{VtableId, instance_name, vtable_name};

const DYN_SOURCE: &str = "\
trait Shape {
  func area(self: *Self) -> i32;
}

struct Circle {
  radius: i32,
}

impl Shape for Circle {
  func area(self: *Circle) -> i32 { (*self).radius }
}

struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}

func convert(pointer: *raw mut Circle) -> Owner<dyn Shape> {
  let sized = Owner { pointer: Ptr { raw: pointer }, state: 7 };
  sized
}

func call(pointer: *raw mut Circle) -> i32 {
  let object = convert(pointer);
  unsafe { raw_view(object.pointer.raw).area() }
}

func main() {
  let mut circle = Circle { radius: 1 };
  let _ = call(&mut circle as *raw mut Circle);
}
";

#[test]
fn a_trait_object_terminal_collects_one_vtable_and_its_method_instance() {
    let (fixture, hir, _mir, program) = collect_clean(DYN_SOURCE);
    assert_eq!(program.vtables().len(), 1, "one concrete type, one table");
    let table = program.vtable(VtableId::from_usize(0));
    assert_eq!(
        vtable_name(&hir, fixture.interner(), &table.key),
        "Circle as Shape"
    );
    assert_eq!(program.vtable_id(table.key), Some(VtableId::from_usize(0)));
    assert_eq!(
        hir.ty_ctxt()
            .display_with(table.key.concrete, fixture.interner())
            .to_string(),
        "Circle"
    );
    assert_eq!(table.entries.len(), 1);
    assert_eq!(
        instance_name(&hir, fixture.interner(), table.entries[0]),
        "area"
    );
    assert!(program.id_of(table.entries[0]).is_some());
}

#[test]
fn a_trait_object_binding_is_part_of_the_collected_key() {
    let source = "\
trait Container {
  type Item;
  func first(self: *Self) -> Self::Item;
}

struct Bytes {
  value: u8,
}

impl Container for Bytes {
  type Item = u8;
  func first(self: *Bytes) -> u8 { (*self).value }
}

struct Ptr<T: ?Sized> {
  raw: *raw mut T,
}

struct Owner<T: ?Sized> {
  pointer: Ptr<T>,
  state: i32,
}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Ptr<U>> for Ptr<T> {}

impl<T: ?Sized, U: ?Sized> CoerceUnsized<Owner<U>> for Owner<T> {}

func convert(pointer: *raw mut Bytes) -> Owner<dyn Container<Item = u8>> {
  let sized = Owner { pointer: Ptr { raw: pointer }, state: 7 };
  sized
}

func main() {
  let mut bytes = Bytes { value: 7 };
  let _ = convert(&mut bytes as *raw mut Bytes);
}
";
    let (fixture, hir, _mir, program) = collect_clean(source);
    assert_eq!(program.vtables().len(), 1);
    let key = program.vtable(VtableId::from_usize(0)).key;
    let tcx = hir.ty_ctxt();
    let trait_def = tcx
        .trait_def(key.trait_ref.trait_def)
        .expect("the principal trait exists");
    let assoc = trait_def.assoc_types[0].def;
    let bound = tcx
        .binding_of(key.trait_ref.bindings, assoc)
        .expect("the key keeps the object's binding");
    assert_eq!(
        tcx.display_with(bound, fixture.interner()).to_string(),
        "u8"
    );
    assert_eq!(
        tcx.display_with(key.concrete, fixture.interner())
            .to_string(),
        "Bytes"
    );
}

#[test]
fn an_uncollected_terminal_key_is_a_validation_error() {
    let (_fixture, hir, _mir, mut program) = collect_clean(DYN_SOURCE);
    assert_eq!(program.vtables().len(), 1);
    program.vtables.clear();
    program.vtable_ids.clear();
    assert!(matches!(
        program.validate(&hir),
        Err(crate::MonoValidationError::MissingVtable { .. })
    ));
}

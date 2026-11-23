//! Concrete layout and opaque-pointee checks for relaxed parameters.
//!
//! A `?Sized` parameter only becomes a concrete pointee here, so these tests
//! cover the two failures that need the monomorphized instance: a dependent
//! layout that overflows the target address space, and a safe reference to
//! opaque storage named through a generic argument.

use super::support::Fixture;

const OPAQUE: &str = "extern type Handle;";

#[test]
fn a_dependent_array_that_overflows_a_32_bit_target_is_e3023() {
    let source = "\
        func hold<T: ?Sized>() -> i32 { let value: [*T; 536870912]; 0 } \
        func main() -> i32 { hold::<str>() }";
    let fixture = Fixture::new(source).with_pointer_width(32);
    fixture.lower();
    fixture.expect("E3023", "too large for the 32-bit target");
}

#[test]
fn a_small_pointer_array_fits_a_32_bit_target() {
    let source = "\
        func hold<T: ?Sized>() -> i32 { let value: [*T; 2]; 0 } \
        func main() -> i32 { hold::<str>() }";
    let fixture = Fixture::new(source).with_pointer_width(32);
    let (_hir, _mir, _program) = fixture.lower();
    fixture.assert_clean();
}

#[test]
fn a_dependent_array_that_fits_the_host_target_compiles() {
    let source = "\
        func hold<T: ?Sized>() -> i32 { let value: [*T; 536870912]; 0 } \
        func main() -> i32 { hold::<str>() }";
    let fixture = Fixture::new(source);
    let (_hir, _mir, _program) = fixture.lower();
    fixture.assert_clean();
}

#[test]
fn a_safe_generic_pointer_to_an_opaque_type_is_e3108() {
    let source = format!(
        "{OPAQUE} \
         func touch<T: ?Sized>() -> i32 {{ let value: *T; 0 }} \
         func main() -> i32 {{ touch::<Handle>() }}"
    );
    let fixture = Fixture::new(&source);
    fixture.lower();
    fixture.expect("E3108", "points at a type with no layout");
}

#[test]
fn a_safe_pointer_to_an_opaque_type_inside_an_aggregate_is_e3108() {
    let source = format!(
        "{OPAQUE} \
         struct Holder<T: ?Sized> {{ pointer: *T }} \
         func main() -> i32 {{ let holder: Holder<Handle>; 0 }}"
    );
    let fixture = Fixture::new(&source);
    fixture.lower();
    fixture.expect("E3108", "points at a type with no layout");
}

#[test]
fn a_generic_raw_pointer_to_an_opaque_type_is_accepted() {
    let source = format!(
        "{OPAQUE} \
         struct Holder<T: ?Sized> {{ pointer: *raw T }} \
         func touch<T: ?Sized>() -> i32 {{ let value: *raw T; 0 }} \
         func main() -> i32 {{ let holder: Holder<Handle>; touch::<Handle>() }}"
    );
    let fixture = Fixture::new(&source);
    let (_hir, _mir, _program) = fixture.lower();
    fixture.assert_clean();
}

#[test]
fn a_safe_generic_pointer_to_a_c_signature_is_e3108() {
    let source = "\
        extern \"c\" { func operation(); } \
         func aliasing<T: ?Sized>(pointer: *raw T) -> i32 { let shared: *T; 0 } \
         func main() -> i32 {\
             unsafe { aliasing(operation as *raw extern \"c\" func()) }\
         }";
    let fixture = Fixture::new(source);
    fixture.lower();
    fixture.expect("E3108", "points at a type with no layout");
}

#[test]
fn a_generic_pointer_to_a_sized_pointee_stays_thin() {
    let source = "\
        func touch<T: ?Sized>() -> i32 { let value: *T; 0 } \
         func main() -> i32 { touch::<i32>() }";
    let fixture = Fixture::new(source);
    let (_hir, _mir, _program) = fixture.lower();
    fixture.assert_clean();
}

#[test]
fn a_bound_call_through_a_trait_object_dispatches_dynamically() {
    let source = "\
        trait Shape { func area(self: *Self) -> i32; } \
        struct Circle { radius: i32 } \
        impl Shape for Circle { func area(self: *Circle) -> i32 { (*self).radius } } \
        func call<T: ?Sized + Shape>(value: *T) -> i32 { value.area() } \
        func main() -> i32 { \
            let circle = Circle { radius: 2 }; \
            let object: *dyn Shape = &circle; \
            call(object) \
        }";
    let (_fixture, _hir, _mir, program) = crate::tests::support::collect_clean(source);
    let dispatches = program
        .instances()
        .iter()
        .flat_map(|instance| &instance.body.blocks)
        .flat_map(|block| &block.statements)
        .filter(|statement| {
            matches!(
                &statement.kind,
                seal_mir::StatementKind::Assign {
                    rvalue: seal_mir::Rvalue::DynamicCall { .. },
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        dispatches, 1,
        "the `dyn Shape` instance must dispatch through its vtable"
    );
}

#[test]
fn a_relaxed_pointer_size_is_resolved_per_instance() {
    let source = "\
        func pointer_size<T: ?Sized>() -> usize { size_of::<*raw T>() } \
        func main() -> i32 { \
            let thin = pointer_size::<i32>(); \
            let fat = pointer_size::<str>(); \
            if thin + fat == 0 { 1 } else { 0 } \
        }";
    let fixture = Fixture::new(source);
    let (_hir, _mir, _program) = fixture.lower();
    fixture.assert_clean();
}

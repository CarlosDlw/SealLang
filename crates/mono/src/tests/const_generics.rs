//! Monomorphization of const generic arguments and symbolic arrays.

use crate::vtable_name;

use super::support::{collect_clean, names};

#[test]
fn const_arguments_produce_distinct_instances_and_validate() {
    let (fixture, hir, _mir, program) = collect_clean(
        "struct Buffer<const N: usize> { data: [u8; N] } \
         func count<const N: usize>() -> usize { N } \
         func first<const N: usize>(buffer: *Buffer<N>) -> u8 { (*buffer).data[0] } \
         func main() -> i32 { \
           let two: Buffer<2> = Buffer { data: [1, 2] }; \
           let three: Buffer<3> = Buffer { data: [3, 4, 5] }; \
           count::<2>() as i32 + count::<3>() as i32 \
             + first(&two) as i32 + first(&three) as i32 \
         }",
    );
    let rendered = names(&fixture, &hir, &program);
    for expected in ["count<2>", "count<3>", "first<2>", "first<3>"] {
        assert!(
            rendered.iter().any(|name| name == expected),
            "expected instance `{expected}` in {rendered:?}"
        );
    }
    let mut unique = rendered.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), rendered.len(), "instance names are distinct");
    program
        .validate(&hir)
        .expect("a concrete program validates");
    fixture.assert_clean();
}

#[test]
fn trait_methods_and_associated_constants_instantiate_per_const_argument() {
    let (fixture, hir, _mir, program) = collect_clean(
        "trait Has<const N: usize> { \
           const SIZE: usize; \
           func get(self: *Self) -> usize; \
         } \
         struct S<const K: usize> { marker: u8 } \
         impl<const K: usize> Has<K> for S<K> { \
           const SIZE: usize = K; \
           func get(self: *Self) -> usize { K } \
         } \
         func read<const K: usize, T: Has<K>>(x: *T) -> usize { \
           K + <T as Has<K>>::SIZE + x.get() \
         } \
         func main() -> i32 { \
           let two: S<2> = S { marker: 0 }; \
           let three: S<3> = S { marker: 0 }; \
           read::<2, S<2>>(&two) as i32 + read::<3, S<3>>(&three) as i32 \
         }",
    );
    let rendered = names(&fixture, &hir, &program);
    for expected in ["read<2, S<2>>", "read<3, S<3>>"] {
        assert!(
            rendered.iter().any(|name| name == expected),
            "expected instance `{expected}` in {rendered:?}"
        );
    }
    program
        .validate(&hir)
        .expect("a concrete program validates");
    fixture.assert_clean();
}

#[test]
fn trait_objects_with_distinct_const_arguments_get_distinct_vtables() {
    let (fixture, hir, _mir, program) = collect_clean(
        "trait Val<const N: usize> { func value(self: *Self) -> usize; } \
         struct S {} \
         impl<const K: usize> Val<K> for S { \
           func value(self: *Self) -> usize { K } \
         } \
         func main() -> i32 { \
           let s = S {}; \
           let a: *dyn Val<2> = &s; \
           let b: *dyn Val<5> = &s; \
           a.value() as i32 + b.value() as i32 \
         }",
    );
    let mut rendered: Vec<String> = program
        .vtables()
        .iter()
        .map(|table| vtable_name(&hir, fixture.interner(), &table.key))
        .collect();
    rendered.sort();
    assert_eq!(
        rendered,
        ["S as Val<2>".to_owned(), "S as Val<5>".to_owned()]
    );
    program
        .validate(&hir)
        .expect("a concrete program validates");
    fixture.assert_clean();
}

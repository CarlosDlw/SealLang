//! Monomorphization of const generic arguments and symbolic arrays.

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

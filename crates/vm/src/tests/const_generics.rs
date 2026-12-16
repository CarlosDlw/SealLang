//! Execution of const parameters, const arguments, and symbolic array lengths.

use super::support::{Fixture, int};
use crate::VmError;

const SOURCE: &str = "\
struct Buffer<const N: usize> { data: [u8; N] } \
impl<const N: usize> Buffer<N> { \
  func len(self: *Buffer<N>) -> usize { N } \
  func get(self: *Buffer<N>, index: usize) -> u8 { (*self).data[index] } \
} \
func count<const N: usize>() -> usize { N } \
func signed_value<const V: i32>() -> i32 { V } \
func choose<const B: bool>() -> i32 { if B { 7 } else { 0 } } \
func letter_value<const C: char>() -> char { C } \
func letter_match<const C: char>() -> i32 { if letter_value::<C>() == C { 1 } else { 0 } } \
func read_at<const N: usize>(data: [u8; N], index: usize) -> u8 { data[index] } \
func from_symbolic() -> i32 { \
  let data: [u8; 3] = [4, 5, 6]; \
  read_at::<3>(data, 1) as i32 \
} \
func main() -> i32 { \
  let buffer: Buffer<3> = Buffer { data: [10, 20, 30] }; \
  let byte = buffer.get(2) as i32; \
  let len = buffer.len() as i32; \
  let total = count::<5>() as i32; \
  let signed = signed_value::<-2>(); \
  let flag = choose::<true>(); \
  let letter = letter_match::<'A'>(); \
  byte + len + total + signed + flag + letter \
} \
func out_of_bounds() -> u8 { \
  let buffer: Buffer<3> = Buffer { data: [10, 20, 30] }; \
  buffer.get(3) \
}";

#[test]
fn const_values_and_symbolic_array_lengths_execute() {
    let fixture = Fixture::clean(SOURCE);
    assert_eq!(int(&fixture.call("main", &[]).expect("main")), 44);
    assert_eq!(
        int(&fixture.call("from_symbolic", &[]).expect("from_symbolic")),
        5
    );

    let error = fixture.expect_code("out_of_bounds", &[], "E2320");
    match &error {
        VmError::Panic(report) => {
            assert_eq!(report.message, "index out of bounds: the length is 3");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

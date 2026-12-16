// A const generic parameter is a compile-time value in the ordered generic
// parameter list. Literals and bare const parameters fill const arguments; an
// array length may read a const parameter, and a runtime body may read the
// parameter as a constant value.

struct Buffer<const N: usize> {
  data: [u8; N],
}

struct Defaulted<const N: usize = 3> {
  data: [u8; N],
}

struct Signed<const V: i32> {
  marker: u8,
}

impl<const N: usize> Buffer<N> {
  func new(data: [u8; N]) -> Buffer<N> {
    Buffer { data: data }
  }

  func len(self: *Buffer<N>) -> usize {
    N
  }

  func first(self: *Buffer<N>) -> u8 {
    (*self).data[0]
  }
}

func count<const N: usize>() -> usize {
  N
}

func choose<const B: bool>() -> i32 {
  if B {
    12
  } else {
    0
  }
}

func first_byte<const N: usize>(buffer: Buffer<N>) -> u8 {
  buffer.data[0]
}

func signed_value<const V: i32>() -> i32 {
  V
}

func main() -> i32 {
  let two: Buffer<2> = Buffer::<2>::new([3, 4]);
  let four: Buffer<4> = Buffer::<4>::new([5, 6, 7, 8]);
  let defaulted: Defaulted = Defaulted { data: [1, 2, 3] };
  let tag: Signed<-1> = Signed { marker: 0 };

  // The explicit turbofish, inference from the argument type, a defaulted
  // const argument, and a runtime read of `N` all take part in the result.
  let inferred = first_byte(two) as i32;
  let direct = four.data[3] as i32;
  let from_default = defaulted.data[2] as i32;
  let count_five = count::<5>() as i32;
  let len_four = four.len() as i32;
  let choice = choose::<true>();
  let count_eight = count::<8>() as i32;
  let signed = signed_value::<-1>();

  inferred + direct + from_default + count_five + len_four + choice + count_eight + signed + tag.marker as i32
}

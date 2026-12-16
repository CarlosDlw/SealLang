// A type-level const argument may be an arbitrary const expression: arithmetic,
// casts, const function calls, associated constants, and layouts that resolve
// once the surrounding generic parameters are known.

const BASE: usize = 4;

const func triple(x: usize) -> usize {
  x * 3
}

const func plus_one<const N: usize>() -> usize {
  N + 1
}

trait Width {
  const WIDTH: usize;
}

struct Fixed {}

impl Width for Fixed {
  const WIDTH: usize = 5;
}

struct Buffer<const N: usize> {
  data: [u8; N],
}

struct Grid<const R: usize, const C: usize> {
  cells: [[u8; C]; R],
}

impl<const N: usize> Buffer<N> {
  func new(data: [u8; N]) -> Buffer<N> {
    Buffer { data: data }
  }
}

func make<const N: usize>() -> Buffer<{ N + 1 }> {
  Buffer { data: [1; { N + 1 }] }
}

func fill<const N: usize>() -> [u8; N] {
  [7; N]
}

func id<const N: usize>(value: [u8; N]) -> [u8; N] {
  value
}

func first_of_width<T: Width>() -> u8 {
  let data: [u8; { T::WIDTH }] = [2; { T::WIDTH }];
  data[0]
}

func main() -> i32 {
  let base: [u8; { BASE + 3 }] = [1, 2, 3, 4, 5, 6, 7];
  let tripled: [u8; { triple(2) }] = [1, 2, 3, 4, 5, 6];
  let casted: [u8; { (BASE as u64) as usize }] = [1, 2, 3, 4];
  let assoc: [u8; { Fixed::WIDTH }] = [2; 5];
  let qualified: [u8; { <Fixed as Width>::WIDTH }] = [3; 5];
  let buffer: Buffer<{ 2 + 1 }> = make::<2>();
  let grid: Grid<{ 1 + 1 }, { 2 + 1 }> = Grid { cells: [[1, 2, 3], [4, 5, 6]] };
  let inflated: [u8; _] = id(fill::<3>());

  base[0] as i32
    + tripled[5] as i32
    + casted[3] as i32
    + assoc[4] as i32
    + buffer.data[2] as i32
    + grid.cells[1][2] as i32
    + inflated[2] as i32
    + plus_one::<9>() as i32
    + qualified[4] as i32
    + first_of_width::<Fixed>() as i32
}

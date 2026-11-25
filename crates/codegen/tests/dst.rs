//! End-to-end tests for custom dynamically sized structs.
//!
//! Each program exercises one tail shape through the full pipeline: structural
//! unsizing, prefix and tail projections, metadata-dependent layout, and the
//! raw-pointer metadata accessors.

use seal_codegen::Emit;
use seal_session::OptLevel;

mod support;

use support::{TempOutput, compile, run};

fn build_and_run(name: &str, source: &str) -> Option<i32> {
    let output = TempOutput::new(name);
    match compile(source, output.path(), Emit::Executable, OptLevel::O0, false) {
        Ok(()) => run(output.path()).code(),
        Err(error) => panic!("{name} failed to compile: {error:?}"),
    }
}

#[test]
fn a_slice_tail_supports_layout_fields_and_raw_metadata() {
    let source = "\
struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
}

func head<T: ?Sized>(value: *SliceBox<T>) -> i32 { (*value).head }
func words<T: ?Sized>(value: *SliceBox<T>) -> usize { size_of_val(value) }
func head_offset<T: ?Sized>() -> usize { offset_of::<SliceBox<T>>(head) }

func main() -> i32 {
  let values: [i32; 3] = [10, 20, 30];
  let sized = SliceBox { head: 7, tail: values };
  let dst: *SliceBox<[i32]> = &sized;

  if (*dst).head != 7 { return 1; }
  let tail: *[i32] = &(*dst).tail[..];
  if tail.len() != 3 { return 2; }
  if tail[1] != 20 { return 3; }
  if size_of_val(dst) != 16 { return 4; }
  if align_of_val(dst) != 4 { return 5; }
  if offset_of::<SliceBox<[i32]>>(head) != 0 { return 6; }
  if head(dst) != 7 { return 7; }
  if words(dst) != 16 { return 8; }
  if head_offset::<[i32]>() != 0 { return 9; }

  let raw: *raw SliceBox<[i32]> = dst as *raw SliceBox<[i32]>;
  if raw.len() != 3 { return 10; }
  if raw.data().addr() != (&(*dst).head as *raw i32).addr() { return 11; }
  if raw.is_null() { return 12; }
  let same = raw.with_addr(raw.data().addr());
  if same.len() != 3 { return 13; }

  let mut writable = SliceBox { head: 9, tail: [1, 2, 3] };
  let writable_dst: *mut SliceBox<[i32]> = &mut writable;
  let mutable: *mut [i32] = &mut (*writable_dst).tail[1..];
  if mutable.len() != 2 { return 14; }
  mutable[0] = 40;
  if (*writable_dst).tail[1] != 40 { return 15; }

  0
}
";
    assert_eq!(build_and_run("dst-slice", source), Some(0));
}

#[test]
fn a_nested_dyn_tail_keeps_its_vtable_across_both_offsets() {
    let source = "\
trait Area {
  func area(self: *Self) -> i32;
}

struct Square {
  side: i32,
}

impl Area for Square {
  func area(self: *Square) -> i32 {
    (*self).side * (*self).side
  }
}

struct Inner<T: ?Sized> {
  flag: u8,
  tail: T,
}

struct Outer<T: ?Sized> {
  head: i32,
  inner: Inner<T>,
}

func main() -> i32 {
  let inner = Inner { flag: 6u8, tail: Square { side: 5 } };
  let outer = Outer { head: 1, inner: inner };
  let object: *Outer<dyn Area> = &outer;

  if (*object).head != 1 { return 1; }
  if (*object).inner.flag != 6u8 { return 2; }
  if size_of_val(object) != 12 { return 3; }
  if align_of_val(object) != 4 { return 4; }
  let area: *dyn Area = &(*object).inner.tail;
  if area.area() != 25 { return 5; }
  0
}
";
    assert_eq!(build_and_run("dst-nested-dyn", source), Some(0));
}

#[test]
fn a_generic_pointer_wrapper_preserves_the_fat_metadata() {
    let source = "\
struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
}

struct NonNull<T: ?Sized> {
  pointer: *raw mut T,
}

func wrap<T: ?Sized>(pointer: *raw mut T) -> NonNull<T> {
  NonNull { pointer: pointer }
}

func unwrap<T: ?Sized>(wrapper: NonNull<T>) -> *raw mut T {
  wrapper.pointer
}

func main() -> i32 {
  let mut sized = SliceBox { head: 1, tail: [3, 4, 5] };
  let raw: *raw mut SliceBox<[i32]> = &mut sized as *raw mut SliceBox<[i32]>;
  let wrapper = wrap(raw);
  let pointer = unwrap(wrapper);
  if pointer.len() != 3 { return 1; }
  if unsafe { (*pointer).tail[2] } != 5 { return 2; }
  0
}
";
    assert_eq!(build_and_run("dst-wrapper", source), Some(0));
}

#[test]
fn an_explicit_dyn_cast_builds_the_vtable_tail() {
    let source = "\
trait Area {
  func area(self: *Self) -> i32;
}

struct Square {
  side: i32,
}

impl Area for Square {
  func area(self: *Square) -> i32 {
    (*self).side * (*self).side
  }
}

struct DynBox<T: ?Sized> {
  head: i32,
  tail: T,
}

func main() -> i32 {
  let sized = DynBox { head: 3, tail: Square { side: 4 } };
  let raw: *raw DynBox<dyn Area> = &sized as *raw DynBox<dyn Area>;
  if size_of_val(raw) != 8 { return 1; }
  let area: *dyn Area = unsafe { &(*raw).tail };
  if area.area() != 16 { return 2; }
  if unsafe { (*raw).head } != 3 { return 3; }
  0
}
";
    assert_eq!(build_and_run("dst-explicit-dyn", source), Some(0));
}

#[test]
fn explicit_reference_and_raw_casts_unsize_structurally() {
    let source = "\
struct SliceBox<T: ?Sized> {
  head: i32,
  tail: T,
}

func main() -> i32 {
  let values: [i32; 3] = [4, 5, 6];
  let mut sized = SliceBox { head: 2, tail: values };
  let shared: *raw SliceBox<[i32]> = &sized as *raw SliceBox<[i32]>;
  if shared.len() != 3 { return 1; }
  let mutable: *raw mut SliceBox<[i32]> = &mut sized as *raw mut SliceBox<[i32]>;
  if mutable.len() != 3 { return 2; }
  let thin: *raw SliceBox<[i32; 3]> = &sized as *raw SliceBox<[i32; 3]>;
  let widened: *raw SliceBox<[i32]> = thin as *raw SliceBox<[i32]>;
  if widened.len() != 3 { return 3; }
  0
}
";
    assert_eq!(build_and_run("dst-explicit-casts", source), Some(0));
}

#[test]
fn a_dyn_tail_rounds_its_offset_for_each_concrete_alignment() {
    let source = "\
trait Value {
  func value(self: *Self) -> u64;
}

impl Value for u64 {
  func value(self: *u64) -> u64 { *self }
}

impl Value for u8 {
  func value(self: *u8) -> u64 { *self as u64 }
}

struct DynBox<T: ?Sized> {
  tag: u8,
  tail: T,
}

func main() -> i32 {
  let wide = DynBox { tag: 1u8, tail: 9u64 };
  let object: *DynBox<dyn Value> = &wide;
  if size_of_val(object) != 16 { return 1; }
  if align_of_val(object) != 8 { return 2; }
  let first: *dyn Value = &(*object).tail;
  if first.value() != 9u64 { return 3; }

  let narrow = DynBox { tag: 2u8, tail: 7u8 };
  let object: *DynBox<dyn Value> = &narrow;
  if size_of_val(object) != 2 { return 4; }
  if align_of_val(object) != 1 { return 5; }
  let second: *dyn Value = &(*object).tail;
  if second.value() != 7u64 { return 6; }
  0
}
";
    assert_eq!(build_and_run("dst-dyn-alignment", source), Some(0));
}

#[test]
fn a_zero_sized_prefix_keeps_the_tail_layout() {
    let source = "\
struct Marker {}

struct ZstBox<T: ?Sized> {
  tag: Marker,
  tail: T,
}

func main() -> i32 {
  let sized = ZstBox { tag: Marker {}, tail: [3u32, 4u32] };
  let object: *ZstBox<[u32]> = &sized;
  let raw: *raw ZstBox<[u32]> = object as *raw ZstBox<[u32]>;
  if offset_of::<ZstBox<[u32]>>(tag) != 0 { return 1; }
  if size_of_val(object) != 8 { return 2; }
  if align_of_val(object) != 4 { return 3; }
  if raw.len() != 2 { return 4; }
  if (*object).tail[1] != 4u32 { return 5; }
  0
}
";
    assert_eq!(build_and_run("dst-zero-prefix", source), Some(0));
}

#[test]
fn a_zero_length_tail_keeps_the_prefix_layout() {
    let source = "\
struct ZeroBox<T: ?Sized> {
  tag: u8,
  tail: T,
}

func main() -> i32 {
  let sized: ZeroBox<[u32; 0]> = ZeroBox { tag: 3u8, tail: [] };
  if size_of_val(&sized) != 4 { return 1; }
  if align_of_val(&sized) != 4 { return 2; }
  let object: *ZeroBox<[u32]> = &sized;
  if size_of_val(object) != 4 { return 3; }
  if align_of_val(object) != 4 { return 4; }
  0
}
";
    assert_eq!(build_and_run("dst-zero-tail", source), Some(0));
}

#[test]
fn a_length_tail_casts_to_str_without_changing_the_words() {
    let source = "\
struct ByteBox<T: ?Sized> {
  tag: u8,
  tail: T,
}

func main() -> i32 {
  let bytes: [u8; 5] = [115u8, 101u8, 97u8, 108u8, 0u8];
  let sized = ByteBox { tag: 7u8, tail: bytes };
  let slice: *raw ByteBox<[u8]> = &sized as *raw ByteBox<[u8]>;
  let text: *raw ByteBox<str> = slice as *raw ByteBox<str>;
  if text.len() != 5 { return 1; }
  if size_of_val(text) != 6 { return 2; }
  if align_of_val(text) != 1 { return 3; }
  if unsafe { (*text).tag } != 7u8 { return 4; }
  let view: *str = unsafe { &(*text).tail };
  if view.len() != 5 { return 5; }
  0
}
";
    assert_eq!(build_and_run("dst-str-tail", source), Some(0));
}

#[test]
fn a_nested_tail_uses_one_metadata_word() {
    let source = "\
struct Inner<T: ?Sized> {
  flag: u8,
  tail: T,
}

struct Outer<T: ?Sized> {
  head: i32,
  inner: Inner<T>,
}

func main() -> i32 {
  let inner = Inner { flag: 9u8, tail: [1, 2] };
  let outer = Outer { head: 5, inner: inner };
  let dst: *Outer<[i32]> = &outer;

  if (*dst).head != 5 { return 1; }
  if (*dst).inner.flag != 9u8 { return 2; }
  let tail: *[i32] = &(*dst).inner.tail[..];
  if tail.len() != 2 { return 3; }
  if tail[1] != 2 { return 4; }
  if size_of_val(dst) != 16 { return 5; }
  if offset_of::<Outer<[i32]>>(head) != 0 { return 6; }
  if offset_of::<Inner<[i32]>>(flag) != 0 { return 7; }

  0
}
";
    assert_eq!(build_and_run("dst-nested", source), Some(0));
}

#[test]
fn a_dyn_tail_selects_its_vtable_from_the_terminal_value() {
    let source = "\
trait Area {
  func area(self: *Self) -> i32;
}

struct Square {
  side: i32,
}

impl Area for Square {
  func area(self: *Square) -> i32 {
    (*self).side * (*self).side
  }
}

struct DynBox<T: ?Sized> {
  tag: i32,
  value: T,
}

func main() -> i32 {
  let square = Square { side: 4 };
  let sized = DynBox { tag: 3, value: square };
  let object: *DynBox<dyn Area> = &sized;

  if (*object).tag != 3 { return 1; }
  if size_of_val(object) != 8 { return 2; }
  if align_of_val(object) != 4 { return 3; }
  let value: *dyn Area = &(*object).value;
  if value.area() != 16 { return 4; }

  0
}
";
    assert_eq!(build_and_run("dst-dyn", source), Some(0));
}

// Custom DSTs store a sized prefix and one unsized tail. A slice or `str` tail
// carries length metadata; the prefix keeps static offsets; `size_of_val`
// reads the dynamic layout; and `drop_in_place` runs the destructor, prefix,
// and tail in order. The documented result is 0.

use std::mem::forget;
use std::ptr::drop_in_place;

static mut ORDER: i32 = 0;

struct Token {
  tag: i32,
}

impl Drop for Token {
  func drop(self: *mut Token) {
    unsafe {
      ORDER = ORDER * 10 + (*self).tag;
    }
  }
}

struct SliceBox<T: ?Sized> {
  head: Token,
  tail: T,
}

impl<T: ?Sized> Drop for SliceBox<T> {
  func drop(self: *mut SliceBox<T>) {
    unsafe {
      ORDER = ORDER * 10 + 9;
    }
  }
}

struct Marker {}

struct ZstBox<T: ?Sized> {
  tag: Marker,
  tail: T,
}

func main() -> i32 {
  // A slice tail unsizes from an array without copying the prefix or data.
  let mut sized = SliceBox {
    head: Token { tag: 1 },
    tail: [2u32, 3u32],
  };
  let view: *SliceBox<[u32]> = &sized;
  if (*view).head.tag != 1 {
    return 1;
  }
  let tail: *[u32] = &(*view).tail;
  if tail.len() != 2 || tail[1] != 3 {
    return 2;
  }
  if size_of_val(view) != 12 {
    return 3;
  }
  if align_of_val(view) != 4 {
    return 4;
  }
  if offset_of::<SliceBox<[u32]>>(head) != 0 {
    return 5;
  }

  let raw: *raw SliceBox<[u32]> = view as *raw SliceBox<[u32]>;
  if raw.len() != 2 {
    return 6;
  }
  let _data: *raw () = raw.data();

  // A zero-sized prefix contributes alignment one but no bytes.
  let zst = ZstBox { tag: Marker {}, tail: [4u32] };
  let zst_view: *ZstBox<[u32]> = &zst;
  if size_of_val(zst_view) != 4 || align_of_val(zst_view) != 4 {
    return 7;
  }
  if offset_of::<ZstBox<[u32]>>(tag) != 0 {
    return 8;
  }
  if (*zst_view).tail[0] != 4 {
    return 9;
  }

  // A str tail is an unsafe reinterpretation of length metadata. The caller
  // proves UTF-8; the data address and length word stay unchanged.
  let mut text_bytes = SliceBox {
    head: Token { tag: 1 },
    tail: [115u8, 101u8, 97u8],
  };
  let bytes: *raw mut SliceBox<[u8]> =
    &mut text_bytes as *raw mut SliceBox<[u8]>;
  let text: *raw mut SliceBox<str> = bytes as *raw mut SliceBox<str>;
  if text.len() != 3 {
    return 10;
  }
  let text_view: *raw SliceBox<str> = text as *raw SliceBox<str>;
  if unsafe { (*text_view).head.tag } != 1 {
    return 11;
  }
  forget(text_bytes);

  // Drop order: custom DST destructor, prefix, then slice elements.
  unsafe {
    ORDER = 0;
  }
  let mut dropped = SliceBox {
    head: Token { tag: 1 },
    tail: [Token { tag: 2 }, Token { tag: 3 }],
  };
  let pointer: *mut SliceBox<[Token]> = &mut dropped;
  unsafe {
    drop_in_place(pointer);
  }
  if unsafe { ORDER } != 9123 {
    return 13;
  }
  forget(dropped);

  // A str tail is opaque to drop glue: only the destructor and prefix run.
  unsafe {
    ORDER = 0;
  }
  let mut dropped_text = SliceBox {
    head: Token { tag: 1 },
    tail: [115u8, 101u8, 97u8],
  };
  let bytes: *raw mut SliceBox<[u8]> =
    &mut dropped_text as *raw mut SliceBox<[u8]>;
  let text: *raw mut SliceBox<str> = bytes as *raw mut SliceBox<str>;
  let pointer: *mut SliceBox<str> = unsafe { raw_view(text) };
  unsafe {
    drop_in_place(pointer);
  }
  if unsafe { ORDER } != 91 {
    return 14;
  }
  forget(dropped_text);

  // The first two values still own their storage; forget them so the test
  // records only the explicit drop order.
  forget(sized);
  forget(zst);
  0
}

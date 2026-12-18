// Iterator methods returning `Option` inherit from the protocol once the core
// library provides `Option`. Predicate methods borrow the current item so the
// item stays available to return. The documented result is 42.

struct Cursor {
  next: i32,
  end: i32,
}

impl Iterator for Cursor {
  type Item = i32;

  func has_next(self: *Cursor) -> bool {
    (*self).next < (*self).end
  }

  func next(self: *mut Cursor) -> i32 {
    let value = (*self).next;
    (*self).next += 1;
    value
  }
}

struct Value {
  payload: i32,
}

struct ValueCursor {
  next: i32,
  end: i32,
}

impl Iterator for ValueCursor {
  type Item = Value;

  func has_next(self: *ValueCursor) -> bool {
    (*self).next < (*self).end
  }

  func next(self: *mut ValueCursor) -> Value {
    let value = Value { payload: (*self).next };
    (*self).next += 1;
    value
  }
}

func last_dyn(cursor: *mut dyn Iterator<Item = i32>) -> Option<i32> {
  cursor.last()
}

func nth_dyn(cursor: *mut dyn Iterator<Item = i32>, index: usize) -> Option<i32> {
  cursor.nth(index)
}

func main() -> i32 {
  let mut find_cursor = Cursor { next: 1, end: 6 };
  let found = find_cursor.find(|value: *i32| *value > 2);
  let remaining = find_cursor.count();

  let mut map_cursor = Cursor { next: 1, end: 5 };
  let mapped = map_cursor.find_map(|value: i32| {
    if value == 2 {
      Option::Some(value * 10)
    } else {
      Option::None
    }
  });

  let mut position_cursor = Cursor { next: 1, end: 6 };
  let position = position_cursor.position(|value: *i32| *value == 4);

  let mut last_cursor = Cursor { next: 1, end: 6 };
  let last = last_cursor.last();

  let mut nth_cursor = Cursor { next: 1, end: 6 };
  let nth = nth_cursor.nth(2);
  let nth_missing = nth_cursor.nth(10);

  let mut reduce_cursor = Cursor { next: 1, end: 6 };
  let reduced = reduce_cursor.reduce(|left: i32, right: i32| left + right);

  let mut empty = Cursor { next: 0, end: 0 };
  let empty_last = last_cursor.has_next();
  let empty_reduced = empty.reduce(|left: i32, right: i32| left + right);

  let mut dynamic_last_cursor = Cursor { next: 10, end: 12 };
  let dynamic_last = last_dyn(&mut dynamic_last_cursor);
  let mut dynamic_nth_cursor = Cursor { next: 10, end: 14 };
  let dynamic_nth = nth_dyn(&mut dynamic_nth_cursor, 2);

  let mut value_cursor = ValueCursor { next: 1, end: 5 };
  let first_large = value_cursor.find(|value: *Value| (*value).payload > 2);
  let mut value_last_cursor = ValueCursor { next: 1, end: 5 };
  let value_last = value_last_cursor.last();
  let mut value_reduce_cursor = ValueCursor { next: 1, end: 5 };
  let value_reduced = value_reduce_cursor.reduce(|left: Value, right: Value| {
    Value { payload: left.payload + right.payload }
  });

  let text: *str = "hello";
  let mut bytes = text.bytes();
  let needle = bytes.find(|value: *u8| *value == 104);
  let byte_last = bytes.last();

  let first_large_item = first_large.unwrap();
  let value_last_item = value_last.unwrap();
  let value_reduced_item = value_reduced.unwrap();
  let first_large_value = first_large_item.payload;
  let value_last_value = value_last_item.payload;
  let value_reduced_value = value_reduced_item.payload;

  if found.unwrap() == 3
    && remaining == 2
    && mapped.unwrap() == 20
    && position.unwrap() == 3
    && last.unwrap() == 5
    && nth.unwrap() == 3
    && nth_missing.is_none()
    && reduced.unwrap() == 15
    && empty_reduced.is_none()
    && !empty_last
    && dynamic_last.unwrap() == 11
    && dynamic_nth.unwrap() == 12
    && first_large_value == 3
    && value_last_value == 4
    && value_reduced_value == 10
    && needle.unwrap() == 104
    && byte_last.unwrap() == 111
  {
    42
  } else {
    1
  }
}

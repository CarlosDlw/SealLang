// Every `Iterator` implementation inherits the protocol's default methods:
// `all`, `any`, `count`, `fold`, and `for_each`. Each method advances the same
// cursor through `has_next` and `next`. The documented result is 42.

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

func count_dyn(cursor: *mut dyn Iterator<Item = i32>) -> usize {
  cursor.count()
}

func main() -> i32 {
  let mut all_cursor = Cursor { next: 1, end: 5 };
  let all_ok = all_cursor.all(|value: i32| value < 5);
  let all_exhausted = !all_cursor.has_next();

  let mut any_cursor = Cursor { next: 1, end: 5 };
  let any_ok = any_cursor.any(|value: i32| value == 2);
  let remaining = any_cursor.count();

  let mut fold_cursor = Cursor { next: 1, end: 5 };
  let folded = fold_cursor.fold(10, |acc: i32, value: i32| acc + value);

  let mut each_cursor = Cursor { next: 1, end: 4 };
  let mut each_sum = 0;
  each_cursor.for_each(|value: i32| {
    each_sum += value;
  });

  let mut empty = Cursor { next: 0, end: 0 };
  let empty_all = empty.all(|value: i32| value > 0);
  let empty_any = empty.any(|value: i32| value > 0);
  let empty_count = empty.count();
  let empty_fold = empty.fold(7, |acc: i32, value: i32| acc + value);
  let empty_each = 0;
  empty.for_each(|value: i32| {
    each_sum += value;
  });

  let mut dynamic_cursor = Cursor { next: 10, end: 13 };
  let dynamic_count = count_dyn(&mut dynamic_cursor);

  if all_ok
    && all_exhausted
    && any_ok
    && remaining == 2
    && folded == 20
    && each_sum == 6
    && empty_all
    && !empty_any
    && empty_count == 0
    && empty_fold == 7
    && empty_each == 0
    && dynamic_count == 3
  {
    42
  } else {
    1
  }
}

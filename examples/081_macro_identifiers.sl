// Identifier templates: generated field and variant names.
//
// A backtick template builds one caller-visible identifier from fixed text and
// `ident` captures. Field names, method names, and variant names written this
// way can be used by the surrounding code.

macro accessors -> item {
  ($name:ident { $($field:ident: $ty:ty),* $(,)? }) => {
    struct `$name` {
      $(`$field`: $ty,)*
    }

    impl `$name` {
      $(func `get_$field`(self: *`$name`) -> $ty { (*self).`$field` })*
    }
  }
}

macro choices -> item {
  ($name:ident, $first:ident, $second:ident) => {
    enum `$name` {
      `$first`,
      `$second`,
    }

    impl `$name` {
      func `value_$first`() -> i32 { 40 }
    }
  }
}

accessors!(Point { x: i32, y: i32 });
choices!(Flag, On, Off);

func main() -> i32 {
  let point = Point { x: 1, y: 1 };
  let flag = Flag::On;
  let extra = match flag {
    Flag::On => 1,
    Flag::Off => 0,
  };
  point.get_x() + point.get_y() + Flag::value_On() + extra - 1
}

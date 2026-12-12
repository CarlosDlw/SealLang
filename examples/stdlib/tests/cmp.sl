// The comparison contracts: `Ordering`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`.

func is_sorted<T: Ord>(values: *[T]) -> bool {
  let mut index = 1usize;
  while index < values.len() {
    let previous = &values[index - 1];
    let current = &values[index];
    if previous.cmp(current).is_gt() {
      return false;
    }
    index += 1;
  }
  true
}

func largest<T: Ord>(values: *[T]) -> Option<*T> {
  if values.len() == 0 {
    return Option::None;
  }
  let mut best = &values[0];
  let mut index = 1usize;
  while index < values.len() {
    let current = &values[index];
    if current.cmp(best).is_gt() {
      best = current;
    }
    index += 1;
  }
  Option::Some(best)
}

test func ordering_reports_its_side() {
  assert(Ordering::Less.is_lt());
  assert(!Ordering::Less.is_eq());
  assert(!Ordering::Less.is_gt());
  assert(Ordering::Equal.is_eq());
  assert(Ordering::Greater.is_gt());
  assert(!Ordering::Greater.is_lt());
}

test func ordering_reverses_and_breaks_ties() {
  assert(Ordering::Less.reverse().is_gt());
  assert(Ordering::Greater.reverse().is_lt());
  assert(Ordering::Equal.reverse().is_eq());
  assert(Ordering::Equal.then(Ordering::Greater).is_gt());
  assert(Ordering::Less.then(Ordering::Greater).is_lt());
  assert(Ordering::Greater.then(Ordering::Less).is_gt());
}

test func integers_order_totally() {
  let one = 1;
  let two = 2;
  assert(one.cmp(&two).is_lt());
  assert(two.cmp(&one).is_gt());
  assert(one.cmp(&one).is_eq());
  assert(one.eq(&one));
  assert(one.ne(&two));
  assert(!one.ne(&one));
  let small: u8 = 0;
  let large: u8 = 255;
  assert(small.cmp(&large).is_lt());
  let negative: isize = -5;
  let positive: isize = 5;
  assert(negative.cmp(&positive).is_lt());
  assert(negative.lt(&positive));
  assert(positive.gt(&negative));
  assert(negative.le(&negative));
  assert(negative.ge(&negative));
}

test func bool_and_char_order() {
  let no = false;
  let yes = true;
  assert(no.cmp(&yes).is_lt());
  assert(yes.cmp(&no).is_gt());
  assert(no.cmp(&no).is_eq());
  let a = 'a';
  let b = 'b';
  assert(a.cmp(&b).is_lt());
  assert(b.cmp(&a).is_gt());
  assert(a.eq(&a));
}

test func text_orders_by_bytes() {
  let abc = "abc";
  let abd = "abd";
  let ab = "ab";
  let same = "abc";
  assert(abc.cmp(&abd).is_lt());
  assert(abd.cmp(&abc).is_gt());
  assert(abc.cmp(&same).is_eq());
  assert(ab.cmp(&abc).is_lt());
  assert(abc.cmp(&ab).is_gt());
  // `Z` is 90 and `a` is 97, so the byte order puts the capital first.
  let upper = "Z";
  let lower = "a";
  assert(upper.cmp(&lower).is_lt());
  assert(abc.eq(&same));
  assert(abc.ne(&abd));
}

test func floats_are_partially_ordered() {
  let one = 1.0;
  let two = 2.0;
  assert(one.partial_cmp(&two).unwrap().is_lt());
  assert(two.partial_cmp(&one).unwrap().is_gt());
  assert(one.partial_cmp(&one).unwrap().is_eq());
  assert(one.eq(&one));
  let nan = 0.0 / 0.0;
  assert(!nan.eq(&nan));
  assert(nan.partial_cmp(&nan).is_none());
  assert(nan.partial_cmp(&one).is_none());
  assert(!nan.lt(&one));
  assert(!nan.gt(&one));
}

test func generic_code_uses_the_bounds() {
  let ascending = [1, 2, 3];
  let descending = [3, 1, 2];
  assert(is_sorted::<i32>(&ascending[..]));
  assert(!is_sorted::<i32>(&descending[..]));
  let words = ["alpha", "beta"];
  assert(is_sorted::<*str>(&words[..]));
  let numbers = [4, 9, 2];
  let best = largest::<i32>(&numbers[..]).unwrap();
  assert(*best == 9);
  let empty: [i32; 0] = [];
  assert(largest::<i32>(&empty[..]).is_none());
}

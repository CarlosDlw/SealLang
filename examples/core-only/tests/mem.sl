use core::mem::replace;
use core::mem::swap;
use core::mem::take;

test func mem_operations_are_available_from_core() {
  let mut left = 1;
  let mut right = 2;

  swap(&mut left, &mut right);
  assert(left == 2);
  assert(right == 1);

  let old = replace(&mut left, 3);
  assert(old == 2);
  assert(left == 3);

  let old = take(&mut left);
  assert(old == 3);
  assert(left == 0);
}

public func step(value: i32) -> i32 {
  let mut total = 0;
  let mut index = 0;
  while index < value {
    total = total + index;
    index = index + 1;
  }
  total
}

public func f0(value: i32) -> i32 {
  step(value) + 0
}

public func f1(value: i32) -> i32 {
  step(value) + 1
}

public func f2(value: i32) -> i32 {
  step(value) + 2
}

public func f3(value: i32) -> i32 {
  step(value) + 3
}

public func f4(value: i32) -> i32 {
  step(value) + 4
}

public func f5(value: i32) -> i32 {
  step(value) + 5
}

public func f6(value: i32) -> i32 {
  step(value) + 6
}

public func f7(value: i32) -> i32 {
  step(value) + 7
}

test func unit_total() {
  assert_eq!(step(10), 45);
}

// The canonical declaration-attribute spelling for test entry points.

func hidden_value() -> i32 {
  7
}

@test
func attribute_tests_are_discovered() {
  assert_eq(hidden_value(), 7);
}

@test
internal func attribute_tests_can_be_internal() {
  assert(hidden_value() + 35 == 42);
}

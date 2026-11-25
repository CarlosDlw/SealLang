module default;

impl Default for *str {
  func default() -> *str {
    ""
  }
}

impl<T> Default for *raw T {
  func default() -> *raw T {
    0usize as *raw T
  }
}

impl<T> Default for *raw mut T {
  func default() -> *raw mut T {
    0usize as *raw mut T
  }
}

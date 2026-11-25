module default;

use mem::ManuallyDrop;
use mem::MaybeUninit;
use option::Option;

impl<T> Default for Option<T> {
  func default() -> Option<T> {
    Option::None
  }
}

impl<T> Default for MaybeUninit<T> {
  func default() -> MaybeUninit<T> {
    MaybeUninit::uninit()
  }
}

impl<T: Default> Default for ManuallyDrop<T> {
  func default() -> ManuallyDrop<T> {
    ManuallyDrop::new(T::default())
  }
}

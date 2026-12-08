module fmt;

use option::Option;
use result::Result;

impl<T: Format<Human>> Format<Human> for *[T] {
  func fmt(self: ** [T], f: *mut Formatter) -> Result<(), Error> {
    let items: *[T] = *self;
    let mut list = f.list();
    let mut index: usize = 0;
    while index < items.len() {
      list.element::<Human, T>(&items[index])?;
      index += 1;
    }
    list.finish()
  }

  func supports(self: ** [T], spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<T: Format<Developer>> Format<Developer> for *[T] {
  func fmt(self: ** [T], f: *mut Formatter) -> Result<(), Error> {
    let items: *[T] = *self;
    let mut list = f.list();
    let mut index: usize = 0;
    while index < items.len() {
      list.element::<Developer, T>(&items[index])?;
      index += 1;
    }
    list.finish()
  }

  func supports(self: ** [T], spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<T: Format<Developer>> Format<Developer> for Option<T> {
  func fmt(self: *Option<T>, f: *mut Formatter) -> Result<(), Error> {
    match self {
      Option::Some(value) => {
        let mut structure = f.tuple_struct("Some");
        structure.element::<T>(value)?;
        structure.finish()
      }
      Option::None => f.write_literal("None"),
    }
  }

  func supports(self: *Option<T>, spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<T: Format<Developer>, E: Format<Developer>> Format<Developer> for Result<T, E> {
  func fmt(self: *Result<T, E>, f: *mut Formatter) -> Result<(), Error> {
    match self {
      Result::Ok(value) => {
        let mut structure = f.tuple_struct("Ok");
        structure.element::<T>(value)?;
        structure.finish()
      }
      Result::Err(error) => {
        let mut structure = f.tuple_struct("Err");
        structure.element::<E>(error)?;
        structure.finish()
      }
    }
  }

  func supports(self: *Result<T, E>, spec: Spec) -> bool {
    container_supports(spec)
  }
}

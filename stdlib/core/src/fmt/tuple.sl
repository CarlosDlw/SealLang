module fmt;

use result::Result;

impl<A: Format<Developer>> Format<Developer> for (A,) {
  func fmt(self: *(A,), f: *mut Formatter) -> Result<(), Error> {
    let mut list = f.tuple_list();
    list.element::<Developer, A>(&((*self).0))?;
    list.finish()
  }

  func supports(self: *(A,), spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<A: Format<Developer>, B: Format<Developer>> Format<Developer> for (A, B) {
  func fmt(self: *(A, B), f: *mut Formatter) -> Result<(), Error> {
    let mut list = f.tuple_list();
    list.element::<Developer, A>(&((*self).0))?;
    list.element::<Developer, B>(&((*self).1))?;
    list.finish()
  }

  func supports(self: *(A, B), spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<A: Format<Developer>, B: Format<Developer>, C: Format<Developer>>
  Format<Developer> for (A, B, C)
{
  func fmt(self: *(A, B, C), f: *mut Formatter) -> Result<(), Error> {
    let mut list = f.tuple_list();
    list.element::<Developer, A>(&((*self).0))?;
    list.element::<Developer, B>(&((*self).1))?;
    list.element::<Developer, C>(&((*self).2))?;
    list.finish()
  }

  func supports(self: *(A, B, C), spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<
    A: Format<Developer>,
    B: Format<Developer>,
    C: Format<Developer>,
    D: Format<Developer>,
  > Format<Developer> for (A, B, C, D)
{
  func fmt(self: *(A, B, C, D), f: *mut Formatter) -> Result<(), Error> {
    let mut list = f.tuple_list();
    list.element::<Developer, A>(&((*self).0))?;
    list.element::<Developer, B>(&((*self).1))?;
    list.element::<Developer, C>(&((*self).2))?;
    list.element::<Developer, D>(&((*self).3))?;
    list.finish()
  }

  func supports(self: *(A, B, C, D), spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<
    A: Format<Developer>,
    B: Format<Developer>,
    C: Format<Developer>,
    D: Format<Developer>,
    E: Format<Developer>,
  > Format<Developer> for (A, B, C, D, E)
{
  func fmt(self: *(A, B, C, D, E), f: *mut Formatter) -> Result<(), Error> {
    let mut list = f.tuple_list();
    list.element::<Developer, A>(&((*self).0))?;
    list.element::<Developer, B>(&((*self).1))?;
    list.element::<Developer, C>(&((*self).2))?;
    list.element::<Developer, D>(&((*self).3))?;
    list.element::<Developer, E>(&((*self).4))?;
    list.finish()
  }

  func supports(self: *(A, B, C, D, E), spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<
    A: Format<Developer>,
    B: Format<Developer>,
    C: Format<Developer>,
    D: Format<Developer>,
    E: Format<Developer>,
    F: Format<Developer>,
  > Format<Developer> for (A, B, C, D, E, F)
{
  func fmt(self: *(A, B, C, D, E, F), f: *mut Formatter) -> Result<(), Error> {
    let mut list = f.tuple_list();
    list.element::<Developer, A>(&((*self).0))?;
    list.element::<Developer, B>(&((*self).1))?;
    list.element::<Developer, C>(&((*self).2))?;
    list.element::<Developer, D>(&((*self).3))?;
    list.element::<Developer, E>(&((*self).4))?;
    list.element::<Developer, F>(&((*self).5))?;
    list.finish()
  }

  func supports(self: *(A, B, C, D, E, F), spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<
    A: Format<Developer>,
    B: Format<Developer>,
    C: Format<Developer>,
    D: Format<Developer>,
    E: Format<Developer>,
    F: Format<Developer>,
    G: Format<Developer>,
  > Format<Developer> for (A, B, C, D, E, F, G)
{
  func fmt(self: *(A, B, C, D, E, F, G), f: *mut Formatter) -> Result<(), Error> {
    let mut list = f.tuple_list();
    list.element::<Developer, A>(&((*self).0))?;
    list.element::<Developer, B>(&((*self).1))?;
    list.element::<Developer, C>(&((*self).2))?;
    list.element::<Developer, D>(&((*self).3))?;
    list.element::<Developer, E>(&((*self).4))?;
    list.element::<Developer, F>(&((*self).5))?;
    list.element::<Developer, G>(&((*self).6))?;
    list.finish()
  }

  func supports(self: *(A, B, C, D, E, F, G), spec: Spec) -> bool {
    container_supports(spec)
  }
}

impl<
    A: Format<Developer>,
    B: Format<Developer>,
    C: Format<Developer>,
    D: Format<Developer>,
    E: Format<Developer>,
    F: Format<Developer>,
    G: Format<Developer>,
    H: Format<Developer>,
  > Format<Developer> for (A, B, C, D, E, F, G, H)
{
  func fmt(self: *(A, B, C, D, E, F, G, H), f: *mut Formatter) -> Result<(), Error> {
    let mut list = f.tuple_list();
    list.element::<Developer, A>(&((*self).0))?;
    list.element::<Developer, B>(&((*self).1))?;
    list.element::<Developer, C>(&((*self).2))?;
    list.element::<Developer, D>(&((*self).3))?;
    list.element::<Developer, E>(&((*self).4))?;
    list.element::<Developer, F>(&((*self).5))?;
    list.element::<Developer, G>(&((*self).6))?;
    list.element::<Developer, H>(&((*self).7))?;
    list.finish()
  }

  func supports(self: *(A, B, C, D, E, F, G, H), spec: Spec) -> bool {
    container_supports(spec)
  }
}

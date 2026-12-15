module default;

/// Returns `T::default()` through one bound.
///
/// A generated implementation calls this function when it needs the default of
/// a field type it cannot spell as a type argument. Calling `A::default()` and
/// `B::default()` directly in a tuple impl is ambiguous when both parameters
/// have the same trait bound, so the tuple implementations use this function
/// too.
public func default_of<T: Default>() -> T {
  T::default()
}

impl<A: Default> Default for (A,) {
  func default() -> (A,) {
    (default_of::<A>(),)
  }
}

impl<A: Default, B: Default> Default for (A, B) {
  func default() -> (A, B) {
    (default_of::<A>(), default_of::<B>())
  }
}

impl<A: Default, B: Default, C: Default> Default for (A, B, C) {
  func default() -> (A, B, C) {
    (default_of::<A>(), default_of::<B>(), default_of::<C>())
  }
}

impl<A: Default, B: Default, C: Default, D: Default> Default for (A, B, C, D) {
  func default() -> (A, B, C, D) {
    (
      default_of::<A>(),
      default_of::<B>(),
      default_of::<C>(),
      default_of::<D>(),
    )
  }
}

impl<A: Default, B: Default, C: Default, D: Default, E: Default> Default
  for (A, B, C, D, E) {
  func default() -> (A, B, C, D, E) {
    (
      default_of::<A>(),
      default_of::<B>(),
      default_of::<C>(),
      default_of::<D>(),
      default_of::<E>(),
    )
  }
}

impl<A: Default, B: Default, C: Default, D: Default, E: Default, F: Default>
  Default for (A, B, C, D, E, F) {
  func default() -> (A, B, C, D, E, F) {
    (
      default_of::<A>(),
      default_of::<B>(),
      default_of::<C>(),
      default_of::<D>(),
      default_of::<E>(),
      default_of::<F>(),
    )
  }
}

impl<
    A: Default,
    B: Default,
    C: Default,
    D: Default,
    E: Default,
    F: Default,
    G: Default,
  > Default for (A, B, C, D, E, F, G) {
  func default() -> (A, B, C, D, E, F, G) {
    (
      default_of::<A>(),
      default_of::<B>(),
      default_of::<C>(),
      default_of::<D>(),
      default_of::<E>(),
      default_of::<F>(),
      default_of::<G>(),
    )
  }
}

impl<
    A: Default,
    B: Default,
    C: Default,
    D: Default,
    E: Default,
    F: Default,
    G: Default,
    H: Default,
  > Default for (A, B, C, D, E, F, G, H) {
  func default() -> (A, B, C, D, E, F, G, H) {
    (
      default_of::<A>(),
      default_of::<B>(),
      default_of::<C>(),
      default_of::<D>(),
      default_of::<E>(),
      default_of::<F>(),
      default_of::<G>(),
      default_of::<H>(),
    )
  }
}

impl<
    A: Default,
    B: Default,
    C: Default,
    D: Default,
    E: Default,
    F: Default,
    G: Default,
    H: Default,
    I: Default,
  > Default for (A, B, C, D, E, F, G, H, I) {
  func default() -> (A, B, C, D, E, F, G, H, I) {
    (
      default_of::<A>(),
      default_of::<B>(),
      default_of::<C>(),
      default_of::<D>(),
      default_of::<E>(),
      default_of::<F>(),
      default_of::<G>(),
      default_of::<H>(),
      default_of::<I>(),
    )
  }
}

impl<
    A: Default,
    B: Default,
    C: Default,
    D: Default,
    E: Default,
    F: Default,
    G: Default,
    H: Default,
    I: Default,
    J: Default,
  > Default for (A, B, C, D, E, F, G, H, I, J) {
  func default() -> (A, B, C, D, E, F, G, H, I, J) {
    (
      default_of::<A>(),
      default_of::<B>(),
      default_of::<C>(),
      default_of::<D>(),
      default_of::<E>(),
      default_of::<F>(),
      default_of::<G>(),
      default_of::<H>(),
      default_of::<I>(),
      default_of::<J>(),
    )
  }
}

impl<
    A: Default,
    B: Default,
    C: Default,
    D: Default,
    E: Default,
    F: Default,
    G: Default,
    H: Default,
    I: Default,
    J: Default,
    K: Default,
  > Default for (A, B, C, D, E, F, G, H, I, J, K) {
  func default() -> (A, B, C, D, E, F, G, H, I, J, K) {
    (
      default_of::<A>(),
      default_of::<B>(),
      default_of::<C>(),
      default_of::<D>(),
      default_of::<E>(),
      default_of::<F>(),
      default_of::<G>(),
      default_of::<H>(),
      default_of::<I>(),
      default_of::<J>(),
      default_of::<K>(),
    )
  }
}

impl<
    A: Default,
    B: Default,
    C: Default,
    D: Default,
    E: Default,
    F: Default,
    G: Default,
    H: Default,
    I: Default,
    J: Default,
    K: Default,
    L: Default,
  > Default for (A, B, C, D, E, F, G, H, I, J, K, L) {
  func default() -> (A, B, C, D, E, F, G, H, I, J, K, L) {
    (
      default_of::<A>(),
      default_of::<B>(),
      default_of::<C>(),
      default_of::<D>(),
      default_of::<E>(),
      default_of::<F>(),
      default_of::<G>(),
      default_of::<H>(),
      default_of::<I>(),
      default_of::<J>(),
      default_of::<K>(),
      default_of::<L>(),
    )
  }
}

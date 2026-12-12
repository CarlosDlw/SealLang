module mem;

use clone::Clone;
use default::Default;

/// Consumes `value` without running its destructor.
///
/// `forget` takes ownership of the value, so a non-`Copy` argument cannot be
/// used afterward. No destructor, drop glue, allocation, or free runs for the
/// forgotten value: any resources it owns are leaked on purpose.
///
/// The operation is safe. A leaked value cannot make memory unsafe, although
/// forgetting an owner of a heap allocation leaks that allocation.
///
/// `forget` is not a `const` function. A direct call is compiled to a no-op
/// after evaluating its argument; an indirect call still consumes the argument
/// without dropping it.
public func forget<T>(value: T) {
  __forget(value);
}

/// Swaps two initialized values through exclusive references.
///
/// The values move between the two places without being copied. No destructor
/// runs during the swap, and each value is dropped exactly once when its new
/// owner leaves scope. Passing the same pointer for both arguments is a no-op.
///
/// Both places must be initialized for the whole call, aligned, and valid for
/// reads and writes. For a non-`Copy` `T`, the caller must not access either
/// place through another alias while the exclusive references are live.
public func swap<T>(left: *mut T, right: *mut T) {
  if (left as *raw mut T).addr() == (right as *raw mut T).addr() {
    return;
  }
  let temporary = unsafe { (left as *raw mut T).read() };
  unsafe { (left as *raw mut T).write((right as *raw mut T).read()) };
  unsafe { (right as *raw mut T).write(temporary); }
}

/// Replaces the value behind `dest` with `src` and returns the old value.
///
/// The old value moves out without running a destructor; the caller receives
/// it and drops it normally unless it moves it again. `src` moves into the
/// destination. The destination must be initialized and valid for reads and
/// writes for the whole call.
public func replace<T>(dest: *mut T, src: T) -> T {
  let old = unsafe { (dest as *raw mut T).read() };
  unsafe { (dest as *raw mut T).write(src); }
  old
}

/// Replaces the value behind `dest` with `T::default()` and returns the old
/// value.
///
/// This is `replace(dest, T::default())`. If constructing the default panics,
/// the destination is untouched. The destination must be initialized and valid
/// for reads and writes for the whole call.
public func take<T: Default>(dest: *mut T) -> T {
  replace(dest, T::default())
}

/// Stores a `T` without running its destructor.
///
/// Dropping a `ManuallyDrop<T>` never drops the wrapped value. The caller
/// recovers it with [`into_inner`](ManuallyDrop::into_inner), reads it out with
/// [`take`](ManuallyDrop::take), or runs its destructor explicitly with
/// [`drop`](ManuallyDrop::drop). The field is private, so every way to observe
/// the value is one of those operations.
///
/// `ManuallyDrop<T>` has the size and alignment of `T` and is `Copy` when `T`
/// is `Copy`. It does not allocate and does not own its storage separately.
///
/// Currently the declaration keeps `T: Sized`. The `?Sized` form needs the
/// dereference traits so a borrowed payload can be observed; without them only
/// the explicit destructor would be usable, because `new`, `into_inner`, and
/// `take` move `T` by value. This is a container limitation, not part of the
/// `ManuallyDrop` contract.
public struct ManuallyDrop<T> {
  value: T,
}

// A dropless wrapper is `Copy` when its payload is: copying duplicates the
// stored bytes and runs no destructor, which is exactly the wrapper's contract.
impl<T: Copy> Copy for ManuallyDrop<T> {}

// Cloning the payload does not run a destructor either, so the wrapper keeps
// its contract: no drop is scheduled for the copy.
impl<T: Clone> Clone for ManuallyDrop<T> {
  func clone(self: *ManuallyDrop<T>) -> ManuallyDrop<T> {
    ManuallyDrop::new((*self).value.clone())
  }
}

impl<T> ManuallyDrop<T> {
  /// Wraps `value` without scheduling its destructor.
  ///
  /// The value is moved into the wrapper. It is not dropped when the wrapper
  /// goes out of scope; recover it explicitly.
  public const func new(value: T) -> ManuallyDrop<T> {
    ManuallyDrop { value: value }
  }

  /// Extracts the wrapped value.
  ///
  /// The wrapper is consumed. The returned `T` follows the ordinary ownership
  /// rules: it is dropped normally at the end of its scope unless moved again.
  public const func into_inner(self: ManuallyDrop<T>) -> T {
    self.value
  }

  /// Reads the wrapped value without consuming the wrapper.
  ///
  /// # Safety
  ///
  /// The caller must not read, move, or drop the same wrapped value again
  /// unless it first writes a new value into the wrapper. For a non-`Copy`
  /// `T`, this is a move out of borrowed storage.
  public unsafe func take(self: *mut ManuallyDrop<T>) -> T {
    unsafe { (self as *raw mut ManuallyDrop<T> as *raw mut T).read() }
  }

  /// Drops the wrapped value in place, leaving the wrapper with no value to
  /// recover.
  ///
  /// # Safety
  ///
  /// The caller must not read, move, or drop the same wrapped value again
  /// unless it first writes a new value into the wrapper. This is the explicit
  /// destructor that `ManuallyDrop` otherwise suppresses.
  public unsafe func drop(self: *mut ManuallyDrop<T>) {
    unsafe { drop(*(self as *raw mut ManuallyDrop<T> as *raw mut T)) }
  }
}

/// A value that may be uninitialized.
///
/// `MaybeUninit<T>` has the size and alignment of `T` and never runs `T`'s
/// destructor. It is `Copy` when `T` is `Copy`. The two fields are private, so
/// the only constructors are [`uninit`](MaybeUninit::uninit),
/// [`new`](MaybeUninit::new), and the unsafe [`zeroed`](MaybeUninit::zeroed).
///
/// Every operation that observes, moves, or drops the stored value is
/// `unsafe`: the caller must prove that the value was initialized with `T`.
/// The wrapper does not track initialization at run time, and it does not
/// change the pointee's provenance, lifetime, or aliasing rules.
public union MaybeUninit<T> {
  value: ManuallyDrop<T>,
  uninit: (),
}

// A union is `Copy` only when every field is. `ManuallyDrop<T>` is dropless and
// `Copy` for `T: Copy`, so duplication is a byte copy with no destructor.
impl<T: Copy> Copy for MaybeUninit<T> {}

impl<T> MaybeUninit<T> {
  /// Creates a value that is not initialized.
  ///
  /// No bytes of `T` are written. Reading the value before
  /// [`write`](MaybeUninit::write) or [`new`](MaybeUninit::new) is undefined
  /// behavior.
  public const func uninit() -> MaybeUninit<T> {
    MaybeUninit { uninit: () }
  }

  /// Creates a value initialized with `value`.
  ///
  /// The stored value is not dropped when the `MaybeUninit` goes out of scope.
  /// Recover it with [`assume_init`](MaybeUninit::assume_init) or
  /// [`assume_init_read`](MaybeUninit::assume_init_read).
  public const func new(value: T) -> MaybeUninit<T> {
    MaybeUninit { value: ManuallyDrop { value: value } }
  }

  /// Creates a value whose bytes are all zero.
  ///
  /// # Safety
  ///
  /// The all-zero byte pattern is not valid for every type. The caller must
  /// establish that `T` accepts it, exactly as with an uninitialized byte
  /// buffer becoming a `T`. The operation writes the bytes at run time, so it
  /// is not a constant function.
  public unsafe func zeroed() -> MaybeUninit<T> {
    let mut value: MaybeUninit<T> = MaybeUninit::uninit();
    let bytes = value.as_mut_ptr() as *raw mut u8;
    let size = size_of::<T>();
    let mut index = 0usize;
    unsafe {
      while index < size {
        bytes.add(index).write(0u8);
        index += 1;
      }
    }
    value
  }

  /// Stores `value`, replacing the previous contents without dropping them.
  ///
  /// The previous value, if any, is overwritten. The new value is not dropped
  /// when the `MaybeUninit` goes out of scope; recover it explicitly.
  public func write(self: *mut MaybeUninit<T>, value: T) {
    (*self).value = ManuallyDrop { value: value };
  }

  /// Returns a raw pointer to the stored value.
  ///
  /// The pointer is valid for reads only after the value is initialized, and
  /// it carries no ownership. It does not require `unsafe` to form.
  public const func as_ptr(self: *MaybeUninit<T>) -> *raw T {
    self as *raw MaybeUninit<T> as *raw T
  }

  /// Returns a mutable raw pointer to the stored value.
  ///
  /// The pointer is valid for reads and writes only after the value is
  /// initialized where required, and it carries no ownership.
  public func as_mut_ptr(self: *mut MaybeUninit<T>) -> *raw mut T {
    self as *raw mut MaybeUninit<T> as *raw mut T
  }

  /// Extracts the value, leaving the `MaybeUninit` without an active value.
  ///
  /// # Safety
  ///
  /// The value must be initialized. The caller owns the result; the source
  /// `MaybeUninit` is consumed and runs no destructor.
  public const unsafe func assume_init(self: MaybeUninit<T>) -> T {
    let wrapper = unsafe { self.value };
    wrapper.value
  }

  /// Reads the value without consuming the `MaybeUninit`.
  ///
  /// # Safety
  ///
  /// The value must be initialized. The caller owns the result and must not
  /// read, move, or drop the same stored value again unless it is first
  /// reinitialized. For a non-`Copy` `T`, this is a move out of borrowed
  /// storage.
  public const unsafe func assume_init_read(self: *MaybeUninit<T>) -> T {
    unsafe { self.as_ptr().read() }
  }

  /// Borrows the initialized value.
  ///
  /// # Safety
  ///
  /// The value must be initialized for the whole life of the returned
  /// reference.
  public const unsafe func assume_init_ref(self: *MaybeUninit<T>) -> *T {
    unsafe { &(*self).value.value }
  }

  /// Borrows the initialized value exclusively.
  ///
  /// # Safety
  ///
  /// The value must be initialized for the whole life of the returned
  /// exclusive reference, and no other access to the same value may overlap
  /// it.
  public unsafe func assume_init_mut(self: *mut MaybeUninit<T>) -> *mut T {
    unsafe { raw_view(self.as_mut_ptr()) }
  }

  /// Drops the initialized value in place.
  ///
  /// # Safety
  ///
  /// The value must be initialized. After the call the `MaybeUninit` has no
  /// active value. Dropping it again without reinitializing is undefined
  /// behavior.
  public unsafe func assume_init_drop(self: *mut MaybeUninit<T>) {
    unsafe { drop(*self.as_mut_ptr()) }
  }
}

# `Option<T>`

`core::option` declares:

```seal
module option;

public enum Option<T> {
  Some(T),
  None,
}

impl<T: Copy> Copy for Option<T> {}
```

`Option` is a nominal enum. It is `Copy` exactly when `T` is `Copy`, so an
`Option<i32>` is copied by assignment and by-value call, while an
`Option<String>` or another non-`Copy` payload is moved. Matching a non-`Copy`
payload moves it out of the variant, and the receiver of a by-value method is
consumed. The conditional implementation follows the payload: no operation can
copy a non-`Copy` value through the option.
The qualified spelling is canonical, and the prelude also publishes `Some` and
`None` as value constructors:

```seal
func option_or(value: Option<i32>, fallback: i32) -> i32 {
  match value {
    Option::Some(inner) => inner,
    Option::None => fallback,
  }
}

func option_or_unqualified(value: Option<i32>, fallback: i32) -> i32 {
  match value {
    Some(inner) => inner,
    None => fallback,
  }
}
```

Import `core::option::Option::{Some, None}` or
`std::option::Option::{Some, None}` when the prelude is disabled.

## Receiver and payload rules

The method surface uses three receiver forms consistently:

| Receiver | Effect |
|----------|--------|
| `self: Option<T>` | consumes the option and may move the payload |
| `self: *Option<T>` | borrows the option; payload access is shared |
| `self: *mut Option<T>` | borrows the option exclusively; payload access may write |

A method call auto-borrows or moves the receiver according to the declaration.
`unwrap`, `map`, `and`, and the other by-value methods consume the option.
`is_some`, `as_ref`, and the other borrowing methods leave it usable.
Non-`Copy` payloads are never cloned implicitly.

## Queries

| Method | Result | Contract |
|--------|--------|----------|
| `is_some(self: *Option<T>) -> bool` | `bool` | `true` for `Some`, `false` for `None` |
| `is_none(self: *Option<T>) -> bool` | `bool` | `true` for `None`, `false` for `Some` |
| `is_some_and<F: FnOnce(T) -> bool>(self: Option<T>, predicate: F) -> bool` | `bool` | consumes the payload and runs `predicate` only for `Some`; `None` is `false` |
| `is_none_or<F: FnOnce(T) -> bool>(self: Option<T>, predicate: F) -> bool` | `bool` | runs `predicate` only for `Some`; `None` is `true` |

```seal
let some = Option::Some(41);
let none = Option::<i32>::None;

if some.is_some() && !none.is_none() {
  return 1;
}
if !some.is_some_and(|value: i32| -> bool { value == 41 }) {
  return 2;
}
if !none.is_none_or(|value: i32| -> bool { value == 0 }) {
  return 3;
}
```

`is_some_and` and `is_none_or` move the option. After the call the payload is
gone, whether the predicate accepted it or not.

## Borrowing views

| Method | Result | Contract |
|--------|--------|----------|
| `as_ref(self: *Option<T>) -> Option<*T>` | shared view | borrows the payload without moving it |
| `as_mut(self: *mut Option<T>) -> Option<*mut T>` | exclusive view | borrows the payload for mutation without moving it |

The returned view keeps the loan on the source option for as long as the view is
used. `as_ref` is the tool for inspecting a non-`Copy` payload before deciding
whether to consume the option; `as_mut` is the tool for editing it in place.

```seal
let option = Option::Some(Token { value: 41 });
let view = match option.as_ref() {
  Option::Some(value) => value,
  Option::None => return 1,
};
if (*view).value != 41 || !option.is_some() {
  return 2;
}
```

`copied` is available on the reference-shaped instantiations
`Option<*T>` and `Option<*mut T>` when `T: Copy`. It consumes the option and
copies the referenced payload out; `None` stays `None`. The operation is safe
because a Seal reference is valid by construction. It is not available for
`Option<*raw T>`, where dereferencing would require `unsafe`.

```seal
let value = 41;
let shared: Option<*i32> = Option::Some(&value);
let copied = shared.copied();
if match copied {
  Option::Some(inner) => inner != 41,
  Option::None => true,
} {
  return 1;
}
```

## Mapping and fallbacks

| Method | Result | Contract |
|--------|--------|----------|
| `map<U, F: FnOnce(T) -> U>(self: Option<T>, f: F) -> Option<U>` | `Option<U>` | maps the payload; `None` stays `None` |
| `map_or<U, F: FnOnce(T) -> U>(self: Option<T>, default: U, f: F) -> U` | `U` | maps `Some`, returns the eagerly evaluated `default` for `None` |
| `map_or_else<U, D: FnOnce() -> U, F: FnOnce(T) -> U>(self: Option<T>, default: D, f: F) -> U` | `U` | runs `f` for `Some` or `default()` for `None`; only one runs |

```seal
let mapped: Option<i64> = Option::Some(41).map(
  |value: i32| -> i64 { value as i64 + 1 },
);
if match mapped {
  Option::Some(value) => value != 42,
  Option::None => true,
} {
  return 1;
}

if Option::Some(41).map_or(0, |value: i32| -> i32 { value + 1 }) != 42 {
  return 2;
}
if Option::<i32>::None.map_or(42, |value: i32| -> i32 { value + 1 }) != 42 {
  return 3;
}
```

`default` in `map_or` is evaluated before the call. Use `map_or_else` when the
fallback is expensive and must run only for `None`.

## Chaining and composition

| Method | Result | Contract |
|--------|--------|----------|
| `and<U>(self: Option<T>, other: Option<U>) -> Option<U>` | `Option<U>` | returns `other` for `Some`, otherwise `None` |
| `and_then<U, F: FnOnce(T) -> Option<U>>(self: Option<T>, f: F) -> Option<U>` | `Option<U>` | chains a fallible mapping; `None` skips `f` |
| `or(self: Option<T>, other: Option<T>) -> Option<T>` | `Option<T>` | returns this value for `Some`, otherwise `other` |
| `or_else<F: FnOnce() -> Option<T>>(self: Option<T>, f: F) -> Option<T>` | `Option<T>` | returns this value for `Some`, otherwise `f()` |
| `xor(self: Option<T>, other: Option<T>) -> Option<T>` | `Option<T>` | returns the payload only when exactly one side is `Some` |
| `zip<U>(self: Option<T>, other: Option<U>) -> Option<(T, U)>` | `Option<(T, U)>` | pairs two present payloads; otherwise `None` |
| `filter<P: FnOnce(*T) -> bool>(self: Option<T>, predicate: P) -> Option<T>` | `Option<T>` | keeps a present payload only when `predicate` accepts it |

```seal
let chained: Option<i32> = Option::Some(41).and_then(
  |value: i32| -> Option<i32> { Option::Some(value + 1) },
);
if match chained {
  Option::Some(value) => value != 42,
  Option::None => true,
} {
  return 1;
}

let pair = match Option::Some(40).zip(Option::Some(2u32)) {
  Option::Some(pair) => pair,
  Option::None => return 2,
};
if pair.0 != 40 || pair.1 != 2u32 {
  return 3;
}
```

`and` and `or` move the option that is not selected into the call and drop its
payload according to ordinary ownership rules. `filter` passes `*T` to the
predicate so the payload can be inspected without moving it; a rejected payload
is dropped. `zip` evaluates both operands and does not short-circuit.

## Extraction and panics

| Method | Result | Contract |
|--------|--------|----------|
| `unwrap(self: Option<T>) -> T` | `T` | returns `Some`; panics on `None` |
| `expect(self: Option<T>, message: *str) -> T` | `T` | returns `Some`; panics with `message` on `None` |
| `unwrap_or(self: Option<T>, default: T) -> T` | `T` | returns `Some`; returns `default` on `None` |
| `unwrap_or_else<F: FnOnce() -> T>(self: Option<T>, f: F) -> T` | `T` | returns `Some`; calls `f` on `None` |

```seal
if Option::Some(42).unwrap() != 42 {
  return 1;
}
if Option::<i32>::None.unwrap_or(42) != 42 {
  return 2;
}
if Option::<i32>::None.unwrap_or_else(|| -> i32 { 42 }) != 42 {
  return 3;
}
```

`unwrap` panics with:

```text
called `Option::unwrap()` on a `None` value
```

`expect` passes its `message` to `panic` unchanged. `unwrap` and `expect` carry
[`@track_caller`](../attributes.md#7-track_caller), so the report names the call
site in your code rather than the line inside the standard library. Panic is
aborting: the process terminates with status `101`, unwinding does not run, and
destructors are not executed. `unwrap_or` evaluates `default` eagerly; use
`unwrap_or_else` for a computed fallback.

## Insertion

| Method | Result | Contract |
|--------|--------|----------|
| `get_or_insert(self: *mut Option<T>, value: T) -> *mut T` | exclusive view | inserts `value` only when empty and returns a view of the stored payload |
| `get_or_insert_with<F: FnOnce() -> T>(self: *mut Option<T>, f: F) -> *mut T` | exclusive view | inserts `f()` only when empty and returns a view of the stored payload |
| `insert(self: *mut Option<T>, value: T) -> *mut T` | exclusive view | replaces the stored payload and returns a view of the new value |

```seal
let mut option: Option<i32> = Option::None;
let slot = option.get_or_insert(41);
*slot = 42;

let existing = option.get_or_insert(7);
*existing = 43;

if match option {
  Option::Some(value) => value != 43,
  Option::None => true,
} {
  return 1;
}
```

`get_or_insert` and `get_or_insert_with` leave an existing payload untouched;
only a previously empty option is initialized. `insert` always writes the new
value and drops the previous payload through the assignment. The returned
pointer is valid for as long as the exclusive loan of the option is live.

These three methods also carry `@track_caller`; their only panic branch reports
the caller's source location and can run only if the assignment above them fails
to store `Option::Some`.

## Conversion

`ok_or<E>(self: Option<T>, error: E) -> Result<T, E>` moves the option and
supplies the error for `None`. It is the explicit bridge used before propagating
an absent value into a `Result`:

```seal
func required(value: Option<i32>) -> Result<i32, i32> {
  value.ok_or(9)
}
```

See [`propagation.md`](propagation.md) for `?`, residual markers, and the
complete conversion contract.

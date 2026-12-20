# `core::borrow`

Key-preserving borrowing.

```seal
use core::borrow::Borrow;

fn key<'a, K, T: Borrow<'a, K>>(value: *'a T) -> *'a K {
  value.borrow()
}

let text = String::from_str("seal").unwrap();
let view = key(&text);
assert(view.len() == 4usize);
```

`Borrow` is the contract a container uses when it looks up an owned key
through a lighter borrowed form. The borrowed view and the owner must behave as
the same key: equality and hashing must agree, so borrowing a value never
changes the key it represents.

## Trait

```seal
public trait Borrow<'a, T: ?Sized> {
  func borrow(self: *'a Self) -> *'a T;
}
```

The returned reference is tied to the borrow of `self`. `T` may be unsized, so
a growable container can lend an owned string as `str` or a vector as a slice.
`Borrow` is not in either prelude; import `core::borrow::Borrow` or
`std::borrow::Borrow` where the bound or method is used. `std::borrow` is an
alias of `core::borrow`, so both paths name the same trait.

Use [`core::convert::AsRef`](convert.md) when only the view matters and the key
contract does not apply. `AsRef` promises a cheap view but does not promise that
the view compares or hashes the same as the owner.

## Standard library implementations

| Type | Borrowed type | Returned view |
|------|---------------|---------------|
| `String<A>` | `str` | the string content |
| `Vec<T, A>` | `[T]` | the initialized elements |
| `Box<T, A>` | `T` | the boxed value, for sized and unsized `T` |

## User implementations

```seal
struct Name {
  text: String,
}

impl<'a> Borrow<'a, str> for Name {
  func borrow(self: *'a Name) -> *'a str {
    (*self).text.as_str()
  }
}
```

An implementation returns a reference into the owner's own storage. It must not
allocate, and it must not change the equality or hash outcome. The lifetime
parameter `'a` ties the returned view to the receiver, so a borrowed key cannot
outlive the owner.

## Edge cases

- A borrowed key and its owner must hash identically. A wrapper that adds a
  prefix or normalizes case cannot use raw `Borrow` for a lookup unless the
  wrapper's `Hash` and `PartialEq` apply the same rule.
- Borrowing does not move or copy the owner. Mutating the owner while a view is
  live is rejected by the borrow checker.
- A `Box<T>` preserves the boxed value's key; borrowing a box does not borrow
  the allocation handle.
- `T` may be unsized. A sized-only view such as `String` or `Vec` belongs in
  `AsRef`, not in `Borrow<str>` or `Borrow<[T]>`.

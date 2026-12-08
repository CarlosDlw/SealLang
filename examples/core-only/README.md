# Core only

This project selects `stdlib = "core"`. Only `core` is injected; the hosted
`std` package and its operating-system dependencies are absent. The core
prelude still puts `Option` and `Result` in scope, with qualified variants:

```seal
func option_or(value: Option<i32>, fallback: i32) -> i32 {
  match value {
    Option::Some(inner) => inner,
    Option::None => fallback,
  }
}
```

`Option<T>` is `Copy` when `T` is `Copy`; `Result` is not `Copy`. Both propagate
with postfix `?` through the canonical `core` implementations. `Option::ok_or`,
`Result::map_err`, and `Result::ok` are the explicit conversions; no error
conversion is implicit.
`core::option::Option` is the canonical type also re-exported by `std`, and
`core::try_residual` declares the residual markers.

```console
$ seal run --bin core-only --project .
$ echo $?
0
$ seal test --project .
```

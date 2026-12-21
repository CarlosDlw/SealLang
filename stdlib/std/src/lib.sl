//! The std package root is a facade over the core modules. Re-exporting the
//! modules keeps `std::option::Option`, `std::result::Result`,
//! `std::try_residual`, `std::str`, `std::ptr::NonNull`, `std::from_str`, and
//! `std::mem::forget` as canonical aliases of the core declarations rather than new items. The
//! hosted `alloc`, `boxed`, `btreemap`, `btreeset`, `env`, `ffi`, `hashmap`,
//! `hashset`, `process`, `vec`, and `string` modules are declared by their own
//! source files and exposed through the package API.
public use core::option as option;
public use core::result as result;
public use core::try_residual as try_residual;
public use core::str as str;
public use core::ptr as ptr;
public use core::mem as mem;
public use core::default as default;
public use core::from_str as from_str;
public use core::cmp as cmp;
public use core::hash as hash;
public use core::convert as convert;
public use core::borrow as borrow;
public use core::error as error;

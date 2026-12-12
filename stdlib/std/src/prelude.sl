//! Names in this module are implicitly in scope in packages that select the
//! std prelude. The aliases preserve the canonical core identities.
module prelude;

public use core::clone::Clone;
public use core::cmp::Eq;
public use core::cmp::Ord;
public use core::cmp::Ordering;
public use core::cmp::PartialEq;
public use core::cmp::PartialOrd;
public use core::default::Default;
public use core::option::Option;
public use core::option::Option::{Some, None};
public use core::result::Result;
public use core::result::Result::{Ok, Err};
public use vec::Vec;
public use string::String;
public use vec::vec;
public use fmt::format;
public use fmt::Developer;
public use io::print;
public use io::println;
public use io::eprint;
public use io::eprintln;
public use core::matches::matches;
public use panic::assert;
public use panic::assert_eq;
public use panic::assert_ne;
public use panic::debug_assert;
public use panic::panic;
public use panic::todo;
public use panic::unreachable;
public use log::debug;
public use log::error;
public use log::info;
public use log::trace;
public use log::warn;

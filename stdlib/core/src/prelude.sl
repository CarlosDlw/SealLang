//! Names in this module are implicitly in scope in packages that select the
//! core prelude. The variant re-exports are canonical constructors and patterns.
module prelude;

public use clone::Clone;
public use cmp::Eq;
public use cmp::Ord;
public use cmp::Ordering;
public use cmp::PartialEq;
public use cmp::PartialOrd;
public use default::Default;
public use option::Option;
public use option::Option::{Some, None};
public use result::Result;
public use result::Result::{Ok, Err};
public use matches::matches;

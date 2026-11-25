module prelude;

// Names in this module are implicitly in scope in packages that select the
// std prelude. The aliases preserve the canonical core identities.
public use core::default::Default;
public use core::option::Option;
public use core::result::Result;

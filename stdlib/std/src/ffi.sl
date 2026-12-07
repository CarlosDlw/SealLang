//! C string interoperability.
//!
//! Seal and C disagree about strings: Seal separates a borrowed `*str` from an
//! owned `String`, while C passes a pointer to bytes terminated by a zero byte
//! and carries no length. This module bridges the two representations without
//! hiding the ownership difference.
//!
//! `CStr` is a borrowed view of a C string. It stores the bytes together with
//! the terminator, so its length is known, and its views carry the borrow of
//! the source (`from_bytes_with_nul`, `from_bytes_until_nul`) or of the owning
//! `CString` (`as_c_str`). A `CStr` created from a raw pointer carries the
//! caller's liveness contract in a synthetic borrow, because the compiler
//! cannot observe the allocation behind a C pointer.
//!
//! `CString` owns a NUL-terminated buffer allocated by a Seal allocator. The
//! buffer always ends in exactly one zero byte and never contains an interior
//! zero, so `as_ptr` can hand it to a C function. Dropping the `CString`
//! releases the buffer; C must never call `free` on it. `into_raw` and
//! `from_raw` transfer that ownership explicitly.
//!
//! The C scalar names (`c_char`, `c_int`, `c_void`, `size_t`, `intptr_t`, and
//! the rest) are built-in and target-correct; they are not declared here and do
//! not need to be imported. The module declares no `extern` functions, so it
//! does not reserve a libc symbol name that a user program may declare.
//!
//! Only five operations are unsafe: `CStr::from_ptr`,
//! `CStr::from_ptr_with_limit`, `CStr::from_bytes_with_nul_unchecked`,
//! `CString::from_vec_with_nul_unchecked`, and `CString::from_raw`. Every other
//! constructor, conversion, view, scan, and allocation is safe.

module ffi;

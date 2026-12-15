//! Portable filesystem access.
//!
//! The module is split across `fs/file.sl`, `fs/metadata.sl`,
//! `fs/read_dir.sl`, and `fs/ops.sl`, all in this module. Path operands are
//! borrowed `Path` views over native OS bytes. Every operation reports
//! failures as `std::io::Error` with a stable `ErrorKind` and the raw
//! operating-system code when one exists.

module fs;

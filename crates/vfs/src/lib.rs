//! File identity, content, and position mapping for the Seal language server.
//!
//! The VFS is the single source of truth for "what is the text of this file
//! right now". It is independent of the language: it knows paths, file ids,
//! overlays, byte ranges, and line/column conversion, and nothing about
//! packages, modules, or diagnostics.
//!
//! # Snapshots
//!
//! A [`Vfs`] is immutable and shared through `Arc`. Mutations are collected in
//! a [`ChangeBatch`] and applied by [`Vfs::apply`], which returns a new
//! snapshot plus the deduplicated set of files whose effective text changed.
//! Workers hold a snapshot while the editor keeps typing; the main loop
//! produces the next snapshot without invalidating the one in use.
//!
//! # Layers
//!
//! Disk state and editor overlays are separate. The effective text of a file is
//! its overlay when the document is open, otherwise its disk state. A watcher
//! event for an open document updates the disk shadow and never overwrites the
//! editor's text.
//!
//! # Positions
//!
//! [`LineIndex`] maps between byte offsets and zero-based line/column
//! positions in UTF-8, UTF-16, or UTF-32 columns. Every conversion clamps
//! instead of panicking: a position past the end of a line maps to the line
//! end, and a position inside a character maps to the start of that character.
//!
//! # Error identity
//!
//! [`FileId`] values are stable for the life of the process. A path that is
//! deleted and recreated keeps its id, so caches and indexes stay valid.

#![warn(missing_docs)]

mod change;
mod content;
mod edit;
mod file_id;
mod line_index;
mod path;
mod range;
mod vfs;

#[cfg(test)]
mod tests;

pub use change::{Change, ChangeBatch, ChangedFile, VfsChange};
pub use content::{FileState, Overlay, UnreadableReason};
pub use edit::{EditError, splice};
pub use file_id::FileId;
pub use line_index::{LineIndex, LineIndexError, PositionEncoding, TextBuffer};
pub use path::{PathError, VfsPath};
pub use range::TextRange;
pub use vfs::Vfs;

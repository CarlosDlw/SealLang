//! Members of a receiver type.
//!
//! The collector resolves the receiver to a nominal identity stored by the
//! semantic snapshot, then reads that declaration's fields, variants, and
//! methods from the package facts. Primitive, array, slice, string, pointer,
//! tuple, `dyn Trait`, and bounded type-parameter receivers use the same
//! pipeline with their own member source.
//!
//! The walk is shared: completion turns what it finds into ranked items, and
//! signature help keeps the declarations named like a callee.

mod collector;
mod details;
mod fallback;
mod pattern;
mod resolve;
mod sink;
mod types;

use std::collections::HashSet;

use seal_ide_db::{DeclKey, MemberFacts, RootDatabase};
use seal_vfs::FileId;

use crate::{Cancellable, CancellationToken};

pub(crate) use collector::{Collector, MemberSink, Substitutions};
pub(crate) use details::{
    intrinsic_parameter, intrinsic_return, method_owner, method_shape, substitute_text,
    substitution_map,
};
pub(crate) use resolve::{
    TypeInfo, item_facts, receiver_info, resolve_named_item, resolve_named_item_at,
    resolve_type_key_at, visible_bindings,
};
pub(crate) use types::{member_visible, primitive_or_intrinsic};

use super::CompletionOptions;
use super::context::{CursorContext, PathContext};
use super::ranking::Candidate;

use sink::CompletionSink;

/// Adds every member legal at the cursor.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect(
    db: &RootDatabase,
    file: FileId,
    parse: &seal_ide_db::Parse,
    text: &str,
    offset: u32,
    context: &CursorContext,
    options: CompletionOptions,
    cancel: &CancellationToken,
    push: &mut impl FnMut(Candidate),
) -> Cancellable<()> {
    cancel.check()?;
    let mut sink = CompletionSink::new(db, file, options, push);
    let mut collector = Collector {
        db,
        file,
        parse,
        text,
        offset,
        cancel,
        sink: &mut sink,
    };
    match context {
        CursorContext::Member { receiver } => collector.value_members(*receiver)?,
        CursorContext::Path(PathContext::Associated {
            base,
            missing_separator,
            wanted,
        }) => {
            collector.associated_members(*base, *missing_separator, *wanted)?;
        }
        CursorContext::StructField(field) => collector.literal_fields(field)?,
        _ => {}
    }
    cancel.check()?;
    Ok(())
}

/// Returns every receiver method named `name` reachable on `info`.
///
/// The walk answers with each distinct declaration, in traversal order: an
/// inherent method before a `Deref` target's, and each trait bound in the order
/// it was written. A name declared by two types therefore yields two members
/// instead of one guess.
#[allow(clippy::too_many_arguments)]
pub(crate) fn receiver_members_named(
    db: &RootDatabase,
    file: FileId,
    parse: &seal_ide_db::Parse,
    text: &str,
    offset: u32,
    info: &TypeInfo,
    name: &str,
    cancel: &CancellationToken,
) -> Cancellable<Vec<MemberFacts>> {
    let found = receiver_member_named(db, file, parse, text, offset, info, name, cancel)?;
    Ok(found.into_iter().map(|(member, _)| member).collect())
}

/// Returns the first receiver method named `name`, with its substitutions.
///
/// The substitutions render the method's signature in terms of the receiver,
/// which is what a call chain needs: the result of `values.first()` keeps the
/// element type of `values`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn receiver_member_named(
    db: &RootDatabase,
    file: FileId,
    parse: &seal_ide_db::Parse,
    text: &str,
    offset: u32,
    info: &TypeInfo,
    name: &str,
    cancel: &CancellationToken,
) -> Cancellable<Option<(MemberFacts, Substitutions)>> {
    let mut sink = NamedSink {
        db,
        file,
        name,
        members: Vec::new(),
        seen: HashSet::new(),
    };
    let mut collector = Collector {
        db,
        file,
        parse,
        text,
        offset,
        cancel,
        sink: &mut sink,
    };
    collector.members_of(info)?;
    Ok(sink.members.into_iter().next())
}

/// Returns the impl blocks whose self type has no declaration.
///
/// `str` has no declaration, so its inherent impl methods live in the core
/// package's primitive table rather than on a nominal type. The current
/// package is consulted first so a trait impl declared in the workspace is
/// visible, then the core package for the standard library's blocks. The table
/// is shared with the call-chain resolver in [`super::members::fallback`].
pub(crate) fn primitive_impl_entries(
    db: &RootDatabase,
    file: FileId,
) -> Vec<(String, Vec<MemberFacts>)> {
    let Some(project) = db.project() else {
        return Vec::new();
    };
    let current = project.package_of_file(file);
    let mut entries = Vec::new();
    // The current package's semantics are already part of this request's
    // snapshot; reusing them avoids lowering the package a second time.
    if let Some(snapshot) = db.semantic_snapshot(file) {
        for (key, members) in snapshot.package.primitive_impl_entries() {
            entries.push((key.to_owned(), members.to_vec()));
        }
    }
    if let Some(core) = project
        .packages
        .iter()
        .position(|package| package.name == "core")
        && Some(core) != current
        && let Some(semantics) = db.package_semantics(core)
    {
        for (key, members) in semantics.primitive_impl_entries() {
            entries.push((key.to_owned(), members.to_vec()));
        }
    }
    entries
}

/// Keeps every declaration named like the callee.
struct NamedSink<'a> {
    db: &'a RootDatabase,
    file: FileId,
    name: &'a str,
    members: Vec<(MemberFacts, Substitutions)>,
    seen: HashSet<DeclKey>,
}

impl MemberSink for NamedSink<'_> {
    fn method(&mut self, member: &MemberFacts, _owner: &str, map: &Substitutions) {
        if member.name != self.name || !member_visible(self.db, self.file, member) {
            return;
        }
        if !self.seen.insert(member.key) {
            return;
        }
        self.members.push((member.clone(), map.clone()));
    }
}

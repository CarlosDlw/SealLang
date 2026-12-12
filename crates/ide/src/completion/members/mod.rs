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
    intrinsic_parameter, intrinsic_return, method_owner, substitute_text, substitution_map,
};
pub(crate) use resolve::{
    TypeInfo, item_facts, receiver_info, resolve_named_item, resolve_named_item_at,
    visible_bindings,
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
    Ok(sink.members)
}

/// Keeps every declaration named like the callee.
struct NamedSink<'a> {
    db: &'a RootDatabase,
    file: FileId,
    name: &'a str,
    members: Vec<MemberFacts>,
    seen: HashSet<DeclKey>,
}

impl MemberSink for NamedSink<'_> {
    fn method(&mut self, member: &MemberFacts, _owner: &str, _map: &Substitutions) {
        if member.name != self.name || !member_visible(self.db, self.file, member) {
            return;
        }
        if !self.seen.insert(member.key) {
            return;
        }
        self.members.push(member.clone());
    }
}

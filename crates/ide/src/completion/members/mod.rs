//! Members of a receiver type.
//!
//! The collector resolves the receiver to a nominal identity stored by the
//! semantic snapshot, then reads that declaration's fields, variants, and
//! methods from the package facts. Primitive, array, slice, string, pointer,
//! tuple, `dyn Trait`, and bounded type-parameter receivers use the same
//! pipeline with their own member source.

mod collector;
mod details;
mod fallback;
mod resolve;
mod types;

use seal_ide_db::RootDatabase;
use seal_vfs::FileId;

use crate::{Cancellable, CancellationToken};

pub(crate) use details::{substitute_text, substitution_map};
pub(crate) use resolve::{TypeInfo, item_facts, receiver_info, resolve_named_item};
pub(crate) use types::{member_visible, primitive_or_intrinsic};

use super::CompletionOptions;
use super::context::{CursorContext, PathContext};
use super::ranking::Candidate;

use collector::Collector;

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
    let mut collector = Collector {
        db,
        file,
        parse,
        text,
        offset,
        options,
        cancel,
        push,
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

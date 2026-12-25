//! Pattern completion.
//!
//! A pattern offers the variants of the scrutinee's enum, the named fields of
//! a struct or variant pattern that are not written yet, the wildcard, and the
//! boolean literals. An unknown scrutinee yields no variants instead of a
//! global name dump.

use std::collections::HashSet;

use seal_ide_db::{DefKind, MemberKind, RootDatabase};
use seal_vfs::FileId;

use crate::{
    Cancellable, CancellationToken, CompletionInsert, CompletionKind, CompletionLabelDetail,
    CompletionOrigin,
};

use super::CompletionOptions;
use super::context::PatternPosition;
use super::members::{
    self, TypeInfo, item_facts, member_visible, substitute_text, substitution_map,
};
use super::ranking::{Bucket, Candidate, escape_snippet};
use super::scope::origin_of_file;

/// Adds the variants or named fields legal in a pattern.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    offset: u32,
    position: &PatternPosition,
    options: CompletionOptions,
    cancel: &CancellationToken,
    push: &mut impl FnMut(Candidate),
) -> Cancellable<()> {
    cancel.check()?;
    let info = position
        .scrutinee
        .and_then(|scrutinee| members::receiver_info(db, file, text, scrutinee, cancel));
    if position.fields {
        if let Some(info) = info {
            fields(db, file, &info, position, options, cancel, push)?;
        }
        return Ok(());
    }
    push_keyword("_", push);
    push_keyword("true", push);
    push_keyword("false", push);
    push_binding_forms(push);
    let Some(info) = info else {
        return Ok(());
    };
    let Some(key) = info.key else {
        return Ok(());
    };
    let Some(item) = item_facts(db, key) else {
        return Ok(());
    };
    if item.kind != DefKind::Enum {
        return Ok(());
    }
    let _ = offset;
    let mut seen = HashSet::new();
    for variant in item
        .members
        .iter()
        .filter(|member| member.kind == MemberKind::Variant)
    {
        cancel.check()?;
        if !member_visible(db, file, variant) || !seen.insert(variant.name.clone()) {
            continue;
        }
        push(
            Candidate::new(
                variant.name.clone(),
                CompletionKind::Variant,
                Bucket::Variant,
                origin_of_file(db, file, variant.key.file),
            )
            .with_key(variant.key)
            .with_detail(format!("variant of {}", item.name))
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some(format!("variant of {}", item.name)),
            })
            .with_scope(format!("pattern:{}:{}", item.name, variant.name)),
        );
    }
    Ok(())
}

/// Adds the named fields of a struct or variant pattern.
#[allow(clippy::too_many_arguments)]
fn fields(
    db: &RootDatabase,
    file: FileId,
    info: &TypeInfo,
    position: &PatternPosition,
    options: CompletionOptions,
    cancel: &CancellationToken,
    push: &mut impl FnMut(Candidate),
) -> Cancellable<()> {
    let Some(key) = info.key else {
        return Ok(());
    };
    let Some(item) = item_facts(db, key) else {
        return Ok(());
    };
    let map = substitution_map(&item, &info.display);
    let written: HashSet<&str> = position.written.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let mut emit = |field: &seal_ide_db::MemberFacts, owner: &str| {
        if written.contains(field.name.as_str())
            || !member_visible(db, file, field)
            || !seen.insert(field.name.clone())
        {
            return;
        }
        let ty = field
            .ty
            .as_deref()
            .map(|ty| substitute_text(ty, &map, &field.generics))
            .unwrap_or_else(|| "()".to_owned());
        let insert = if options.snippets {
            CompletionInsert::Snippet(format!("{}: $0", escape_snippet(&field.name)))
        } else {
            CompletionInsert::Text(field.name.clone())
        };
        push(
            Candidate::new(
                field.name.clone(),
                CompletionKind::Field,
                Bucket::Field,
                origin_of_file(db, file, field.key.file),
            )
            .with_key(field.key)
            .with_insert(insert)
            .with_detail(format!("{}: {ty}", field.name))
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some(format!("field of {owner}")),
            })
            .with_scope(format!("pattern:{owner}:{}:field", field.name)),
        );
    };
    match (&position.variant, item.kind) {
        (Some(variant), DefKind::Enum) => {
            let Some(variant) = item
                .members
                .iter()
                .find(|member| member.kind == MemberKind::Variant && member.name == *variant)
            else {
                return Ok(());
            };
            let owner = format!("{}::{}", item.name, variant.name);
            for field in &variant.fields {
                cancel.check()?;
                emit(field, &owner);
            }
        }
        (None, DefKind::Struct | DefKind::Union) => {
            for field in item
                .members
                .iter()
                .filter(|member| member.kind == MemberKind::Field)
            {
                cancel.check()?;
                emit(field, &item.name);
            }
        }
        _ => {}
    }
    Ok(())
}

fn push_keyword(label: &str, push: &mut impl FnMut(Candidate)) {
    push(
        Candidate::new(
            label,
            CompletionKind::Keyword,
            Bucket::Keyword,
            CompletionOrigin::CurrentFile,
        )
        .with_scope("pattern-keyword"),
    );
}

/// Adds the binding-modifier forms legal in a pattern.
fn push_binding_forms(push: &mut impl FnMut(Candidate)) {
    for spelling in ["ref", "mut", "ref mut"] {
        push_keyword(spelling, push);
    }
}

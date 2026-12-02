//! The completion representation of the members a walk discovers.
//!
//! Every member becomes one ranked item. Deduplication is by name and kind per
//! receiver level, so a `Deref` step still offers a method the outer type also
//! declares, exactly as before the walk was shared with signature help.

use std::collections::HashSet;

use seal_ide_db::{MemberFacts, RootDatabase};
use seal_methods::{MethodDef, MethodOwner};
use seal_vfs::FileId;

use crate::{CompletionInsert, CompletionKind, CompletionLabelDetail, CompletionOrigin};

use super::super::CompletionOptions;
use super::super::ranking::{Bucket, Candidate, escape_snippet};
use super::super::scope::origin_of_file;
use super::collector::{MemberSink, Substitutions};
use super::details::{intrinsic_signature, substitute_text};
use super::types::member_visible;

/// Builds completion items from the members a walk discovers.
pub(super) struct CompletionSink<'a, F> {
    db: &'a RootDatabase,
    file: FileId,
    options: CompletionOptions,
    push: &'a mut F,
    /// One accepted-name set per receiver level, with a base level for the
    /// walks that do not traverse a receiver type (associated paths, fields).
    levels: Vec<HashSet<(String, CompletionKind)>>,
}

impl<'a, F: FnMut(Candidate)> CompletionSink<'a, F> {
    /// Creates a sink that pushes into `push`.
    pub(super) fn new(
        db: &'a RootDatabase,
        file: FileId,
        options: CompletionOptions,
        push: &'a mut F,
    ) -> Self {
        Self {
            db,
            file,
            options,
            push,
            levels: vec![HashSet::new()],
        }
    }

    /// Emits one candidate.
    fn push_candidate(&mut self, candidate: Candidate) {
        (self.push)(candidate);
    }

    /// Returns whether this level has not offered `name` with `kind` yet.
    fn accept(&mut self, name: &str, kind: CompletionKind) -> bool {
        self.levels
            .last_mut()
            .is_some_and(|seen| seen.insert((name.to_owned(), kind)))
    }
}

impl<F: FnMut(Candidate)> MemberSink for CompletionSink<'_, F> {
    fn enter(&mut self) {
        self.levels.push(HashSet::new());
    }

    fn leave(&mut self) {
        // The base level outlives every receiver level.
        if self.levels.len() > 1 {
            self.levels.pop();
        }
    }

    fn field(
        &mut self,
        member: &MemberFacts,
        owner: &str,
        variant: Option<&str>,
        map: &Substitutions,
        literal: bool,
    ) {
        if !member_visible(self.db, self.file, member) {
            return;
        }
        if !self.accept(&member.name, CompletionKind::Field) {
            return;
        }
        let ty = member
            .ty
            .as_deref()
            .map(|ty| substitute_text(ty, map, &member.generics))
            .unwrap_or_else(|| "()".to_owned());
        let insert = if literal && self.options.snippets {
            CompletionInsert::Snippet(format!("{}: $0", escape_snippet(&member.name)))
        } else {
            CompletionInsert::Text(member.name.clone())
        };
        let description = match variant {
            Some(variant) => format!("field of {owner}::{variant}"),
            None => format!("field of {owner}"),
        };
        let origin = origin_of_file(self.db, self.file, member.key.file);
        self.push_candidate(
            Candidate::new(
                member.name.clone(),
                CompletionKind::Field,
                Bucket::Field,
                origin,
            )
            .with_key(member.key)
            .with_insert(insert)
            .with_detail(format!("{}: {ty}", member.name))
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some(description),
            })
            .with_scope(format!("member:{owner}:{}:field", member.name))
            .with_deprecated(member.deprecation.is_some()),
        );
    }

    fn method(&mut self, member: &MemberFacts, owner: &str, map: &Substitutions) {
        if !member_visible(self.db, self.file, member) {
            return;
        }
        if !self.accept(&member.name, CompletionKind::Method) {
            return;
        }
        let signature = member
            .signature
            .as_deref()
            .map(|signature| substitute_text(signature, map, &member.generics))
            .unwrap_or_else(|| format!("func {}", member.name));
        let description = format!("method of {owner}");
        let origin = origin_of_file(self.db, self.file, member.key.file);
        self.push_candidate(
            Candidate::new(
                member.name.clone(),
                CompletionKind::Method,
                Bucket::Method,
                origin,
            )
            .with_key(member.key)
            .with_detail(signature)
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some(description),
            })
            .with_scope(format!("member:{owner}:{}:method", member.name))
            .with_deprecated(member.deprecation.is_some()),
        );
    }

    fn associated_function(
        &mut self,
        member: &MemberFacts,
        owner: &str,
        map: &Substitutions,
        missing_separator: bool,
    ) {
        if !member_visible(self.db, self.file, member) {
            return;
        }
        if !self.accept(&member.name, CompletionKind::Function) {
            return;
        }
        let signature = member
            .signature
            .as_deref()
            .map(|signature| substitute_text(signature, map, &member.generics))
            .unwrap_or_else(|| format!("func {}", member.name));
        let candidate = Candidate::new(
            member.name.clone(),
            CompletionKind::Function,
            Bucket::Associated,
            origin_of_file(self.db, self.file, member.key.file),
        )
        .with_key(member.key)
        .with_detail(signature)
        .with_label_detail(CompletionLabelDetail {
            detail: None,
            description: Some(format!("associated function of {owner}")),
        })
        .with_scope(format!("member:{owner}:{}:associated", member.name))
        .with_deprecated(member.deprecation.is_some());
        self.push_candidate(with_separator(candidate, &member.name, missing_separator));
    }

    fn associated_type(&mut self, member: &MemberFacts, owner: &str, missing_separator: bool) {
        if !member_visible(self.db, self.file, member) {
            return;
        }
        if !self.accept(&member.name, CompletionKind::TypeAlias) {
            return;
        }
        let candidate = Candidate::new(
            member.name.clone(),
            CompletionKind::TypeAlias,
            Bucket::Associated,
            origin_of_file(self.db, self.file, member.key.file),
        )
        .with_key(member.key)
        .with_detail(member.name.clone())
        .with_label_detail(CompletionLabelDetail {
            detail: None,
            description: Some(format!("associated type of {owner}")),
        })
        .with_scope(format!("member:{owner}:{}:associated-type", member.name));
        self.push_candidate(with_separator(candidate, &member.name, missing_separator));
    }

    fn associated_const(
        &mut self,
        member: &MemberFacts,
        owner: &str,
        map: &Substitutions,
        missing_separator: bool,
    ) {
        if !member_visible(self.db, self.file, member) {
            return;
        }
        if !self.accept(&member.name, CompletionKind::Constant) {
            return;
        }
        let detail = member
            .signature
            .as_deref()
            .map(|signature| substitute_text(signature, map, &member.generics))
            .unwrap_or_else(|| format!("const {}", member.name));
        let candidate = Candidate::new(
            member.name.clone(),
            CompletionKind::Constant,
            Bucket::Associated,
            origin_of_file(self.db, self.file, member.key.file),
        )
        .with_key(member.key)
        .with_detail(detail)
        .with_label_detail(CompletionLabelDetail {
            detail: None,
            description: Some(format!("associated constant of {owner}")),
        })
        .with_scope(format!("member:{owner}:{}:associated-const", member.name))
        .with_deprecated(member.deprecation.is_some());
        self.push_candidate(with_separator(candidate, &member.name, missing_separator));
    }

    fn variant(&mut self, member: &MemberFacts, owner: &str, missing_separator: bool) {
        if !member_visible(self.db, self.file, member) {
            return;
        }
        if !self.accept(&member.name, CompletionKind::Variant) {
            return;
        }
        let candidate = Candidate::new(
            member.name.clone(),
            CompletionKind::Variant,
            Bucket::Variant,
            origin_of_file(self.db, self.file, member.key.file),
        )
        .with_key(member.key)
        .with_detail(format!("variant of {owner}"))
        .with_label_detail(CompletionLabelDetail {
            detail: None,
            description: Some(format!("variant of {owner}")),
        })
        .with_scope(format!("member:{owner}:{}:variant", member.name));
        self.push_candidate(with_separator(candidate, &member.name, missing_separator));
    }

    fn tuple_field(&mut self, index: usize, ty: &str) {
        let label = index.to_string();
        if !self.accept(&label, CompletionKind::Field) {
            return;
        }
        self.push_candidate(
            Candidate::new(
                label,
                CompletionKind::Field,
                Bucket::Field,
                CompletionOrigin::CurrentFile,
            )
            .with_detail(format!("{index}: {ty}"))
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some("tuple field".to_owned()),
            })
            .with_scope(format!("member:tuple:{index}")),
        );
    }

    fn intrinsic(&mut self, method: &MethodDef, owner: MethodOwner, display: &str) {
        let label = method.name.to_owned();
        if !self.accept(&label, CompletionKind::Method) {
            return;
        }
        let signature = intrinsic_signature(method, display, owner);
        let description = format!("method of {}", owner.as_str());
        let mut candidate = Candidate::new(
            label,
            CompletionKind::Method,
            Bucket::Method,
            CompletionOrigin::Intrinsic,
        )
        .with_detail(signature.clone())
        .with_label_detail(CompletionLabelDetail {
            detail: None,
            description: Some(description),
        })
        .with_scope(format!("member:intrinsic:{owner:?}:{}", method.name));
        if method.unsafe_op {
            candidate = candidate.with_detail(format!("unsafe {signature}"));
        }
        self.push_candidate(candidate);
    }
}

/// Prepends the missing `::` separator to an associated item's insertion.
fn with_separator(mut candidate: Candidate, name: &str, missing: bool) -> Candidate {
    if missing {
        candidate = candidate.with_insert(CompletionInsert::Text(format!("::{name}")));
    }
    candidate
}

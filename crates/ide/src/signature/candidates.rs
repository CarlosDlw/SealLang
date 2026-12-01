//! The callables a call site can resolve to.
//!
//! Resolution is tiered. The semantic body facts answer first, because they
//! know the instantiated receiver and the selected trait implementation. When
//! the body does not type-check, the written callee is resolved instead: a
//! method through its receiver's type and the shared member walk, a free or
//! module-qualified path through the module scope and the imports. A receiver
//! whose type is unknown returns every visible method with the callee's name
//! rather than one guess, and a callee that no tier can resolve produces no
//! candidate, so the feature answers `null`.

use seal_ide_db::{
    DeclKey, MemberFacts, MemberKind, Namespace, Origin as DbOrigin, PackageSemantics,
    RootDatabase, SignatureFacts,
};
use seal_vfs::{FileId, TextRange};

use crate::completion::{self, members};
use crate::{Cancellable, CancellationToken, Origin};

use super::fallback::{self, SyntacticSignature};
use super::scan::CallSite;

/// One callable that can answer the request.
pub(crate) struct Candidate {
    /// The declaration, when the candidate names one.
    pub(crate) key: Option<DeclKey>,
    /// The call-site signature to render.
    pub(crate) body: Body,
    /// The package the declaration comes from.
    pub(crate) origin: Origin,
    /// The declaration whose documentation describes the callable.
    pub(crate) documentation_key: Option<DeclKey>,
    /// The number of parameters the call site writes, receiver excluded.
    pub(crate) arity: usize,
    /// Whether the candidate comes from the semantic body facts.
    pub(crate) exact: bool,
}

/// Where a candidate's call-site label comes from.
pub(crate) enum Body {
    /// The declaration's checked signature.
    Semantic(SignatureFacts),
    /// The declaration's source spelling.
    Syntactic(SyntacticSignature),
}

impl Candidate {
    /// Builds a candidate from a declaration's checked signature.
    fn semantic(key: DeclKey, signature: SignatureFacts, origin: Origin, exact: bool) -> Self {
        let arity = signature
            .parameters
            .iter()
            .filter(|parameter| !parameter.receiver)
            .count();
        Self {
            key: Some(key),
            body: Body::Semantic(signature),
            origin,
            documentation_key: Some(key),
            arity,
            exact,
        }
    }

    /// Builds a candidate from a declaration's source spelling.
    fn syntactic(key: DeclKey, signature: SyntacticSignature, origin: Origin, exact: bool) -> Self {
        let arity = signature.arity();
        Self {
            key: Some(key),
            body: Body::Syntactic(signature),
            origin,
            documentation_key: Some(key),
            arity,
            exact,
        }
    }
}

/// Returns every candidate for `site`, most precise first.
pub(crate) fn collect(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    site: &CallSite,
    offset: u32,
    cancel: &CancellationToken,
) -> Cancellable<Vec<Candidate>> {
    cancel.check()?;
    let Some(project) = db.project() else {
        return Ok(Vec::new());
    };
    let Some(package) = project.package_of_file(file) else {
        return Ok(Vec::new());
    };
    if db.package_semantics(package).is_none() {
        return Ok(Vec::new());
    }
    let mut candidates = body_candidates(db, file, site);
    cancel.check()?;
    if candidates.is_empty() {
        candidates = match site.receiver {
            Some(_) => receiver_candidates(db, file, text, site, offset, cancel)?,
            None => path_candidates(db, file, text, site, offset),
        };
    }
    cancel.check()?;
    Ok(deduplicate(candidates))
}

/// Returns the candidates the file's body facts recorded for the call site.
fn body_candidates(db: &RootDatabase, file: FileId, site: &CallSite) -> Vec<Candidate> {
    let Some(snapshot) = db.semantic_snapshot(file) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for method in snapshot.file.methods() {
        if method.generated || !covers(method.range, site) {
            continue;
        }
        let Some(target) = method.target else {
            continue;
        };
        let origin = origin_of(db, target);
        if let Some(candidate) = candidate_of(db, target, origin, true) {
            candidates.push(candidate);
        }
    }
    for call in snapshot.file.calls() {
        if call.generated || !covers(call.range, site) {
            continue;
        }
        let origin = map_origin(call.origin);
        if let Some(candidate) = candidate_of(db, call.target, origin, true) {
            candidates.push(candidate);
        }
    }
    candidates
}

/// Returns the candidates the receiver's type offers for the callee's name.
fn receiver_candidates(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    site: &CallSite,
    offset: u32,
    cancel: &CancellationToken,
) -> Cancellable<Vec<Candidate>> {
    let name = slice(text, site.name);
    let mut candidates = Vec::new();
    let mut unknown = false;
    if let Some(receiver) = site.receiver {
        if let Some(parse) = db.parse(file) {
            if let Some(info) = members::receiver_info(db, file, text, receiver) {
                // A receiver with no nominal identity is an unresolved type
                // parameter or a primitive; phase 4 adds the intrinsic catalog
                // for the latter, so only the former reaches the name search.
                unknown = info.key.is_none();
                let found = members::receiver_members_named(
                    db, file, &parse, text, offset, &info, name, cancel,
                )?;
                for member in found {
                    let origin = origin_of(db, member.key);
                    if let Some(candidate) = candidate_of_member(db, &member, origin, false) {
                        candidates.push(candidate);
                    }
                }
            }
        }
    }
    if candidates.is_empty() && unknown {
        // The receiver's type is unknown, so every visible method with the
        // callee's name answers and the renderer orders them. A known receiver
        // that does not declare the name answers nothing instead of guessing.
        candidates = named_members(db, file, name);
    }
    Ok(candidates)
}

/// Returns every visible receiver method named `name` in the package.
fn named_members(db: &RootDatabase, file: FileId, name: &str) -> Vec<Candidate> {
    if name.is_empty() {
        return Vec::new();
    }
    let Some(project) = db.project() else {
        return Vec::new();
    };
    let Some(package) = project.package_of_file(file) else {
        return Vec::new();
    };
    let Some(semantics) = db.package_semantics(package) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for (_, item) in semantics.items() {
        for member in &item.members {
            if member.name != name || !member.has_receiver {
                continue;
            }
            if !matches!(
                member.kind,
                MemberKind::ImplMethod | MemberKind::TraitMethod
            ) {
                continue;
            }
            if !members::member_visible(db, file, member) {
                continue;
            }
            let origin = origin_of(db, member.key);
            if let Some(candidate) = candidate_of_member(db, member, origin, false) {
                candidates.push(candidate);
            }
        }
    }
    candidates
}

/// Returns the candidates a free or module-qualified callee names.
fn path_candidates(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    site: &CallSite,
    offset: u32,
) -> Vec<Candidate> {
    let name = slice(text, site.name);
    if name.is_empty() {
        return Vec::new();
    }
    // A visible local binding with the callee's name shadows a module item,
    // even when the local is not callable: the call means the local.
    if site.callee == site.name {
        if let Some(bindings) = members::visible_bindings(db, file, text, offset) {
            if bindings.iter().any(|binding| binding.name == name) {
                return Vec::new();
            }
        }
    }
    let callee = slice(text, site.callee);
    let Some(key) = resolve_written_callee(db, file, callee) else {
        return Vec::new();
    };
    let origin = origin_of(db, key);
    candidate_of(db, key, origin, false).into_iter().collect()
}

/// Builds the candidate a key names, from the package that declares it.
fn candidate_of(db: &RootDatabase, key: DeclKey, origin: Origin, exact: bool) -> Option<Candidate> {
    let package = db.project()?.package_of_file(key.file)?;
    let semantics: std::sync::Arc<PackageSemantics> = db.package_semantics(package)?;
    if let Some(item) = semantics.item(&key) {
        if let Some(signature) = item.callable.clone().filter(SignatureFacts::is_renderable) {
            return Some(Candidate::semantic(key, signature, origin, exact));
        }
    } else if let Some(member) = semantics.member(&key) {
        return candidate_of_member(db, member, origin, exact);
    }
    fallback::signature(db, &key)
        .map(|signature| Candidate::syntactic(key, signature, origin, exact))
}

/// Builds the candidate one member's facts name.
fn candidate_of_member(
    db: &RootDatabase,
    member: &MemberFacts,
    origin: Origin,
    exact: bool,
) -> Option<Candidate> {
    if let Some(signature) = member
        .callable
        .clone()
        .filter(SignatureFacts::is_renderable)
    {
        return Some(Candidate::semantic(member.key, signature, origin, exact));
    }
    fallback::signature(db, &member.key)
        .map(|signature| Candidate::syntactic(member.key, signature, origin, exact))
}

/// Returns whether a recorded callee range covers the scanned call site.
fn covers(fact: TextRange, site: &CallSite) -> bool {
    fact.start <= site.name.start && fact.end >= site.name.end && fact.end <= site.open
}

/// Resolves a written callee path to a value declaration.
fn resolve_written_callee(db: &RootDatabase, file: FileId, callee: &str) -> Option<DeclKey> {
    let trimmed = callee.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((module, last)) = trimmed.rsplit_once("::") {
        let segments: Vec<&str> = module.split("::").chain(std::iter::once(last)).collect();
        return completion::resolve_value_path(db, file, &segments);
    }
    completion::resolve_named_item(db, file, trimmed, Namespace::Value)
}

/// Drops candidates that name the same declaration more than once.
fn deduplicate(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut keys: Vec<DeclKey> = Vec::new();
    let mut kept = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if let Some(key) = candidate.key {
            if keys.contains(&key) {
                continue;
            }
            keys.push(key);
        }
        kept.push(candidate);
    }
    kept
}

/// Returns the source text of a range.
pub(crate) fn slice(text: &str, range: TextRange) -> &str {
    let start = (range.start as usize).min(text.len());
    let end = (range.end as usize).min(text.len());
    if start > end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return "";
    }
    &text[start..end]
}

/// Maps a semantic origin to the editor-neutral one.
pub(crate) fn map_origin(origin: DbOrigin) -> Origin {
    match origin {
        DbOrigin::Workspace => Origin::Workspace,
        DbOrigin::Dependency => Origin::Dependency,
        DbOrigin::Stdlib => Origin::Stdlib,
        DbOrigin::Intrinsic => Origin::Intrinsic,
    }
}

/// Returns the origin of a declaration, from the package that declares it.
pub(crate) fn origin_of(db: &RootDatabase, key: DeclKey) -> Origin {
    let Some(project) = db.project() else {
        return Origin::Workspace;
    };
    let Some(package) = project.package_of_file(key.file) else {
        return Origin::Workspace;
    };
    let Some(data) = project.packages.get(package) else {
        return Origin::Workspace;
    };
    if data.stdlib {
        Origin::Stdlib
    } else if package == project.primary {
        Origin::Workspace
    } else {
        Origin::Dependency
    }
}

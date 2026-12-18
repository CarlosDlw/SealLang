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

use std::cmp::Reverse;

use seal_ide_db::{
    DeclKey, MemberFacts, MemberKind, Namespace, Origin as DbOrigin, PackageSemantics,
    ParameterBrackets, RootDatabase, SignatureFacts, SignatureParameterFacts,
};
use seal_methods::{MethodDef, MethodOwner};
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

    /// Builds a candidate for a callable value or a language catalog entry.
    ///
    /// A function pointer, a closure, an intrinsic method, and a builtin name
    /// no declaration, so there is no key to deduplicate on and no
    /// documentation to attach.
    fn value(signature: SignatureFacts, origin: Origin, exact: bool) -> Self {
        let arity = signature
            .parameters
            .iter()
            .filter(|parameter| !parameter.receiver)
            .count();
        Self {
            key: None,
            body: Body::Semantic(signature),
            origin,
            documentation_key: None,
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
    let Some(package) = db.package_of(file) else {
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
            if let Some(info) = members::receiver_info(db, file, text, receiver, cancel) {
                // A receiver with no nominal identity and no primitive family
                // is an unresolved type parameter: only that case reaches the
                // name search. A primitive's type is known, so its methods are
                // exactly the impl blocks, the intrinsics, and nothing else.
                let primitive = members::method_owner(&info.display).is_some();
                unknown = info.key.is_none() && !primitive;
                let found = members::receiver_members_named(
                    db, file, &parse, text, offset, &info, name, cancel,
                )?;
                for member in found {
                    let origin = origin_of(db, member.key);
                    if let Some(candidate) = candidate_of_member(db, &member, origin, false) {
                        candidates.push(candidate);
                    }
                }
                candidates.extend(intrinsic_candidates(&info.display, name));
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
    let Some(package) = db.package_of(file) else {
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

/// Returns the candidates a written callee names.
fn path_candidates(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    site: &CallSite,
    offset: u32,
) -> Vec<Candidate> {
    if let Some(candidate) = expression_callee(db, file, text, site) {
        return vec![candidate];
    }
    let name = slice(text, site.name);
    if name.is_empty() {
        return Vec::new();
    }
    // A visible local binding with the callee's name shadows a module item,
    // even when the local is not callable: the call means the local.
    if site.callee == site.name {
        if let Some(bindings) = members::visible_bindings(db, file, text, offset) {
            if let Some(binding) = bindings.iter().find(|binding| binding.name == name) {
                return binding_candidate(db, file, name, binding.declaration_start)
                    .into_iter()
                    .collect();
            }
        }
    }
    let callee = slice(text, site.callee);
    if let Some(key) = resolve_written_callee(db, file, offset, callee) {
        let origin = origin_of(db, key);
        return candidate_of(db, key, origin, false).into_iter().collect();
    }
    // A builtin is a language catalog entry, so it answers only when nothing
    // of that name is declared or bound.
    crate::builtins::find(name)
        .map(|builtin| Candidate::value(builtin.callable(), Origin::Intrinsic, false))
        .into_iter()
        .collect()
}

/// Returns the candidate a callable expression written as the callee offers.
///
/// A parenthesized or indexed callee is an expression, not a name: a closure
/// literal, a field, or a call result. The widest expression inside the callee
/// range answers, so an operand never stands in for the callee itself.
fn expression_callee(
    db: &RootDatabase,
    file: FileId,
    text: &str,
    site: &CallSite,
) -> Option<Candidate> {
    // Only a group is an expression callee; a written name, including a
    // module-qualified path, is resolved as a name by the caller.
    if !slice(text, site.callee).starts_with(['(', '[']) {
        return None;
    }
    let snapshot = db.semantic_snapshot(file)?;
    let expression = snapshot
        .file
        .expressions()
        .iter()
        .filter(|expression| {
            expression.callable.is_some()
                && site.callee.start <= expression.range.start
                && expression.range.end <= site.callee.end
        })
        .min_by_key(|expression| (expression.range.start, Reverse(expression.range.end)))?;
    Some(Candidate::value(
        expression.callable.clone()?,
        Origin::Workspace,
        false,
    ))
}

/// Returns the candidate a visible binding offers.
///
/// The binding shadows the name it hides, so a value that is not callable
/// answers nothing instead of falling back to the hidden declaration.
fn binding_candidate(
    db: &RootDatabase,
    file: FileId,
    name: &str,
    declaration_start: u32,
) -> Option<Candidate> {
    let snapshot = db.semantic_snapshot(file)?;
    let local = snapshot
        .file
        .locals()
        .iter()
        .find(|local| local.range.start == declaration_start && local.name == name)?;
    Some(Candidate::value(
        local.callable.clone()?,
        Origin::Workspace,
        false,
    ))
}

/// Returns the intrinsic methods named `name` of a receiver type.
fn intrinsic_candidates(display: &str, name: &str) -> Vec<Candidate> {
    let Some((owner, shape)) = members::method_shape(display) else {
        return Vec::new();
    };
    seal_methods::methods_of(owner)
        .filter(|(_, method)| method.name == name && seal_methods::method_applies(method, shape))
        .map(|(_, method)| intrinsic_candidate(method, owner, display))
        .collect()
}

/// Builds the call-site signature of one intrinsic method.
fn intrinsic_candidate(method: &MethodDef, owner: MethodOwner, display: &str) -> Candidate {
    let parameters = method
        .params
        .iter()
        .map(|parameter| SignatureParameterFacts {
            // The catalog names no parameter, so the label writes the type.
            name: None,
            ty: members::intrinsic_parameter(*parameter, display, owner),
            receiver: false,
        })
        .collect();
    let header = if method.unsafe_op {
        format!("unsafe func {}", method.name)
    } else {
        format!("func {}", method.name)
    };
    let return_ty = members::intrinsic_return(method.ret, display);
    Candidate::value(
        SignatureFacts {
            header,
            brackets: ParameterBrackets::Parentheses,
            parameters,
            return_ty: (return_ty != "()").then_some(return_ty),
        },
        Origin::Intrinsic,
        false,
    )
}

/// Builds the candidate a key names, from the package that declares it.
fn candidate_of(db: &RootDatabase, key: DeclKey, origin: Origin, exact: bool) -> Option<Candidate> {
    let package = db.package_of(key.file)?;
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
fn resolve_written_callee(
    db: &RootDatabase,
    file: FileId,
    offset: u32,
    callee: &str,
) -> Option<DeclKey> {
    let trimmed = callee.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((module, last)) = trimmed.rsplit_once("::") {
        if module.trim() == "Self" {
            let parse = db.parse(file)?;
            let text = db.text(file)?;
            let key =
                crate::resolve::self_type_key_at(db, file, &parse.ast, text.as_ref(), offset)?;
            let item = members::item_facts(db, key)?;
            return item
                .members
                .iter()
                .find(|member| {
                    member.name == last
                        && !member.has_receiver
                        && matches!(
                            member.kind,
                            MemberKind::ImplMethod | MemberKind::TraitMethod
                        )
                })
                .map(|member| member.key);
        }
        let segments: Vec<&str> = module.split("::").chain(std::iter::once(last)).collect();
        return completion::resolve_value_path(db, file, Some(offset), &segments);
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
    let Some(package) = db.package_of(key.file) else {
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

use std::collections::{HashMap, HashSet};

use seal_ast::{BoundKind, ItemKind};
use seal_ide_db::{DeclKey, DefKind, ItemFacts, MemberFacts, MemberKind, Namespace, RootDatabase};
use seal_span::Span;
use seal_vfs::{FileId, TextRange};

use crate::{
    Cancellable, CancellationToken, CompletionInsert, CompletionKind, CompletionLabelDetail,
    CompletionOrigin,
};

use super::super::CompletionOptions;
use super::super::context::{PathWanted, StructFieldContext};
use super::super::ranking::{Bucket, Candidate, escape_snippet};
use super::super::scope::origin_of_file;
use super::details::{
    intrinsic_signature, method_owner, substitute_text, substitution_map, tuple_elements,
};
use super::resolve::{TypeInfo, item_facts, receiver_info, resolve_named_item, resolve_type_key};
use super::types::{
    item_generics, member_visible, primitive_or_intrinsic, simple_type_name, strip_references,
};

/// Collects fields, methods, variants, and associated items for one request.
pub(super) struct Collector<'a, F> {
    pub(super) db: &'a RootDatabase,
    pub(super) file: FileId,
    pub(super) parse: &'a seal_ide_db::Parse,
    pub(super) text: &'a str,
    pub(super) offset: u32,
    pub(super) options: CompletionOptions,
    pub(super) cancel: &'a CancellationToken,
    pub(super) push: &'a mut F,
}

impl<F: FnMut(Candidate)> Collector<'_, F> {
    /// Adds the members of the value receiver at `range`.
    pub(super) fn value_members(&mut self, range: TextRange) -> Cancellable<()> {
        let Some(info) = receiver_info(self.db, self.file, self.text, range) else {
            return Ok(());
        };
        self.cancel.check()?;
        self.value_type(&info, &mut Vec::new())
    }

    /// Adds the members of a value type, following deref when present.
    fn value_type(&mut self, info: &TypeInfo, visited: &mut Vec<DeclKey>) -> Cancellable<()> {
        self.cancel.check()?;
        let mut seen = HashSet::new();
        if let Some(key) = info.key {
            if visited.contains(&key) {
                return Ok(());
            }
            visited.push(key);
            if let Some(item) = item_facts(self.db, key) {
                let target = if item.kind == DefKind::TypeAlias {
                    item.type_target
                } else {
                    Some(key)
                };
                if let Some(target) = target {
                    if let Some(target_item) = item_facts(self.db, target) {
                        let map = substitution_map(&target_item, &info.display);
                        self.nominal_members(&target_item, &info.display, &map, &mut seen);
                        self.deref_members(&target_item, &info.display, &map, visited)?;
                    }
                }
            }
        }
        self.intrinsic_members(&info.display, &mut seen);
        self.primitive_impl_members(&info.display, &mut seen);
        self.tuple_members(&info.display, &mut seen);
        self.dyn_members(&info.display, &mut seen);
        self.bound_members(&info.display, &mut seen)?;
        Ok(())
    }

    /// Adds the fields and receiver methods of one nominal declaration.
    fn nominal_members(
        &mut self,
        item: &ItemFacts,
        display: &str,
        map: &HashMap<String, String>,
        seen: &mut HashSet<(String, CompletionKind)>,
    ) {
        let owner = item.name.clone();
        for member in &item.members {
            self.cancel_if_requested();
            match member.kind {
                MemberKind::Field => {
                    self.push_field(member, &owner, None, map, seen, false);
                }
                MemberKind::ImplMethod | MemberKind::TraitMethod if member.has_receiver => {
                    self.push_method(member, &owner, map, seen);
                }
                _ => {}
            }
        }
        if item.kind == DefKind::Trait {
            for member in &item.members {
                if matches!(member.kind, MemberKind::TraitMethod) && member.has_receiver {
                    self.push_method(member, &owner, map, seen);
                }
            }
        }
        let _ = display;
    }

    /// Adds the members reached through the `Deref` protocol.
    fn deref_members(
        &mut self,
        item: &ItemFacts,
        display: &str,
        map: &HashMap<String, String>,
        visited: &mut Vec<DeclKey>,
    ) -> Cancellable<()> {
        let Some(target) = item.deref_target.as_deref() else {
            return Ok(());
        };
        let target = substitute_text(target, map, &[]);
        if target == display {
            return Ok(());
        }
        let target_key = item
            .deref_target_key
            .or_else(|| resolve_type_key(self.db, self.file, &target));
        let info = TypeInfo {
            key: target_key,
            display: target,
        };
        self.value_type(&info, visited)
    }

    /// Adds the intrinsic methods of a primitive, array, slice, string, or
    /// raw-pointer receiver.
    fn intrinsic_members(&mut self, display: &str, seen: &mut HashSet<(String, CompletionKind)>) {
        let Some(owner) = method_owner(display) else {
            return;
        };
        let description = format!("method of {}", owner.as_str());
        for (_, method) in seal_methods::methods_of(owner) {
            self.cancel_if_requested();
            let label = method.name.to_owned();
            if !seen.insert((label.clone(), CompletionKind::Method)) {
                continue;
            }
            let signature = intrinsic_signature(method, display, owner);
            let mut candidate = Candidate::new(
                label,
                CompletionKind::Method,
                Bucket::Method,
                CompletionOrigin::Intrinsic,
            )
            .with_detail(signature.clone())
            .with_label_detail(CompletionLabelDetail {
                detail: None,
                description: Some(description.clone()),
            })
            .with_scope(format!("member:intrinsic:{owner:?}:{}", method.name));
            if method.unsafe_op {
                candidate = candidate.with_detail(format!("unsafe {signature}"));
            }
            self.push_candidate(candidate);
        }
    }

    /// Adds the methods declared by impl blocks on a primitive receiver.
    fn primitive_impl_members(
        &mut self,
        display: &str,
        seen: &mut HashSet<(String, CompletionKind)>,
    ) {
        let ty = strip_references(display.trim());
        if !primitive_or_intrinsic(ty) {
            return;
        }
        let map = HashMap::new();
        for member in self.primitive_impl_facts(ty) {
            if !member.has_receiver {
                continue;
            }
            self.push_method(&member, ty, &map, seen);
        }
    }

    /// Adds the associated functions declared by impl blocks on a primitive.
    fn primitive_associated_members(
        &mut self,
        ty: &str,
        missing_separator: bool,
        wanted: PathWanted,
        seen: &mut HashSet<(String, CompletionKind)>,
    ) {
        if !wanted.values || wanted.variants_only || !primitive_or_intrinsic(ty) {
            return;
        }
        let map = HashMap::new();
        for member in self.primitive_impl_facts(ty) {
            if member.has_receiver {
                continue;
            }
            self.push_associated_method(&member, ty, &map, seen, missing_separator);
        }
    }

    /// Returns the members declared by impl blocks on a primitive.
    ///
    /// `str` has no declaration, so its inherent impl methods live in the core
    /// package's primitive table rather than on a nominal type. The current
    /// package is consulted first so a trait impl declared in the workspace is
    /// visible, then the core package for the standard library's blocks.
    fn primitive_impl_facts(&self, ty: &str) -> Vec<MemberFacts> {
        let Some(project) = self.db.project() else {
            return Vec::new();
        };
        let current = project.package_of_file(self.file);
        let mut members = Vec::new();
        // The current package's semantics are already part of this request's
        // snapshot; reusing them avoids lowering the package a second time.
        if let Some(snapshot) = self.db.semantic_snapshot(self.file) {
            members.extend(snapshot.package.primitive_impls(ty).iter().cloned());
        }
        if let Some(core) = project
            .packages
            .iter()
            .position(|package| package.name == "core")
            && Some(core) != current
            && let Some(semantics) = self.db.package_semantics(core)
        {
            members.extend(semantics.primitive_impls(ty).iter().cloned());
        }
        members
    }

    /// Adds the numeric fields of a tuple receiver.
    fn tuple_members(&mut self, display: &str, seen: &mut HashSet<(String, CompletionKind)>) {
        let Some(elements) = tuple_elements(display) else {
            return;
        };
        for (index, ty) in elements.iter().enumerate() {
            let label = index.to_string();
            if !seen.insert((label.clone(), CompletionKind::Field)) {
                continue;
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
    }

    /// Adds the methods of a trait-object receiver.
    fn dyn_members(&mut self, display: &str, seen: &mut HashSet<(String, CompletionKind)>) {
        let ty = strip_references(display.trim());
        let Some(name) = ty.strip_prefix("dyn ") else {
            return;
        };
        let name = simple_type_name(name);
        let Some(key) = resolve_named_item(self.db, self.file, &name, Namespace::Trait) else {
            return;
        };
        let Some(item) = item_facts(self.db, key) else {
            return;
        };
        let map = HashMap::new();
        for member in &item.members {
            if matches!(member.kind, MemberKind::TraitMethod) && member.has_receiver {
                self.push_method(member, &item.name, &map, seen);
            }
        }
    }

    /// Adds the methods of each trait bound on a type parameter.
    fn bound_members(
        &mut self,
        display: &str,
        seen: &mut HashSet<(String, CompletionKind)>,
    ) -> Cancellable<()> {
        let name = simple_type_name(strip_references(display.trim()));
        if name.is_empty() || primitive_or_intrinsic(&name) {
            return Ok(());
        }
        for bound in self.generic_bounds(&name) {
            self.cancel.check()?;
            let Some(key) = resolve_named_item(self.db, self.file, &bound, Namespace::Trait) else {
                continue;
            };
            let Some(item) = item_facts(self.db, key) else {
                continue;
            };
            let map = HashMap::new();
            for member in &item.members {
                if matches!(member.kind, MemberKind::TraitMethod) && member.has_receiver {
                    self.push_method(member, &item.name, &map, seen);
                }
            }
        }
        Ok(())
    }

    /// Returns the trait names in the bounds of generic parameter `name`.
    fn generic_bounds(&self, name: &str) -> Vec<String> {
        let mut bounds = Vec::new();
        let ast = &self.parse.ast;
        for (_, item) in ast.item_arena().iter_enumerated() {
            if item.span.lo().to_u32() > self.offset || self.offset > item.span.hi().to_u32() {
                continue;
            }
            let Some(generics) = item_generics(&item.kind) else {
                continue;
            };
            for id in &generics.params {
                let parameter = ast.generic_param(*id);
                if self.db.symbol_name(parameter.name) != name {
                    continue;
                }
                for id in &parameter.bounds {
                    if let BoundKind::Trait(reference) = &ast.bound(*id).kind {
                        bounds.push(self.db.symbol_name(reference.name).to_owned());
                    }
                }
            }
        }
        bounds
    }

    /// Adds the associated items of a type path.
    ///
    /// `missing_separator` is set when the source wrote a single `:` before the
    /// caret. Each item then inserts the second `:` with its name, so the
    /// accepted text is a valid `::` path.
    pub(super) fn associated_members(
        &mut self,
        base: TextRange,
        missing_separator: bool,
        wanted: PathWanted,
    ) -> Cancellable<()> {
        let Some(name) = self.text.get(base.start as usize..base.end as usize) else {
            return Ok(());
        };
        let name = name.trim();
        let mut seen = HashSet::new();
        let Some(mut item) = self.associated_item(name) else {
            // A primitive has no declaration to hold its impl blocks, so the
            // associated functions come from the package's primitive table.
            self.primitive_associated_members(name, missing_separator, wanted, &mut seen);
            return Ok(());
        };
        if item.kind == DefKind::TypeAlias {
            let Some(target) = item.type_target.and_then(|key| item_facts(self.db, key)) else {
                return Ok(());
            };
            item = target;
        }
        let map = HashMap::new();
        self.cancel.check()?;
        for member in &item.members {
            match member.kind {
                MemberKind::Variant if wanted.values => {
                    self.push_variant(member, &item.name, &mut seen, missing_separator);
                }
                MemberKind::ImplMethod | MemberKind::TraitMethod
                    if !member.has_receiver && wanted.values && !wanted.variants_only =>
                {
                    self.push_associated_method(
                        member,
                        &item.name,
                        &map,
                        &mut seen,
                        missing_separator,
                    );
                }
                MemberKind::AssocType if wanted.types && !wanted.variants_only => {
                    self.push_associated_type(member, &item.name, &mut seen, missing_separator);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Returns the declaration a `::` base names, including `Self`.
    fn associated_item(&self, name: &str) -> Option<ItemFacts> {
        if name != "Self" {
            let key = resolve_named_item(self.db, self.file, name, Namespace::Type)
                .or_else(|| resolve_named_item(self.db, self.file, name, Namespace::Trait))?;
            let mut item = item_facts(self.db, key)?;
            if item.kind == DefKind::TypeAlias {
                item = item.type_target.and_then(|key| item_facts(self.db, key))?;
            }
            return Some(item);
        }
        // `Self` names the implementation's type, or the trait being declared.
        let mut best: Option<(u32, DeclKey)> = None;
        for (_, item) in self.parse.ast.item_arena().iter_enumerated() {
            if item.span.lo().to_u32() > self.offset || self.offset > item.span.hi().to_u32() {
                continue;
            }
            let key = match &item.kind {
                ItemKind::Trait(declaration) => resolve_named_item(
                    self.db,
                    self.file,
                    &self.slice(declaration.name_span),
                    Namespace::Trait,
                ),
                ItemKind::Impl(declaration) => {
                    let ty = &self.parse.ast.ty(declaration.self_ty);
                    resolve_named_item(
                        self.db,
                        self.file,
                        &simple_type_name(&self.slice(ty.span)),
                        Namespace::Type,
                    )
                }
                _ => None,
            };
            let Some(key) = key else {
                continue;
            };
            let len = item.span.len();
            if best.as_ref().is_none_or(|(best, _)| len < *best) {
                best = Some((len, key));
            }
        }
        best.and_then(|(_, key)| item_facts(self.db, key))
    }

    /// Returns a span's source text.
    fn slice(&self, span: Span) -> String {
        self.text
            .get(span.lo().to_usize()..span.hi().to_usize())
            .unwrap_or_default()
            .to_owned()
    }

    /// Adds the fields of a struct or variant literal not already written.
    pub(super) fn literal_fields(&mut self, context: &StructFieldContext) -> Cancellable<()> {
        let Some(owner) = context.owner else {
            return Ok(());
        };
        let Some(name) = self.text.get(owner.start as usize..owner.end as usize) else {
            return Ok(());
        };
        let Some(key) = resolve_named_item(self.db, self.file, name.trim(), Namespace::Type) else {
            return Ok(());
        };
        let Some(item) = item_facts(self.db, key) else {
            return Ok(());
        };
        let map = substitution_map(&item, "");
        let written: HashSet<String> = context.written.iter().cloned().collect();
        let mut seen = HashSet::new();
        self.cancel.check()?;
        if let Some(variant) = &context.variant {
            let Some(variant) = item
                .members
                .iter()
                .find(|member| member.kind == MemberKind::Variant && member.name == *variant)
            else {
                return Ok(());
            };
            let owner = format!("{}::{}", item.name, variant.name);
            for field in &variant.fields {
                if !written.contains(&field.name) {
                    self.push_field(field, &owner, Some(&variant.name), &map, &mut seen, true);
                }
            }
        } else {
            for field in item
                .members
                .iter()
                .filter(|member| member.kind == MemberKind::Field)
            {
                if !written.contains(&field.name) {
                    self.push_field(field, &item.name, None, &map, &mut seen, true);
                }
            }
        }
        Ok(())
    }

    /// Pushes one field candidate.
    ///
    /// A field access inserts only the name. A struct literal or pattern field
    /// inserts the `name: value` form instead.
    #[allow(clippy::too_many_arguments)]
    fn push_field(
        &mut self,
        member: &MemberFacts,
        owner: &str,
        variant: Option<&str>,
        map: &HashMap<String, String>,
        seen: &mut HashSet<(String, CompletionKind)>,
        literal: bool,
    ) {
        if !self.member_visible(member) {
            return;
        }
        if !seen.insert((member.name.clone(), CompletionKind::Field)) {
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

    /// Pushes one receiver method candidate.
    fn push_method(
        &mut self,
        member: &MemberFacts,
        owner: &str,
        map: &HashMap<String, String>,
        seen: &mut HashSet<(String, CompletionKind)>,
    ) {
        if !self.member_visible(member) {
            return;
        }
        if !seen.insert((member.name.clone(), CompletionKind::Method)) {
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

    /// Pushes one associated function candidate.
    fn push_associated_method(
        &mut self,
        member: &MemberFacts,
        owner: &str,
        map: &HashMap<String, String>,
        seen: &mut HashSet<(String, CompletionKind)>,
        missing_separator: bool,
    ) {
        if !self.member_visible(member) {
            return;
        }
        if !seen.insert((member.name.clone(), CompletionKind::Function)) {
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

    /// Pushes one associated type candidate.
    fn push_associated_type(
        &mut self,
        member: &MemberFacts,
        owner: &str,
        seen: &mut HashSet<(String, CompletionKind)>,
        missing_separator: bool,
    ) {
        if !self.member_visible(member) {
            return;
        }
        if !seen.insert((member.name.clone(), CompletionKind::TypeAlias)) {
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

    /// Pushes one enum variant candidate.
    fn push_variant(
        &mut self,
        member: &MemberFacts,
        owner: &str,
        seen: &mut HashSet<(String, CompletionKind)>,
        missing_separator: bool,
    ) {
        if !self.member_visible(member) {
            return;
        }
        if !seen.insert((member.name.clone(), CompletionKind::Variant)) {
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

    /// Returns whether the current file may name `member`.
    fn member_visible(&self, member: &MemberFacts) -> bool {
        member_visible(self.db, self.file, member)
    }

    fn push_candidate(&mut self, candidate: Candidate) {
        (self.push)(candidate);
    }

    fn cancel_if_requested(&self) {
        let _ = self.cancel.check();
    }
}

/// Prepends the missing `::` separator to an associated item's insertion.
fn with_separator(mut candidate: Candidate, name: &str, missing: bool) -> Candidate {
    if missing {
        candidate = candidate.with_insert(CompletionInsert::Text(format!("::{name}")));
    }
    candidate
}

//! The member walk shared by completion and signature help.
//!
//! The walk resolves a receiver's type and traversal order — inherent members,
//! `Deref` targets, trait impls, trait defaults, primitive impl blocks,
//! tuples, `dyn Trait`, type-parameter bounds, and intrinsic catalogs — and
//! reports each member it finds to a [`MemberSink`]. Discovery (what is
//! reachable and visible, and in which order) lives here; representation and
//! deduplication live in the sink, because completion wants one item per name
//! while signature help wants every declaration named like the callee.

use std::collections::HashMap;

use seal_ast::{BoundKind, ItemKind};
use seal_ide_db::{DeclKey, DefKind, ItemFacts, MemberFacts, MemberKind, Namespace, RootDatabase};
use seal_methods::{MethodDef, MethodOwner};
use seal_span::Span;
use seal_vfs::{FileId, TextRange};

use crate::{Cancellable, CancellationToken};

use super::super::context::{PathWanted, StructFieldContext};
use super::details::{method_owner, substitute_text, substitution_map, tuple_elements};
use super::pattern;
use super::resolve::{
    TypeInfo, item_facts, receiver_info, resolve_named_item, resolve_named_item_at,
    resolve_type_key, resolve_type_key_at,
};
use super::types::{
    item_generics, item_where_clause, primitive_or_intrinsic, simple_type_name, strip_references,
    strip_regions,
};

/// The substitutions of one receiver type's generic parameters.
pub(crate) type Substitutions = HashMap<String, String>;

/// Receives the members a receiver walk discovers.
///
/// Every method has a no-op default so a consumer implements only what it can
/// represent. A sink also owns its own deduplication, keyed the way its output
/// needs: a completion item per name, or one signature per declaration.
pub(crate) trait MemberSink {
    /// Starts a nested receiver level, which a `Deref` step does.
    fn enter(&mut self) {}
    /// Ends the current receiver level.
    fn leave(&mut self) {}
    /// A field, or a variant payload field when `variant` is set.
    fn field(
        &mut self,
        _member: &MemberFacts,
        _owner: &str,
        _variant: Option<&str>,
        _map: &Substitutions,
        _literal: bool,
    ) {
    }
    /// A method that takes a receiver.
    fn method(&mut self, _member: &MemberFacts, _owner: &str, _map: &Substitutions) {}
    /// An associated function of a type path.
    fn associated_function(
        &mut self,
        _member: &MemberFacts,
        _owner: &str,
        _map: &Substitutions,
        _missing_separator: bool,
    ) {
    }
    /// An associated type of a type path.
    fn associated_type(&mut self, _member: &MemberFacts, _owner: &str, _missing_separator: bool) {}
    /// An associated constant of a type path.
    fn associated_const(
        &mut self,
        _member: &MemberFacts,
        _owner: &str,
        _map: &Substitutions,
        _missing_separator: bool,
    ) {
    }
    /// An enum variant of a type path.
    fn variant(&mut self, _member: &MemberFacts, _owner: &str, _missing_separator: bool) {}
    /// A tuple field.
    fn tuple_field(&mut self, _index: usize, _ty: &str) {}
    /// An intrinsic method of a primitive, array, slice, string, or pointer.
    fn intrinsic(&mut self, _method: &MethodDef, _owner: MethodOwner, _display: &str) {}
}

/// Walks the members of receiver types for one request.
pub(crate) struct Collector<'a, S> {
    pub(super) db: &'a RootDatabase,
    pub(super) file: FileId,
    pub(super) parse: &'a seal_ide_db::Parse,
    pub(super) text: &'a str,
    pub(super) offset: u32,
    pub(super) cancel: &'a CancellationToken,
    pub(super) sink: &'a mut S,
}

impl<S: MemberSink> Collector<'_, S> {
    /// Adds the members of the value receiver at `range`.
    pub(crate) fn value_members(&mut self, range: TextRange) -> Cancellable<()> {
        let Some(info) = receiver_info(self.db, self.file, self.text, range, self.cancel) else {
            return Ok(());
        };
        self.cancel.check()?;
        self.members_of(&info)
    }

    /// Adds the members of one resolved receiver type.
    pub(crate) fn members_of(&mut self, info: &TypeInfo) -> Cancellable<()> {
        let info = self.with_self(info);
        self.value_type(&info, &mut Vec::new())
    }

    /// Replaces `Self` in a receiver with the type the enclosing item names.
    ///
    /// `self: *Self` inside `impl Counter` is a `*Counter` receiver, and a field
    /// declared as `next: *Self` has the same type. Without the replacement the
    /// name resolves to no declaration and the walk answers nothing.
    fn with_self(&self, info: &TypeInfo) -> TypeInfo {
        if !info.display.contains("Self") {
            return TypeInfo {
                key: info.key,
                display: info.display.clone(),
            };
        }
        let Some(replacement) = self.self_type_name() else {
            return TypeInfo {
                key: info.key,
                display: info.display.clone(),
            };
        };
        let mut map = Substitutions::new();
        map.insert("Self".to_owned(), replacement.clone());
        let display = substitute_text(&info.display, &map, &[]);
        TypeInfo {
            key: info
                .key
                .or_else(|| resolve_type_key(self.db, self.file, &display)),
            display,
        }
    }

    /// Returns the type name `Self` denotes at the caret.
    ///
    /// The innermost `impl` or `trait` that contains the caret declares it: an
    /// impl names its self type, and a trait names itself.
    fn self_type_name(&self) -> Option<String> {
        let mut best: Option<(u32, String)> = None;
        for (_, item) in self.parse.ast.item_arena().iter_enumerated() {
            if item.span.lo().to_u32() > self.offset || self.offset > item.span.hi().to_u32() {
                continue;
            }
            let name = match &item.kind {
                ItemKind::Impl(declaration) => {
                    let ty = &self.parse.ast.ty(declaration.self_ty);
                    self.slice(ty.span)
                }
                ItemKind::Trait(declaration) => self.slice(declaration.name_span),
                _ => continue,
            };
            let len = item.span.len();
            if best.as_ref().is_none_or(|(best, _)| len < *best) {
                best = Some((len, name));
            }
        }
        best.map(|(_, name)| name.trim().to_owned())
    }

    /// Adds the members of a value type, following deref when present.
    fn value_type(&mut self, info: &TypeInfo, visited: &mut Vec<DeclKey>) -> Cancellable<()> {
        self.cancel.check()?;
        self.sink.enter();
        let result = self.value_type_inner(info, visited);
        self.sink.leave();
        result
    }

    fn value_type_inner(&mut self, info: &TypeInfo, visited: &mut Vec<DeclKey>) -> Cancellable<()> {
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
                        self.nominal_members(&target_item, &map);
                        self.deref_members(&target_item, &info.display, &map, visited)?;
                    }
                }
            }
        }
        self.intrinsic_members(&info.display);
        self.primitive_impl_members(&info.display);
        self.tuple_members(&info.display);
        self.dyn_members(&info.display)?;
        self.bound_members(&info.display)?;
        Ok(())
    }

    /// Adds the fields and receiver methods of one nominal declaration.
    fn nominal_members(&mut self, item: &ItemFacts, map: &Substitutions) {
        let owner = item.name.clone();
        for member in &item.members {
            self.cancel_if_requested();
            match member.kind {
                MemberKind::Field => {
                    self.sink.field(member, &owner, None, map, false);
                }
                MemberKind::ImplMethod | MemberKind::TraitMethod if member.has_receiver => {
                    self.sink.method(member, &owner, map);
                }
                _ => {}
            }
        }
        if item.kind == DefKind::Trait {
            for member in &item.members {
                if matches!(member.kind, MemberKind::TraitMethod) && member.has_receiver {
                    self.sink.method(member, &owner, map);
                }
            }
        }
    }

    /// Adds the members reached through the `Deref` protocol.
    fn deref_members(
        &mut self,
        item: &ItemFacts,
        display: &str,
        map: &Substitutions,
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
    fn intrinsic_members(&mut self, display: &str) {
        let Some(owner) = method_owner(display) else {
            return;
        };
        for (_, method) in seal_methods::methods_of(owner) {
            self.cancel_if_requested();
            self.sink.intrinsic(method, owner, display);
        }
    }

    /// Adds the methods declared by impl blocks on a type with no declaration.
    ///
    /// The impl key is a pattern: `impl<T> Hash for *[T]` answers for `*[i32]`
    /// once the parameter matches the element. A receiver that names an
    /// aggregate is skipped, because its own declaration already holds its
    /// trait impls; a reference to one is a different type and is walked here.
    fn primitive_impl_members(&mut self, display: &str) {
        let display = display.trim();
        let owner = strip_references(display);
        // The table holds impls on a primitive, a slice, an array, a tuple, or a
        // reference to one. Reading it lowers the whole core package, so a
        // receiver no entry can match never pays for it: a parameter and a type
        // with a declaration name something that is not a primitive head.
        if !Self::may_match_primitive_impl(owner) {
            return;
        }
        // A method takes the receiver its impl names (`self: *str` for `impl
        // str`), so a reference receiver reaches the impl on the pointee as
        // well as the impl on the reference itself.
        let mut spellings = vec![display];
        if owner.len() != display.len() {
            spellings.push(owner);
        }
        for (key, members) in super::primitive_impl_entries(self.db, self.file) {
            let map = spellings
                .iter()
                .find_map(|spelling| pattern::match_key(&key, spelling));
            let Some(map) = map else {
                continue;
            };
            for member in &members {
                if !member.has_receiver {
                    continue;
                }
                self.sink.method(member, owner, &map);
            }
        }
    }

    /// Returns whether a primitive impl table can hold an entry for `owner`.
    ///
    /// The head of the type decides: a slice, an array, a tuple, or a group
    /// starts with a bracket, and a primitive starts with its own name, so a
    /// parameter or a declared type matches no entry.
    fn may_match_primitive_impl(owner: &str) -> bool {
        let head = owner.trim_start_matches(['[', '(', '{']);
        let end = head
            .find(|character: char| !seal_unicode::is_ident_continue(character))
            .unwrap_or(head.len());
        let name = &head[..end];
        name.is_empty() || primitive_or_intrinsic(name)
    }

    /// Adds the associated functions declared by impl blocks on a primitive.
    fn primitive_associated_members(
        &mut self,
        ty: &str,
        missing_separator: bool,
        wanted: PathWanted,
    ) {
        if !wanted.values || wanted.variants_only || !primitive_or_intrinsic(ty) {
            return;
        }
        for (key, members) in super::primitive_impl_entries(self.db, self.file) {
            let Some(map) = pattern::match_key(&key, ty) else {
                continue;
            };
            for member in &members {
                if member.has_receiver {
                    continue;
                }
                self.sink
                    .associated_function(member, ty, &map, missing_separator);
            }
        }
    }

    /// Adds the numeric fields of a tuple receiver.
    fn tuple_members(&mut self, display: &str) {
        let Some(elements) = tuple_elements(display) else {
            return;
        };
        for (index, ty) in elements.iter().enumerate() {
            self.sink.tuple_field(index, ty);
        }
    }

    /// Adds the methods of a trait-object receiver.
    ///
    /// The object may name several traits (`dyn Read + Write`), and each of
    /// them brings its own methods and the methods of its supertraits.
    fn dyn_members(&mut self, display: &str) -> Cancellable<()> {
        let ty = strip_regions(strip_references(display.trim()));
        let Some(bounds) = ty.strip_prefix("dyn ") else {
            return Ok(());
        };
        let names = bounds
            .split('+')
            .map(|bound| clean_type_path_text(bound.trim()))
            .filter(|name| !name.is_empty())
            .collect();
        self.trait_members(names)
    }

    /// Adds the methods of each trait bound on a type parameter.
    fn bound_members(&mut self, display: &str) -> Cancellable<()> {
        let name = simple_type_name(strip_regions(strip_references(display.trim())));
        if name.is_empty() || primitive_or_intrinsic(&name) {
            return Ok(());
        }
        let bounds = self.generic_bounds(&name);
        self.trait_members(bounds)
    }

    /// Adds the receiver methods of each named trait and its supertraits.
    ///
    /// A bound reaches the methods of every trait it requires, transitively,
    /// and the same holds for the traits a `dyn` object names. Each trait is
    /// visited once so a diamond of supertraits does not repeat a method.
    fn trait_members(&mut self, names: Vec<String>) -> Cancellable<()> {
        let mut queue = names;
        let mut visited: Vec<DeclKey> = Vec::new();
        while let Some(name) = queue.pop() {
            self.cancel.check()?;
            let Some(key) = self.resolve_trait_path(&name) else {
                continue;
            };
            if visited.contains(&key) {
                continue;
            }
            visited.push(key);
            let Some(item) = item_facts(self.db, key) else {
                continue;
            };
            let map = Substitutions::new();
            for member in &item.members {
                if matches!(
                    member.kind,
                    MemberKind::TraitMethod | MemberKind::ImplMethod
                ) && member.has_receiver
                {
                    self.sink.method(member, &item.name, &map);
                }
            }
            queue.extend(item.supertraits.iter().cloned());
        }
        Ok(())
    }

    /// Returns the trait names that constrain generic parameter `name`.
    ///
    /// A parameter may state its bounds in its own list (`<T: Clone>`), in the
    /// declaration's `where` clause (`where T: Clone`), or in both. The scan
    /// keeps the enclosing declarations, so a method inside an impl still sees
    /// the bounds of the impl's own parameters.
    fn generic_bounds(&self, name: &str) -> Vec<String> {
        let mut bounds = Vec::new();
        let ast = &self.parse.ast;
        for (_, item) in ast.item_arena().iter_enumerated() {
            if item.span.lo().to_u32() > self.offset || self.offset > item.span.hi().to_u32() {
                continue;
            }
            if let Some(generics) = item_generics(&item.kind) {
                for id in &generics.params {
                    let parameter = ast.generic_param(*id);
                    if self.db.symbol_name(parameter.name) != name {
                        continue;
                    }
                    for id in parameter.bounds() {
                        if let BoundKind::Trait(reference) = &ast.bound(*id).kind {
                            bounds.push(self.trait_reference_name(reference));
                        }
                    }
                }
            }
            let Some(clause) = item_where_clause(&item.kind) else {
                continue;
            };
            for predicate in &clause.predicates {
                let constrained = ast.ty(predicate.ty).span;
                if self.slice(constrained).trim() != name {
                    continue;
                }
                for id in &predicate.bounds {
                    if let BoundKind::Trait(reference) = &ast.bound(*id).kind {
                        bounds.push(self.trait_reference_name(reference));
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
    pub(crate) fn associated_members(
        &mut self,
        base: TextRange,
        missing_separator: bool,
        wanted: PathWanted,
    ) -> Cancellable<()> {
        let Some(name) = self.text.get(base.start as usize..base.end as usize) else {
            return Ok(());
        };
        let name = name.trim();
        let qualified = crate::completion::paths::qualified_path(self.text, base);
        let Some(mut item) = self.associated_item(name, qualified.as_deref()) else {
            let bounds = self.generic_bounds(name);
            if !bounds.is_empty() {
                let mut visited = Vec::new();
                for bound in bounds {
                    let Some(key) = self.resolve_trait_path(&bound) else {
                        continue;
                    };
                    if visited.contains(&key) {
                        continue;
                    }
                    visited.push(key);
                    let Some(item) = item_facts(self.db, key) else {
                        continue;
                    };
                    self.associated_members_of(&item, missing_separator, wanted);
                }
                return Ok(());
            }
            // A primitive has no declaration to hold its impl blocks, so the
            // associated functions come from the package's primitive table.
            self.primitive_associated_members(name, missing_separator, wanted);
            return Ok(());
        };
        if item.kind == DefKind::TypeAlias {
            let Some(target) = item.type_target.and_then(|key| item_facts(self.db, key)) else {
                return Ok(());
            };
            item = target;
        }
        self.associated_members_of(&item, missing_separator, wanted);
        Ok(())
    }

    /// Adds the associated items one type or trait declaration exposes.
    fn associated_members_of(
        &mut self,
        item: &ItemFacts,
        missing_separator: bool,
        wanted: PathWanted,
    ) {
        let map = Substitutions::new();
        for member in &item.members {
            match member.kind {
                MemberKind::Variant if wanted.values => {
                    self.sink.variant(member, &item.name, missing_separator);
                }
                MemberKind::ImplMethod | MemberKind::TraitMethod
                    if !member.has_receiver && wanted.values && !wanted.variants_only =>
                {
                    self.sink
                        .associated_function(member, &item.name, &map, missing_separator);
                }
                MemberKind::AssocType if wanted.types && !wanted.variants_only => {
                    self.sink
                        .associated_type(member, &item.name, missing_separator);
                }
                MemberKind::AssocConst if wanted.values && !wanted.variants_only => {
                    self.sink
                        .associated_const(member, &item.name, &map, missing_separator);
                }
                _ => {}
            }
        }
    }

    /// Renders a bound trait reference with its module path segments.
    fn trait_reference_name(&self, reference: &seal_ast::TraitPath) -> String {
        let mut segments: Vec<String> = reference
            .segments
            .iter()
            .map(|segment| self.db.symbol_name(segment.name).to_owned())
            .collect();
        segments.push(self.db.symbol_name(reference.name).to_owned());
        segments.join("::")
    }

    /// Resolves a trait path, including a qualified path and a builtin trait.
    fn resolve_trait_path(&self, path: &str) -> Option<DeclKey> {
        let path = clean_type_path_text(path);
        let segments: Vec<&str> = path.split("::").map(str::trim).collect();
        if segments.len() > 1 {
            if let Some(key) = crate::completion::paths::resolve_type_path(
                self.db,
                self.file,
                Some(self.offset),
                &segments,
            ) {
                if item_facts(self.db, key).is_some_and(|item| item.kind == DefKind::Trait) {
                    return Some(key);
                }
            }
        }
        let last = *segments.last()?;
        resolve_named_item_at(self.db, self.file, last, Namespace::Trait, self.offset)
            .or_else(|| resolve_type_key_at(self.db, self.file, last, Some(self.offset)))
    }

    /// Returns the declaration a `::` base names, including `Self`.
    fn associated_item(&self, name: &str, qualified: Option<&[String]>) -> Option<ItemFacts> {
        if name != "Self" {
            let key = match qualified {
                Some(segments) => {
                    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
                    crate::completion::paths::resolve_type_path(
                        self.db,
                        self.file,
                        Some(self.offset),
                        &segments,
                    )?
                }
                None => {
                    resolve_named_item_at(self.db, self.file, name, Namespace::Type, self.offset)
                        .or_else(|| {
                            resolve_named_item_at(
                                self.db,
                                self.file,
                                name,
                                Namespace::Trait,
                                self.offset,
                            )
                        })?
                }
            };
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
                    resolve_type_key_at(self.db, self.file, &self.slice(ty.span), Some(self.offset))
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

    /// Resolves a written type path to its declaration.
    fn resolve_qualified(&self, segments: &[String]) -> Option<DeclKey> {
        let last = segments.last()?;
        if segments.len() > 1 {
            let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
            if let Some(key) = crate::completion::paths::resolve_type_path(
                self.db,
                self.file,
                Some(self.offset),
                &segments,
            ) {
                return Some(key);
            }
        }
        resolve_named_item_at(self.db, self.file, last, Namespace::Type, self.offset)
            .or_else(|| {
                resolve_named_item_at(self.db, self.file, last, Namespace::Trait, self.offset)
            })
            .or_else(|| resolve_type_key_at(self.db, self.file, last, Some(self.offset)))
    }

    /// Returns a span's source text.
    fn slice(&self, span: Span) -> String {
        self.text
            .get(span.lo().to_usize()..span.hi().to_usize())
            .unwrap_or_default()
            .to_owned()
    }

    /// Adds the fields of a struct or variant literal not already written.
    pub(crate) fn literal_fields(&mut self, context: &StructFieldContext) -> Cancellable<()> {
        let Some(owner) = context.owner else {
            return Ok(());
        };
        let Some(name) = self.text.get(owner.start as usize..owner.end as usize) else {
            return Ok(());
        };
        // A literal may name its type through a module path, which the written
        // text of the last segment alone cannot resolve. The parser cannot tell
        // `module::Struct { .. }` from `Enum::Variant { .. }`, so the last
        // segment names a type first and a variant only when no type answers.
        let segments =
            crate::completion::paths::qualified_path(self.text, owner).unwrap_or_else(|| {
                name.split("::")
                    .map(|segment| segment.trim().to_owned())
                    .filter(|segment| !segment.is_empty())
                    .collect()
            });
        let mut variant_name = context.variant.clone();
        let mut key = self.resolve_qualified(&segments);
        if key.is_none() && variant_name.is_some() && segments.len() > 1 {
            let mut prefix = segments.clone();
            variant_name = prefix.pop();
            key = self.resolve_qualified(&prefix);
        }
        let Some(key) = key else {
            return Ok(());
        };
        let Some(item) = item_facts(self.db, key) else {
            return Ok(());
        };
        let map = substitution_map(&item, "");
        let written: std::collections::HashSet<String> = context.written.iter().cloned().collect();
        self.cancel.check()?;
        let variant = variant_name.as_ref().and_then(|name| {
            item.members
                .iter()
                .find(|member| member.kind == MemberKind::Variant && member.name == *name)
        });
        if let Some(variant) = variant {
            let owner = format!("{}::{}", item.name, variant.name);
            for field in &variant.fields {
                if !written.contains(&field.name) {
                    self.sink
                        .field(field, &owner, Some(&variant.name), &map, true);
                }
            }
        } else {
            for field in item
                .members
                .iter()
                .filter(|member| member.kind == MemberKind::Field)
            {
                if !written.contains(&field.name) {
                    self.sink.field(field, &item.name, None, &map, true);
                }
            }
        }
        Ok(())
    }

    fn cancel_if_requested(&self) {
        let _ = self.cancel.check();
    }
}

/// Removes generic argument lists from a written type path.
fn clean_type_path_text(ty: &str) -> String {
    let mut out = String::with_capacity(ty.len());
    let mut depth = 0usize;
    for character in ty.chars() {
        match character {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(character),
            _ => {}
        }
    }
    let out = out.trim().trim_end_matches("::").trim();
    out.to_owned()
}

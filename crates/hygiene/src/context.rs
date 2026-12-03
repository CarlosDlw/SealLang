//! The interned context table and the operations on contexts.
//!
//! A context is an interned node that records one operation (`apply_mark`,
//! `join`, `strip`) over an outer context, plus the resulting set. Interning is
//! keyed by the **set**, not by the operation: two different operation chains
//! that produce the same scopes produce the same context, so equality stays
//! integer equality and `normalize` is a lookup instead of a rewrite. That is
//! what makes a mark followed by its removal collapse back to the input context.
//!
//! Every identifier is allocated from a counter in call order. Interned sets and
//! scopes live in hash maps for lookup only; nothing ever iterates one to
//! allocate or to report.

use seal_hash::FxHashMap;

use crate::SessionId;
use crate::error::StaleContext;
use crate::scope::{DefSiteId, MarkId, ScopeData, ScopeId, ScopeKind};
use crate::set::ScopeSet;

/// Identifies one interned context.
///
/// The high half carries the session, so a context from a finished session is a
/// different value from a fresh one with the same table index. That is what makes
/// the session guard a check rather than a convention.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContextId(u64);

/// The context of source code in the first session: the empty set of scopes.
pub const ROOT: ContextId = ContextId(0);

impl ContextId {
    /// Returns the dense table index within the session.
    pub const fn index(self) -> usize {
        (self.0 & 0xffff_ffff) as usize
    }

    /// Returns the session that allocated the context.
    pub const fn session(self) -> SessionId {
        SessionId::from_u32((self.0 >> 32) as u32)
    }

    /// Creates a context identifier for a session and a table index.
    pub(crate) const fn new(session: SessionId, index: usize) -> Self {
        Self(((session.as_u32() as u64) << 32) | (index as u64 & 0xffff_ffff))
    }

    /// Returns the raw value.
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    /// Returns the low half, for reports that print a table index.
    pub const fn as_u32(self) -> u32 {
        (self.0 & 0xffff_ffff) as u32
    }
}

/// The operation that produced a context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextKind {
    /// The root context, produced by nothing.
    Root,
    /// One scope added to an outer context.
    Scope(ScopeId),
    /// The union of two contexts, recorded with its provenance scope.
    Join {
        /// The left input, lower identifier.
        left: ContextId,
        /// The right input, higher identifier.
        right: ContextId,
        /// The scope that records the join.
        scope: ScopeId,
    },
    /// A context with scopes removed, recorded with its provenance scope.
    Strip {
        /// The input context.
        inner: ContextId,
        /// The scopes that were removed.
        removed: ScopeSet,
        /// The scope that records the strip.
        scope: ScopeId,
    },
}

/// One interned context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextData {
    /// The context this one was derived from; itself for the root.
    pub outer: ContextId,
    /// The operation that produced this context.
    pub kind: ContextKind,
    /// The scopes the context carries, in ascending order.
    pub set: ScopeSet,
    /// The session that allocated it.
    pub session: SessionId,
}

/// What a scope is looked up by, so interning a scope is idempotent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ScopeKey {
    Definition(DefSiteId),
    Expansion(MarkId),
    CallSite,
}

/// The per-session context table.
#[derive(Clone, Debug)]
pub struct Contexts {
    session: SessionId,
    nodes: Vec<ContextData>,
    by_set: FxHashMap<ScopeSet, ContextId>,
    scopes: Vec<ScopeData>,
    scope_keys: FxHashMap<ScopeKey, ScopeId>,
    next_mark: u32,
}

impl Default for Contexts {
    fn default() -> Self {
        Self::new()
    }
}

impl Contexts {
    /// Creates a table holding only the root context and root scope.
    pub fn new() -> Self {
        Self::with_session(SessionId::default())
    }

    fn with_session(session: SessionId) -> Self {
        let root = ScopeData {
            kind: ScopeKind::Root,
            session,
        };
        let empty = ScopeSet::new();
        let root_context = ContextId::new(session, 0);
        let mut by_set = FxHashMap::default();
        by_set.insert(empty.clone(), root_context);
        Self {
            session,
            nodes: vec![ContextData {
                outer: root_context,
                kind: ContextKind::Root,
                set: empty,
                session,
            }],
            by_set,
            scopes: vec![root],
            scope_keys: FxHashMap::default(),
            next_mark: 0,
        }
    }

    /// Returns the root context of the current session.
    pub fn root(&self) -> ContextId {
        ContextId::new(self.session, 0)
    }

    /// Returns the root scope of the current session.
    pub fn root_scope(&self) -> ScopeId {
        ScopeId::new(self.session, 0)
    }

    /// Returns the session the table is in.
    pub fn session(&self) -> SessionId {
        self.session
    }

    /// Discards every context and scope and starts a new session.
    ///
    /// Identifiers restart at zero, which is why every handle records its
    /// session: a handle from before the reset is reported as [`StaleContext`],
    /// never silently reused.
    pub fn reset(&mut self) {
        let session = SessionId::from_u32(self.session.as_u32().wrapping_add(1));
        *self = Self::with_session(session);
    }

    /// Returns the number of interned contexts.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns whether the table holds only the root context.
    pub fn is_empty(&self) -> bool {
        self.nodes.len() <= 1
    }

    /// Returns the number of allocated scopes.
    pub fn scope_count(&self) -> usize {
        self.scopes.len()
    }

    /// Returns the mark the next [`Contexts::fresh`] call will allocate.
    pub fn next_mark(&self) -> MarkId {
        MarkId::from_u32(self.next_mark.saturating_add(1))
    }

    /// Returns the definition-site scope of `site`, allocating it on first use.
    pub fn definition(&mut self, site: DefSiteId) -> ScopeId {
        self.scope_for(ScopeKey::Definition(site), || ScopeKind::Definition(site))
    }

    /// Returns the context of a definition site: the set holding its scope.
    pub fn definition_context(&mut self, site: DefSiteId) -> ContextId {
        let scope = self.definition(site);
        let root = self.root();
        self.intern_scope(root, scope)
    }

    /// Returns the expansion scope of `mark`, allocating it on first use.
    pub fn expansion(&mut self, mark: MarkId) -> ScopeId {
        self.scope_for(ScopeKey::Expansion(mark), || ScopeKind::Expansion(mark))
    }

    /// Adds one expansion scope to a context.
    pub fn apply_mark(
        &mut self,
        context: ContextId,
        mark: MarkId,
    ) -> Result<ContextId, StaleContext> {
        let mut set = self.data(context)?.set.clone();
        let scope = self.expansion(mark);
        set.insert(scope);
        Ok(self.intern(context, ContextKind::Scope(scope), set))
    }

    /// Allocates one fresh mark over the root context.
    ///
    /// This is the `fresh()` of the API: a context whose only scope is a new
    /// expansion scope, distinct from every other call.
    pub fn fresh(&mut self) -> ContextId {
        self.next_mark = self.next_mark.saturating_add(1);
        let mark = MarkId::from_u32(self.next_mark);
        let scope = self.expansion(mark);
        let root = self.root();
        self.intern_scope(root, scope)
    }

    /// Removes one expansion scope from a context.
    ///
    /// Removing a mark the context does not carry returns the context unchanged.
    pub fn remove_mark(
        &mut self,
        context: ContextId,
        mark: MarkId,
    ) -> Result<ContextId, StaleContext> {
        let mut set = self.data(context)?.set.clone();
        let Some(scope) = self.scope_keys.get(&ScopeKey::Expansion(mark)).copied() else {
            return Ok(context);
        };
        if !set.contains(scope) {
            return Ok(context);
        }
        set.remove(scope);
        Ok(self.intern(context, ContextKind::Scope(scope), set))
    }

    /// Returns the union of two contexts.
    pub fn join(&mut self, left: ContextId, right: ContextId) -> Result<ContextId, StaleContext> {
        let left_data = self.data(left)?;
        let right_data = self.data(right)?;
        let set = left_data.set.union(&right_data.set);
        if let Some(existing) = self.by_set.get(&set) {
            return Ok(*existing);
        }
        let (low, high) = if left <= right {
            (left, right)
        } else {
            (right, left)
        };
        let scope = self.push_scope(ScopeKind::Join(low, high));
        Ok(self.intern(
            low,
            ContextKind::Join {
                left: low,
                right: high,
                scope,
            },
            set,
        ))
    }

    /// Removes these scopes from a context.
    ///
    /// The caller passes only the scopes its invocation owns, so a foreign
    /// definition scope or a foreign mark survives the operation and cannot be
    /// forged away.
    pub fn strip(
        &mut self,
        context: ContextId,
        removed: &ScopeSet,
    ) -> Result<ContextId, StaleContext> {
        let current = self.data(context)?.set.clone();
        let set = current.difference(removed);
        if set == current {
            return Ok(context);
        }
        let inner = context;
        let removed = removed.intersection(&current);
        let scope = self.push_scope(ScopeKind::Strip(inner, removed.clone()));
        Ok(self.intern(
            inner,
            ContextKind::Strip {
                inner,
                removed,
                scope,
            },
            set,
        ))
    }

    /// Returns the canonical context for these scopes.
    ///
    /// Every operation interns by its set, so the canonical context is the one
    /// the table already holds. The call exists for callers that hold a context
    /// and want the identifier equality guarantees, and it never allocates a
    /// second identity for one set.
    pub fn normalize(&self, context: ContextId) -> Result<ContextId, StaleContext> {
        let data = self.data(context)?;
        Ok(*self
            .by_set
            .get(&data.set)
            .expect("every interned context is registered by its set"))
    }

    /// Returns the caller's context: the call-site scope and nothing else.
    ///
    /// A caller's own names are spliced with this context. It holds no
    /// definition scope and no expansion scope, so a template name can never
    /// match it by accident.
    pub fn call_site(&mut self) -> ContextId {
        let scope = self.scope_for(ScopeKey::CallSite, || ScopeKind::CallSite);
        let root = self.root();
        self.intern_scope(root, scope)
    }

    /// Returns the scopes of a context.
    pub fn scopes_of(&self, context: ContextId) -> Result<&ScopeSet, StaleContext> {
        Ok(&self.data(context)?.set)
    }

    /// Returns the interned data of a context.
    pub fn data(&self, context: ContextId) -> Result<&ContextData, StaleContext> {
        if context.session() != self.session {
            return Err(StaleContext {
                id: context.as_u32(),
                found: context.session(),
                current: self.session,
            });
        }
        match self.nodes.get(context.index()) {
            Some(data) if data.session == self.session => Ok(data),
            Some(data) => Err(StaleContext {
                id: context.as_u32(),
                found: data.session,
                current: self.session,
            }),
            None => Err(StaleContext {
                id: context.as_u32(),
                found: SessionId::default(),
                current: self.session,
            }),
        }
    }

    /// Returns what a scope means.
    pub fn scope_kind(&self, scope: ScopeId) -> Result<&ScopeKind, StaleContext> {
        if scope.session() != self.session {
            return Err(StaleContext {
                id: scope.as_u32(),
                found: scope.session(),
                current: self.session,
            });
        }
        match self.scopes.get(scope.index()) {
            Some(data) if data.session == self.session => Ok(&data.kind),
            Some(data) => Err(StaleContext {
                id: scope.as_u32(),
                found: data.session,
                current: self.session,
            }),
            None => Err(StaleContext {
                id: scope.as_u32(),
                found: SessionId::default(),
                current: self.session,
            }),
        }
    }

    /// Returns the definition site of a context, when it carries exactly one.
    ///
    /// A joined context may carry two definition scopes; `def_sites_of` exposes
    /// both and resolution uses the whole set, so this accessor reports the
    /// lowest one and exists for single-definition contexts (the common case).
    pub fn def_site_of(&self, context: ContextId) -> Result<Option<DefSiteId>, StaleContext> {
        let mut sites = self.def_sites_of(context)?;
        Ok(sites.next())
    }

    /// Returns every definition site a context carries, in scope order.
    pub fn def_sites_of(
        &self,
        context: ContextId,
    ) -> Result<impl Iterator<Item = DefSiteId> + '_, StaleContext> {
        let set = &self.data(context)?.set;
        Ok(set
            .iter()
            .filter_map(|scope| match &self.scopes[scope.index()].kind {
                ScopeKind::Definition(site) => Some(*site),
                _ => None,
            }))
    }

    /// Returns the outermost expansion mark of a context.
    ///
    /// Scopes iterate in ascending order, so the last expansion scope is the one
    /// allocated most recently. A joined context may carry several marks; this
    /// reports the outermost one and `scopes_of` exposes the whole set.
    pub fn expansion_of(&self, context: ContextId) -> Result<Option<MarkId>, StaleContext> {
        let set = &self.data(context)?.set;
        let mut found = None;
        for scope in set.iter() {
            if let ScopeKind::Expansion(mark) = &self.scopes[scope.index()].kind {
                found = Some(*mark);
            }
        }
        Ok(found)
    }

    /// Returns whether the context is the root context.
    pub fn is_root(&self, context: ContextId) -> Result<bool, StaleContext> {
        Ok(self.data(context)?.set.is_empty())
    }

    /// Returns whether `context` was derived from `ancestor`.
    ///
    /// A context is a descendant exactly when its set contains the ancestor's,
    /// which is reflexive and transitive by construction.
    pub fn is_descendant(
        &self,
        context: ContextId,
        ancestor: ContextId,
    ) -> Result<bool, StaleContext> {
        let context = self.data(context)?.set.clone();
        let ancestor = &self.data(ancestor)?.set;
        Ok(context.is_superset(ancestor))
    }

    /// Interns a context whose only difference from `outer` is one scope.
    fn intern_scope(&mut self, outer: ContextId, scope: ScopeId) -> ContextId {
        let mut set = self
            .nodes
            .get(outer.index())
            .map(|data| data.set.clone())
            .unwrap_or_default();
        set.insert(scope);
        self.intern(outer, ContextKind::Scope(scope), set)
    }

    /// Interns a context by its set.
    fn intern(&mut self, outer: ContextId, kind: ContextKind, set: ScopeSet) -> ContextId {
        if let Some(existing) = self.by_set.get(&set) {
            return *existing;
        }
        let id = ContextId::new(self.session, self.nodes.len());
        self.nodes.push(ContextData {
            outer,
            kind,
            set: set.clone(),
            session: self.session,
        });
        self.by_set.insert(set, id);
        id
    }

    /// Returns the scope for a key, allocating it on first use.
    fn scope_for(&mut self, key: ScopeKey, kind: impl FnOnce() -> ScopeKind) -> ScopeId {
        if let Some(scope) = self.scope_keys.get(&key) {
            return *scope;
        }
        let scope = self.push_scope(kind());
        self.scope_keys.insert(key, scope);
        scope
    }

    /// Appends one scope to the table.
    fn push_scope(&mut self, kind: ScopeKind) -> ScopeId {
        debug_assert!(
            kind.is_member() || matches!(kind, ScopeKind::Join(..) | ScopeKind::Strip(..)),
            "a scope kind is either a set member or an operation record"
        );
        let scope = ScopeId::new(self.session, self.scopes.len());
        self.scopes.push(ScopeData {
            kind,
            session: self.session,
        });
        scope
    }
}

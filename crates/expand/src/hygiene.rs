//! Syntax contexts, marks, and definition sites.
//!
//! Hygienic expansion needs one question answered for every name: which
//! expansion produced it? The answer is a [`SyntaxContextId`] carried by the
//! token. This module owns the table that gives a context meaning.
//!
//! A context is the pair `(definition site, mark)`. A source token is
//! [`SyntaxContextId::ROOT`]. Each expansion allocates one fresh mark and
//! interns the pair, so two expansions of the same macro get different contexts
//! and their locals cannot capture each other. The table is owned by the
//! compilation, not by a global: a second run in the same process reproduces the
//! same marks because allocation follows the deterministic traversal.
//!
//! [`DefSite`] identifies the module and file a macro's body belongs to. The
//! engine stores opaque numeric handles so it never depends on the HIR's ID
//! types; the caller maps them.
//!
//! A context is interned by its **set of scopes**. Most contexts are built from
//! one definition site and one mark, but `join` and `strip` produce sets no such
//! pair can name; interning by set gives every set one handle, which is what lets
//! the resolver compare two contexts by integer identity first and by subset
//! second.

use seal_hash::FxHashMap;
use seal_hygiene::{
    ContextId as SetContextId, Contexts, DefSiteId as SetDefSiteId, MarkId as SetMarkId, ScopeKind,
    ScopeSet,
};
use seal_symbol::SyntaxContextId;

/// Why a hygiene operation was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HygieneError {
    /// The context belongs to a table that has been reset, or to no table.
    Stale,
    /// The operation would merge scopes from different definition sites.
    ///
    /// Two contexts that resolve beside different macros name different worlds;
    /// joining them would make an unqualified name impossible to resolve, so the
    /// operation is refused instead of picking one site.
    Foreign,
}

/// One context as a tool sees it: its handle, its scopes, and the definitions
/// and expansions those scopes name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextSnapshot {
    /// The dense context index.
    pub context: u32,
    /// The scope indices, ascending.
    pub scopes: Vec<u32>,
    /// The definition-site handles, in scope order.
    pub def_sites: Vec<u32>,
    /// The expansion marks, in scope order.
    pub marks: Vec<u32>,
}

/// A fresh mark allocated for one expansion.
///
/// Mark `0` is reserved for source code, so a mark is never reused for a second
/// expansion in the same compilation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct MarkId(u32);

impl MarkId {
    /// The mark of source code.
    pub const ROOT: Self = Self(0);

    /// Returns the raw value.
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Creates a mark from a raw value.
    pub const fn from_u32(value: u32) -> Self {
        Self(value)
    }
}

/// A handle for one definition site.
///
/// [`DefSiteId::ROOT`] means "no expansion site": source code, or a macro whose
/// body was written directly in the file being compiled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DefSiteId(u32);

impl DefSiteId {
    /// The root definition site.
    pub const ROOT: Self = Self(0);

    /// Returns the raw value.
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Creates a handle from a raw value.
    pub const fn from_u32(value: u32) -> Self {
        Self(value)
    }
}

/// The module and file a macro body resolves in.
///
/// The fields are opaque handles from the caller's ID space. The engine compares
/// them and reports them; it never interprets them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DefSite {
    /// The package.
    pub package: u32,
    /// The package instance.
    pub instance: u32,
    /// The module.
    pub module: u32,
    /// The file, for that file's imports.
    pub file: u32,
}

impl DefSite {
    /// Creates a definition site from four opaque handles.
    pub const fn new(package: u32, instance: u32, module: u32, file: u32) -> Self {
        Self {
            package,
            instance,
            module,
            file,
        }
    }
}

/// What one syntax context means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextInfo {
    /// The module and file the body belongs to.
    pub def_site: DefSiteId,
    /// The expansion's mark.
    pub mark: MarkId,
}

/// The per-compilation context table.
///
/// Contexts are interned by `(def_site, mark)`: allocating the same pair twice
/// yields the same handle, so a repeated query cannot create a second identity
/// for one expansion. Marks come from a counter, never from a hash map or a
/// thread-local, which keeps two clean builds identical.
#[derive(Clone, Debug)]
pub struct Hygiene {
    info: Vec<ContextInfo>,
    sites: Vec<DefSite>,
    interned: FxHashMap<(DefSiteId, MarkId), SyntaxContextId>,
    next_mark: u32,
    /// The scope-set view of every context, owned per table so no process-global
    /// state can leak between compilations.
    sets: Contexts,
    /// The set context of each definition site, allocated on first use.
    site_contexts: FxHashMap<DefSiteId, SetContextId>,
    /// The set context of each declarative context, indexed by its handle.
    context_sets: Vec<SetContextId>,
    /// The handle of each set, so a set that was built twice is one context.
    by_set: FxHashMap<SetContextId, SyntaxContextId>,
}

impl Default for Hygiene {
    fn default() -> Self {
        Self::new()
    }
}

impl Hygiene {
    /// Creates a table containing only the root context.
    pub fn new() -> Self {
        let mut interned = FxHashMap::default();
        interned.insert((DefSiteId::ROOT, MarkId::ROOT), SyntaxContextId::ROOT);
        let sets = Contexts::new();
        let root = sets.root();
        Self {
            info: vec![ContextInfo {
                def_site: DefSiteId::ROOT,
                mark: MarkId::ROOT,
            }],
            sites: vec![DefSite::default()],
            interned,
            next_mark: 0,
            sets,
            site_contexts: FxHashMap::default(),
            context_sets: vec![root],
            by_set: FxHashMap::default(),
        }
    }

    /// Returns the session this table belongs to.
    ///
    /// A context handle carries no session of its own, so a caller that keeps
    /// handles must compare this value before using them.
    pub fn session(&self) -> u32 {
        self.sets.session().as_u32()
    }

    /// Returns whether this table interned `ctx`.
    pub fn known(&self, ctx: SyntaxContextId) -> bool {
        self.set_context(ctx).is_some()
    }

    /// Discards every allocated context and mark.
    ///
    /// Called between compilations so a reused engine cannot make the same source
    /// produce different contexts.
    pub fn reset(&mut self) {
        // The table starts a new session instead of a new table: the session in
        // every context id is what makes a handle from before the reset stale
        // rather than silently reused, and a fresh table would restart at zero.
        self.sets.reset();
        let root = self.sets.root();
        self.info = vec![ContextInfo {
            def_site: DefSiteId::ROOT,
            mark: MarkId::ROOT,
        }];
        self.sites = vec![DefSite::default()];
        self.interned.clear();
        self.interned
            .insert((DefSiteId::ROOT, MarkId::ROOT), SyntaxContextId::ROOT);
        self.next_mark = 0;
        self.site_contexts.clear();
        self.context_sets = vec![root];
        self.by_set.clear();
    }

    /// Returns the scope-set table behind the declarative contexts.
    ///
    /// The table is owned by this [`Hygiene`], so two engines in one process
    /// cannot see each other's scopes.
    pub fn sets(&self) -> &Contexts {
        &self.sets
    }

    /// Returns the set context of one declarative context.
    ///
    /// A handle that this table never interned, such as one from another engine
    /// or from a previous session, has no set and is reported as `None`.
    pub fn set_context(&self, ctx: SyntaxContextId) -> Option<SetContextId> {
        self.context_sets.get(ctx.index()).copied()
    }

    /// Returns the scopes of one declarative context.
    pub fn scope_set(&self, ctx: SyntaxContextId) -> Option<&ScopeSet> {
        let context = self.set_context(ctx)?;
        self.sets.scopes_of(context).ok()
    }

    /// Returns the definition-site scope of a context, for traces and tests.
    pub fn set_def_site_scope(&self, ctx: SyntaxContextId) -> Option<seal_hygiene::ScopeId> {
        let context = self.set_context(ctx)?;
        let set = self.sets.scopes_of(context).ok()?;
        set.iter().find(|scope| {
            self.sets
                .scope_kind(*scope)
                .is_ok_and(|kind| matches!(kind, seal_hygiene::ScopeKind::Definition(_)))
        })
    }

    /// Returns the expansion scope of a context, for traces and tests.
    pub fn set_expansion_scope(&self, ctx: SyntaxContextId) -> Option<seal_hygiene::ScopeId> {
        let context = self.set_context(ctx)?;
        let set = self.sets.scopes_of(context).ok()?;
        set.iter().find(|scope| {
            self.sets
                .scope_kind(*scope)
                .is_ok_and(|kind| matches!(kind, seal_hygiene::ScopeKind::Expansion(_)))
        })
    }

    /// Interns a definition site.
    ///
    /// The same site values always produce the same handle, and the handle is
    /// stable for the life of the table.
    pub fn intern_site(&mut self, site: DefSite) -> DefSiteId {
        if let Some(index) = self.sites.iter().position(|known| *known == site) {
            return DefSiteId::from_u32(index as u32);
        }
        let id = DefSiteId::from_u32(self.sites.len() as u32);
        self.sites.push(site);
        id
    }

    /// Returns the definition site a handle names.
    pub fn site(&self, id: DefSiteId) -> Option<DefSite> {
        self.sites.get(id.0 as usize).copied()
    }

    /// Returns the definition site of a context.
    pub fn def_site_of(&self, ctx: SyntaxContextId) -> DefSiteId {
        self.info
            .get(ctx.index())
            .map_or(DefSiteId::ROOT, |info| info.def_site)
    }

    /// Returns the mark of a context.
    pub fn mark_of(&self, ctx: SyntaxContextId) -> MarkId {
        self.info
            .get(ctx.index())
            .map_or(MarkId::ROOT, |info| info.mark)
    }

    /// Returns the meaning of a context.
    pub fn context(&self, ctx: SyntaxContextId) -> Option<ContextInfo> {
        self.info.get(ctx.index()).copied()
    }

    /// Interns `(def_site, mark)`.
    ///
    /// The scope-set view is built here, once per context: a definition site
    /// contributes one `Definition` scope, an expansion contributes one
    /// `Expansion` scope on top of it, and the root context contributes nothing.
    /// A mark the table has not seen in this session is allocated on demand.
    pub fn intern(&mut self, def_site: DefSiteId, mark: MarkId) -> SyntaxContextId {
        if let Some(ctx) = self.interned.get(&(def_site, mark)) {
            return *ctx;
        }
        let set = self.set_context_of(def_site, mark);
        let ctx = self.intern_set(set);
        self.interned.insert((def_site, mark), ctx);
        ctx
    }

    /// Interns one set of scopes and returns the canonical handle.
    ///
    /// The empty set is the root context. Every other set has exactly one
    /// handle, whatever operations built it, so two contexts are equal exactly
    /// when their sets are.
    pub fn intern_set(&mut self, context: SetContextId) -> SyntaxContextId {
        if context == self.sets.root() {
            return SyntaxContextId::ROOT;
        }
        if let Some(ctx) = self.by_set.get(&context) {
            return *ctx;
        }
        let set = match self.sets.scopes_of(context) {
            Ok(set) => set.clone(),
            Err(_) => return SyntaxContextId::ROOT,
        };
        let mut sites = Vec::new();
        let mut marks = Vec::new();
        for scope in set.iter() {
            match self.sets.scope_kind(scope) {
                Ok(ScopeKind::Definition(site)) => sites.push(*site),
                Ok(ScopeKind::Expansion(mark)) => marks.push(*mark),
                _ => {}
            }
        }
        // The legacy views stay total: the first definition site and the only
        // mark, or the root mark when the set carries several.
        let def_site = sites
            .first()
            .map_or(DefSiteId::ROOT, |site| DefSiteId::from_u32(site.as_u32()));
        let mark = if marks.len() == 1 {
            MarkId::from_u32(marks[0].as_u32())
        } else {
            MarkId::ROOT
        };
        let ctx = SyntaxContextId::from_index(self.info.len());
        self.info.push(ContextInfo { def_site, mark });
        self.context_sets.push(context);
        self.by_set.insert(context, ctx);
        ctx
    }

    /// Returns the context of one definition site.
    pub fn definition_context(&mut self, def_site: DefSiteId) -> SyntaxContextId {
        self.intern(def_site, MarkId::ROOT)
    }

    /// Returns a fresh context over the definition site of `ctx`.
    ///
    /// A fresh context adds one new introduction scope and keeps the definition
    /// site, so its names resolve beside the macro and stay private.
    pub fn fresh_over(&mut self, ctx: SyntaxContextId) -> Option<SyntaxContextId> {
        let def_site = self.def_site_of(ctx);
        Some(self.fresh(def_site).0)
    }

    /// Joins two contexts that share one definition-site family.
    ///
    /// The sets must name exactly the same definition sites. A join across
    /// different sites would make an unqualified name reach two modules, which
    /// the resolver has no way to disambiguate, so it is refused as
    /// [`HygieneError::Foreign`].
    pub fn join_contexts(
        &mut self,
        left: SyntaxContextId,
        right: SyntaxContextId,
    ) -> Result<SyntaxContextId, HygieneError> {
        let left_set = self.set_context(left).ok_or(HygieneError::Stale)?;
        let right_set = self.set_context(right).ok_or(HygieneError::Stale)?;
        let left_sites = self.def_sites_of(left).ok_or(HygieneError::Stale)?;
        let right_sites = self.def_sites_of(right).ok_or(HygieneError::Stale)?;
        if left_sites != right_sites {
            return Err(HygieneError::Foreign);
        }
        let joined = self
            .sets
            .join(left_set, right_set)
            .map_err(|_| HygieneError::Stale)?;
        Ok(self.intern_set(joined))
    }

    /// Removes the scopes `owned` carries from `ctx`.
    ///
    /// `owned` is the current invocation's context, so the operation removes
    /// that invocation's definition scope and marks and nothing else. A foreign
    /// definition or mark survives, which is what keeps the operation from being
    /// a way to strip another macro's private name.
    pub fn strip_context(
        &mut self,
        owned: SyntaxContextId,
        ctx: SyntaxContextId,
    ) -> Result<SyntaxContextId, HygieneError> {
        let owned_set = self.scope_set(owned).ok_or(HygieneError::Stale)?.clone();
        let target = self.set_context(ctx).ok_or(HygieneError::Stale)?;
        let stripped = self
            .sets
            .strip(target, &owned_set)
            .map_err(|_| HygieneError::Stale)?;
        Ok(self.intern_set(stripped))
    }

    /// Returns the definition sites of `ctx`, in scope order.
    pub fn def_sites_of(&self, ctx: SyntaxContextId) -> Option<Vec<DefSiteId>> {
        let context = self.set_context(ctx)?;
        let sites = self.sets.def_sites_of(context).ok()?;
        Some(
            sites
                .map(|site| DefSiteId::from_u32(site.as_u32()))
                .collect(),
        )
    }

    /// Returns the expansion marks of `ctx`, in scope order.
    pub fn marks_of(&self, ctx: SyntaxContextId) -> Option<Vec<MarkId>> {
        let context = self.set_context(ctx)?;
        let set = self.sets.scopes_of(context).ok()?;
        let mut marks = Vec::new();
        for scope in set.iter() {
            if let Ok(ScopeKind::Expansion(mark)) = self.sets.scope_kind(scope) {
                marks.push(MarkId::from_u32(mark.as_u32()));
            }
        }
        Some(marks)
    }

    /// Returns the scope handles of `ctx`, in ascending order.
    pub fn scopes_of(&self, ctx: SyntaxContextId) -> Option<Vec<u32>> {
        let context = self.set_context(ctx)?;
        let set = self.sets.scopes_of(context).ok()?;
        Some(set.iter().map(|scope| scope.as_u32()).collect())
    }

    /// Returns every context as a sorted snapshot.
    ///
    /// The order is the dense handle order, so a report is byte-identical
    /// across two clean runs that did the same work.
    pub fn snapshot(&self) -> Vec<ContextSnapshot> {
        self.info
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let ctx = SyntaxContextId::from_index(index);
                let scopes = self.scopes_of(ctx).unwrap_or_default();
                let def_sites = self
                    .def_sites_of(ctx)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|site| site.as_u32())
                    .collect();
                let marks = self
                    .marks_of(ctx)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|mark| mark.as_u32())
                    .collect();
                ContextSnapshot {
                    context: index as u32,
                    scopes,
                    def_sites,
                    marks,
                }
            })
            .collect()
    }

    /// Builds the set context of one `(def_site, mark)` pair.
    fn set_context_of(&mut self, def_site: DefSiteId, mark: MarkId) -> SetContextId {
        let base = if def_site == DefSiteId::ROOT {
            self.sets.root()
        } else if let Some(context) = self.site_contexts.get(&def_site) {
            *context
        } else {
            let context = self
                .sets
                .definition_context(SetDefSiteId::from_u32(def_site.as_u32()));
            self.site_contexts.insert(def_site, context);
            context
        };
        if mark == MarkId::ROOT {
            return base;
        }
        self.sets
            .apply_mark(base, SetMarkId::from_u32(mark.as_u32()))
            .expect("the definition context is in the current session")
    }

    /// Allocates one fresh mark at `def_site` and returns its context.
    ///
    /// Marks are allocated in call order, so a deterministic traversal produces
    /// the same sequence on every run.
    pub fn fresh(&mut self, def_site: DefSiteId) -> (SyntaxContextId, MarkId) {
        self.next_mark = self.next_mark.saturating_add(1);
        let mark = MarkId::from_u32(self.next_mark);
        (self.intern(def_site, mark), mark)
    }

    /// Returns the next mark that will be allocated.
    pub fn next_mark(&self) -> MarkId {
        MarkId::from_u32(self.next_mark.saturating_add(1))
    }

    /// Returns the number of contexts in the table.
    pub fn len(&self) -> usize {
        self.info.len()
    }

    /// Returns `true` when the table holds only the root context.
    pub fn is_empty(&self) -> bool {
        self.info.len() <= 1
    }
}

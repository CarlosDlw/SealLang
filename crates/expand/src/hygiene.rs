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

use seal_hash::FxHashMap;
use seal_symbol::SyntaxContextId;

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
        Self {
            info: vec![ContextInfo {
                def_site: DefSiteId::ROOT,
                mark: MarkId::ROOT,
            }],
            sites: vec![DefSite::default()],
            interned,
            next_mark: 0,
        }
    }

    /// Discards every allocated context and mark.
    ///
    /// Called between compilations so a reused engine cannot make the same source
    /// produce different contexts.
    pub fn reset(&mut self) {
        *self = Self::new();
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
    pub fn intern(&mut self, def_site: DefSiteId, mark: MarkId) -> SyntaxContextId {
        if let Some(ctx) = self.interned.get(&(def_site, mark)) {
            return *ctx;
        }
        let ctx = SyntaxContextId::from_index(self.info.len());
        self.info.push(ContextInfo { def_site, mark });
        self.interned.insert((def_site, mark), ctx);
        ctx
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

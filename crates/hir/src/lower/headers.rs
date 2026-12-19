//! The header and body phases of one lowering pass.
//!
//! Lowering splits where the first body starts. The header phase collects every
//! declaration, lowers every signature, and installs the module scopes; the body
//! phase lowers one owner at a time. Nothing in the body phase feeds back into
//! the header, so the pass can stay alive between the two and a consumer can ask
//! for a single body without redoing the header.
//!
//! The split does not change what the compiler sees: [`PackageHeaders::finish`]
//! lowers the bodies in declaration order and then runs the passes that need
//! them.

use seal_def::DefId;
use seal_hash::FxHashMap;

use super::{ItemRef, Lowering};
use crate::{BodyId, Hir, MacroHost};

/// One body the header phase found and the body phase lowers.
///
/// The request names the owner and the item that declares it, not the lowered
/// node, so a body is still read from the tree when it is lowered and the header
/// keeps no second copy of a signature.
#[derive(Clone, Copy, Debug)]
pub(super) struct BodyRequest {
    /// The definition the body belongs to.
    pub(super) owner: DefId,
    /// The item that declares it, which names the unit the body is lowered in.
    pub(super) item: ItemRef,
    /// Which lowering the body needs.
    pub(super) kind: BodyRequestKind,
}

/// The lowering a body request needs.
#[derive(Clone, Copy, Debug)]
pub(super) enum BodyRequestKind {
    /// A file-scope constant or static initializer.
    Value,
    /// A function body.
    Function,
    /// A trait method's default body.
    TraitMethod,
}

/// One lowering pass after its header phase.
///
/// The value holds every declaration, signature, and module table of the
/// package, plus one request per body it found. [`lower_body`](Self::lower_body)
/// lowers a body on demand, [`hir`](Self::hir) reads the tree built so far, and
/// [`finish`](Self::finish) lowers the rest and runs the checks that read them.
///
/// It borrows the trees and the contexts the pass lowers against, so the source
/// has to outlive it: a body cannot be lowered after its file is dropped.
pub struct PackageHeaders<'a> {
    lowering: Lowering<'a>,
    requests: Vec<BodyRequest>,
    /// Where each owner's request sits in `requests`.
    request_index: FxHashMap<DefId, usize>,
}

impl<'a> PackageHeaders<'a> {
    pub(super) fn new(mut lowering: Lowering<'a>, requests: Vec<BodyRequest>) -> Self {
        // Header facts are built before any body is lowered, so the macro
        // prelude path has to be part of the header result. The final tree sets
        // it again after the body phase, which keeps both views identical.
        let macro_prelude = lowering.supermacro_prelude_module();
        lowering.hir_mut().set_macro_prelude(macro_prelude);
        let request_index = requests
            .iter()
            .enumerate()
            .map(|(index, request)| (request.owner, index))
            .collect();
        Self {
            lowering,
            requests,
            request_index,
        }
    }

    /// Returns the tree built so far.
    ///
    /// After the header phase it holds every declaration, signature, type, and
    /// module table of the package, and no body. A body appears only when it has
    /// been lowered, and the public API table stays empty until
    /// [`finish`](Self::finish), because validating a public const or static
    /// reads its declared type from its body.
    pub fn hir(&self) -> &Hir {
        &self.lowering.hir
    }

    /// Lowers the body owned by `owner` and returns its id.
    ///
    /// Returns `None` when the owner has no independently lowerable body: a
    /// closure, a local static, an extern function, a trait method without a
    /// default body, or a definition the pass did not lower. A closure and a
    /// local static belong to the body that creates them, because their capture
    /// context is that body's frame.
    ///
    /// A second call for the same owner returns the existing body instead of
    /// lowering it again.
    pub fn lower_body(&mut self, owner: DefId) -> Option<BodyId> {
        let index = *self.request_index.get(&owner)?;
        let request = self.requests[index];
        self.lowering.lower_owner(request);
        self.lowering.hir.body_id_of(owner)
    }

    /// Lowers every body that is not lowered yet, then the passes that read
    /// them, and returns the finished tree.
    ///
    /// This is the whole-package path: `lower_package` is exactly this call, and
    /// a compilation without a macro runtime uses it too. The definitions are
    /// still published and resolved; only their bodies stay uncompiled.
    pub fn finish(mut self) -> Hir {
        // Without a runtime no definition compiles, but each body is still
        // lowered once here, under the module a macro body sees.
        self.lowering.install_builtin_bodies();
        self.lowering.lower_deferred_item_calls();
        self.lowering.prepare_macro_definitions();
        self.refresh_requests();
        self.finish_impl()
    }

    /// Lowers every macro definition through `host`, then every body, then the
    /// passes that read them, and returns the finished tree.
    ///
    /// The order is the design's: headers, then the macro definitions, then the
    /// rest of the bodies. A definition is compiled from its own lowered body, so
    /// the host sees exactly what the compiler would run, and the definitions
    /// exist before any body that calls one is lowered.
    ///
    /// Lowering bodies on demand first is allowed, but the ids of those bodies
    /// then follow the order they were requested in.
    pub fn finish_with<'h>(mut self, host: &'h mut dyn MacroHost) -> Hir
    where
        'h: 'a,
    {
        // The host is installed before the first definition compiles: a body
        // lowered for a definition's unit may expand an invocation, and a
        // definition a unit invokes may be compiled on demand (design D40).
        self.lowering.install_host(host);
        self.lowering.install_builtin_bodies();
        self.lowering.lower_deferred_item_calls();
        self.lowering.prepare_macro_definitions();
        self.refresh_requests();
        self.finish_impl()
    }

    /// Lowers only the bodies `include` accepts, then the passes that read them.
    ///
    /// The filter sees the tree after the header phase and the macro definitions,
    /// so a consumer can select the owners of one file or one declaration kind.
    /// A body the host lowers on demand for a macro definition's unit is still
    /// lowered: the filter chooses the initial set, not a sandbox.
    ///
    /// `before_bodies` runs after every header diagnostic has been emitted and
    /// before the first selected body is lowered. A consumer that reports
    /// header and body diagnostics separately uses that point to collect the
    /// header phase's diagnostic trail without lowering a second time.
    pub fn finish_selected<B, F>(mut self, before_bodies: B, include: F) -> Hir
    where
        B: FnOnce(),
        F: Fn(&Hir, DefId) -> bool,
    {
        self.lowering.install_builtin_bodies();
        self.lowering.lower_deferred_item_calls();
        self.lowering.prepare_macro_definitions();
        self.refresh_requests();
        before_bodies();
        for request in self.requests.iter().copied() {
            seal_cancel::checkpoint();
            if include(&self.lowering.hir, request.owner) {
                self.lowering.lower_owner(request);
            }
        }
        self.lowering.finish_body_phase();
        self.lowering.into_hir()
    }

    /// Runs the header-level passes that finish the declaration image.
    ///
    /// Item expansion, deferred host item calls, and macro definition
    /// compilation all complete before bodies start; a snapshot stores that
    /// finished image and never repeats these passes.
    pub(super) fn finish_header_only(&mut self) {
        self.lowering.install_builtin_bodies();
        self.lowering.lower_deferred_item_calls();
        self.lowering.prepare_macro_definitions();
        self.refresh_requests();
    }

    /// Freezes the finished header pass into an owned snapshot.
    pub(super) fn into_snapshot(mut self) -> Option<super::snapshot::HeaderSnapshot> {
        self.lowering.clear_host();
        self.lowering
            .into_snapshot(self.requests, self.request_index)
    }

    /// Finishes the declarations of a consumer that reads no body.
    ///
    /// The item and attribute fixed point runs here, because a generated item is
    /// a declaration and the host is installed; the remaining bodies are not
    /// lowered. The passes that read a body are skipped with them, so a header
    /// consumer pays for the header and the macro definitions, not for every
    /// body in the package. A consumer that reads bodies uses [`Self::finish`]
    /// or [`Self::finish_with`] instead.
    pub fn into_declarations(mut self) -> Hir {
        self.lowering.lower_deferred_item_calls();
        // Naming and compiling the package's definitions lowers every declared
        // signature, which a package that declares no `@supermacro` does not
        // need: the item fixed point already compiled every definition an
        // invocation reached.
        if self.lowering.has_macro_definitions() {
            self.lowering.prepare_macro_definitions();
        }
        self.lowering.into_hir()
    }

    /// The rest of the phase, with the host already installed for the bodies.
    ///
    /// A pass without a runtime keeps `None`: no definition is compiled, so no
    /// invocation has a handle to run and none reaches a host.
    /// Rebuilds the body requests after the header phase finishes.
    ///
    /// The header fixed point and the macro host can both append units, so
    /// every declaration source that exists at the end of the header phase gets
    /// its body request, including generated items.
    fn refresh_requests(&mut self) {
        self.lowering.lower_declared_value_types();
        self.requests = self.lowering.body_requests();
        self.request_index = self
            .requests
            .iter()
            .enumerate()
            .map(|(index, request)| (request.owner, index))
            .collect();
    }

    fn finish_impl(mut self) -> Hir {
        for request in self.requests.iter().copied() {
            seal_cancel::checkpoint();
            self.lowering.lower_owner(request);
        }
        self.lowering.finish_body_phase();
        self.lowering.into_hir()
    }
}

impl Lowering<'_> {
    /// Names every body the header phase found, in the order it lowers them.
    ///
    /// Values come first, then functions, then trait default bodies, which is
    /// the order the pass has always used. A closure and a local static are
    /// lowered inside the body that creates them, so they get no request of
    /// their own.
    pub(super) fn body_requests(&self) -> Vec<BodyRequest> {
        let mut requests = Vec::with_capacity(
            self.value_items.len()
                + self.function_items.len()
                + self.trait_method_items.len()
                + self.assoc_const_items.len(),
        );
        for (item, owner) in &self.value_items {
            if !self.item_visible(item.unit, item.id) {
                continue;
            }
            requests.push(BodyRequest {
                owner: *owner,
                item: *item,
                kind: BodyRequestKind::Value,
            });
        }
        for (item, owner) in &self.function_items {
            if !self.item_visible(item.unit, item.id) {
                continue;
            }
            requests.push(BodyRequest {
                owner: *owner,
                item: *item,
                kind: BodyRequestKind::Function,
            });
        }
        for (item, owner) in &self.trait_method_items {
            if !self.item_visible(item.unit, item.id) {
                continue;
            }
            requests.push(BodyRequest {
                owner: *owner,
                item: *item,
                kind: BodyRequestKind::TraitMethod,
            });
        }
        for (item, owner) in &self.assoc_const_items {
            if !self.item_visible(item.unit, item.id) {
                continue;
            }
            requests.push(BodyRequest {
                owner: *owner,
                item: *item,
                kind: BodyRequestKind::Value,
            });
        }
        requests
    }

    /// Lowers the body `request` names, unless the tree already has it.
    ///
    /// A body enters the tree only when it is complete, so asking for the same
    /// owner twice keeps the first body instead of lowering a second one.
    pub(super) fn lower_owner(&mut self, request: BodyRequest) {
        seal_cancel::checkpoint();
        if self.hir.body_id_of(request.owner).is_some() {
            return;
        }
        // A body reached by a running unit is lowered while the caller's own
        // body is still being lowered, so the caller's unit returns when this
        // one ends.
        let saved = self.saved_unit();
        self.enter_unit(request.item.unit);
        match request.kind {
            BodyRequestKind::Value => self.lower_value_owner(request.item, request.owner),
            BodyRequestKind::Function => self.lower_function_owner(request.item, request.owner),
            BodyRequestKind::TraitMethod => {
                self.lower_trait_method_owner(request.item, request.owner);
            }
        }
        self.restore_unit(saved);
    }
}

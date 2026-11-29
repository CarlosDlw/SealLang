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

use super::{ItemRef, Lowering};
use crate::Hir;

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
/// The value borrows every tree and context the pass lowers against, so a body
/// cannot be lowered after its source is dropped.
pub(super) struct PackageHeaders<'a> {
    lowering: Lowering<'a>,
    requests: Vec<BodyRequest>,
}

impl<'a> PackageHeaders<'a> {
    pub(super) fn new(lowering: Lowering<'a>, requests: Vec<BodyRequest>) -> Self {
        Self { lowering, requests }
    }

    /// Lowers every body and then the passes that read them.
    pub(super) fn finish(mut self) -> Hir {
        for request in self.requests.iter().copied() {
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
            self.value_items.len() + self.function_items.len() + self.trait_method_items.len(),
        );
        for (item, owner) in &self.value_items {
            requests.push(BodyRequest {
                owner: *owner,
                item: *item,
                kind: BodyRequestKind::Value,
            });
        }
        for (item, owner) in &self.function_items {
            requests.push(BodyRequest {
                owner: *owner,
                item: *item,
                kind: BodyRequestKind::Function,
            });
        }
        for (item, owner) in &self.trait_method_items {
            requests.push(BodyRequest {
                owner: *owner,
                item: *item,
                kind: BodyRequestKind::TraitMethod,
            });
        }
        requests
    }

    /// Lowers the body `request` names, unless the tree already has it.
    ///
    /// A body enters the tree only when it is complete, so asking for the same
    /// owner twice keeps the first body instead of lowering a second one.
    pub(super) fn lower_owner(&mut self, request: BodyRequest) {
        if self.hir.body_id_of(request.owner).is_some() {
            return;
        }
        self.enter_unit(request.item.unit);
        match request.kind {
            BodyRequestKind::Value => self.lower_value_owner(request.item, request.owner),
            BodyRequestKind::Function => self.lower_function_owner(request.item, request.owner),
            BodyRequestKind::TraitMethod => {
                self.lower_trait_method_owner(request.item, request.owner);
            }
        }
    }
}

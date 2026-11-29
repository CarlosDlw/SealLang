//! Union active-field facts established by value expressions.
//!
//! A union has no tag, so the checker proves one field active only where the
//! program itself constructed that field. A literal, a block, a conditional
//! whose branches agree, or a copy of a local with a known fact all establish
//! facts. Calls, returns, and exclusive borrows do not: their result is opaque,
//! so the union stays unknown and later accesses need `unsafe`.
//!
//! Facts are captured *before* the right-hand side is checked, because checking
//! it may move the source they describe, and applied after the destination is
//! assigned.

use seal_def::DefId;
use seal_hir::{ExprKind, HirExprId, Res};
use seal_ty::PathElem;

use super::Checker;
use super::flow::Flow;
use crate::results::{PlaceProjection, ResolvedPlace};

/// Active union facts produced by one expression, relative to its own root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ActiveFacts {
    /// `(path, field)` pairs, ordered parent-first.
    pairs: Vec<(Vec<PathElem>, DefId)>,
}

impl ActiveFacts {
    /// Appends the facts of `other` under `prefix`.
    fn extend_under(&mut self, prefix: PathElem, other: Self) {
        for (mut path, field) in other.pairs {
            path.insert(0, prefix);
            self.pairs.push((path, field));
        }
    }
}

impl Checker<'_> {
    /// Captures the union facts that `expr` establishes under `flow`.
    pub(super) fn active_facts(&self, expr: HirExprId, flow: &Flow) -> ActiveFacts {
        let mut facts = ActiveFacts::default();
        match &self.body().expr(expr).kind {
            ExprKind::Path {
                res: Res::Local(local),
                ..
            } => {
                facts.pairs = flow.union_facts(*local, &[]);
            }
            ExprKind::Struct {
                adt: definition,
                fields,
                ..
            } => {
                let Some(adt) = self.hir.adt(*definition) else {
                    return facts;
                };
                if self.hir.ty_ctxt().adt(adt).is_union() {
                    if let Some((field, value)) = fields.first() {
                        facts.pairs.push((Vec::new(), *field));
                        let nested = self.active_facts(*value, flow);
                        facts.extend_under(PathElem::UnionField(*field), nested);
                    }
                } else {
                    for (field, value) in fields {
                        let nested = self.active_facts(*value, flow);
                        facts.extend_under(PathElem::Field(*field), nested);
                    }
                }
            }
            ExprKind::Variant { fields, .. } => {
                for (field, value) in fields {
                    let nested = self.active_facts(*value, flow);
                    facts.extend_under(PathElem::Field(*field), nested);
                }
            }
            ExprKind::Tuple { elements } => {
                for (index, element) in elements.iter().enumerate() {
                    let index = u32::try_from(index).expect("tuple arity fits in u32");
                    let nested = self.active_facts(*element, flow);
                    facts.extend_under(PathElem::TupleField(index), nested);
                }
            }
            ExprKind::Array { elements } => {
                for (index, element) in elements.iter().enumerate() {
                    let index = u64::try_from(index).expect("array length fits in u64");
                    let nested = self.active_facts(*element, flow);
                    facts.extend_under(PathElem::Index(index), nested);
                }
            }
            ExprKind::Block(block) => {
                if let Some(tail) = self.body().block(*block).tail {
                    facts = self.active_facts(tail, flow);
                }
            }
            ExprKind::Unsafe { block } => {
                if let Some(tail) = self.body().block(*block).tail {
                    facts = self.active_facts(tail, flow);
                }
            }
            ExprKind::If {
                then_branch,
                else_branch: Some(else_branch),
                ..
            } => {
                let then_facts = self.active_facts_block_tail(*then_branch, flow);
                let else_facts = self.active_facts_block_tail(*else_branch, flow);
                if then_facts == else_facts {
                    facts = then_facts;
                }
            }
            ExprKind::Match { arms, .. } => {
                let mut agreed: Option<ActiveFacts> = None;
                for arm in arms {
                    let arm_facts = self.active_facts(arm.body, flow);
                    match &agreed {
                        None => agreed = Some(arm_facts),
                        Some(existing) if *existing == arm_facts => {}
                        Some(_) => return ActiveFacts::default(),
                    }
                }
                if let Some(agreed) = agreed {
                    facts = agreed;
                }
            }
            // A fact travels with the value through an identity `unsafe`
            // wrapper only; every other expression produces an opaque union.
            _ => {}
        }
        facts
    }

    fn active_facts_block_tail(&self, block: seal_hir::HirBlockId, flow: &Flow) -> ActiveFacts {
        match self.body().block(block).tail {
            Some(tail) => self.active_facts(tail, flow),
            None => ActiveFacts::default(),
        }
    }

    /// Records `facts` for the value assigned to `root` at `base`.
    ///
    /// Parent-first order is required: writing a union clears its descendants,
    /// so a nested fact must be recorded after the fact that contains it.
    pub(super) fn apply_active_facts(
        &self,
        flow: &mut Flow,
        root: DefId,
        base: &[PathElem],
        facts: ActiveFacts,
    ) {
        let mut pairs = facts.pairs;
        pairs.sort_by_key(|(path, _)| path.len());
        for (path, field) in pairs {
            let mut full = base.to_vec();
            full.extend(path);
            flow.assign_union(root, &full, field);
        }
    }

    /// Copies the union facts proven under `source` to the local that binds it.
    ///
    /// A pattern binding introduces a new local that holds the value of the
    /// matched place, so a field proven active in the place is proven active in
    /// the binding too. A place reached through a reference says nothing about
    /// this frame, and stays unknown.
    pub(super) fn bind_active_facts(
        &self,
        flow: &mut Flow,
        source: &ResolvedPlace,
        destination: DefId,
    ) {
        if !source.root.is_local() || source.contains_deref() {
            return;
        }
        let pairs = flow.union_facts(source.root.def(), &source.path());
        if pairs.is_empty() {
            return;
        }
        self.apply_active_facts(flow, destination, &[], ActiveFacts { pairs });
    }

    /// Returns the union prefix of the last union field in `place`.
    ///
    /// The active fact belongs to the union whose field is being read, which is
    /// the innermost union of the path, so its prefix stops just before the
    /// last `UnionField`.
    pub(super) fn innermost_union(place: &ResolvedPlace) -> Option<(usize, DefId)> {
        place.projections.iter().enumerate().rev().find_map(
            |(index, projection)| match projection {
                PlaceProjection::UnionField(field) => Some((index, *field)),
                _ => None,
            },
        )
    }
}

//! The scope stack used during lowering.
//!
//! Each rib is one scope. Lookup walks from the innermost rib outwards, so the
//! closest declaration wins and shadowing needs no special case.
//!
//! Contexts name *sets* of scopes, not one scope. A reference resolves against
//! every binding whose set is a subset of the reference's own set; when several
//! match, the innermost rib decides, and inside one rib the most specific set
//! wins. Two candidates whose sets are incomparable are a real ambiguity: neither
//! is a better match, and the caller reports `E2341` instead of choosing by hash
//! order. The empty set is the root context, and only a root reference can see a
//! root binding, which is what stops a generated name from capturing the
//! caller's local.

use seal_def::DefId;
use seal_expand::Hygiene;
use seal_hash::FxHashMap;
use seal_hygiene::ScopeSet;
use seal_symbol::{Symbol, SyntaxContextId};

/// One binding in one rib.
#[derive(Clone, Copy, Debug)]
struct Entry {
    name: Symbol,
    ctx: SyntaxContextId,
    def: DefId,
}

/// One scope: its bindings in insertion order and an index for exact lookups.
///
/// Insertion order is what makes a tie deterministic: the later binding of one
/// name in one rib shadows the earlier one, and a diagnostic never depends on
/// hash order.
#[derive(Clone, Debug, Default)]
struct Rib {
    entries: Vec<Entry>,
    exact: FxHashMap<(Symbol, SyntaxContextId), usize>,
}

/// What one local lookup found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// One binding is the most specific candidate.
    Found(DefId),
    /// Two bindings with incomparable sets both match.
    Ambiguous {
        /// The binding inserted first.
        first: DefId,
        /// The binding inserted later.
        second: DefId,
    },
    /// No binding matches.
    Missing,
}

/// A stack of scopes, innermost last.
#[derive(Clone, Debug, Default)]
pub(crate) struct Scopes {
    ribs: Vec<Rib>,
}

impl Scopes {
    /// Enters a new scope.
    pub(crate) fn push(&mut self) {
        self.ribs.push(Rib::default());
    }

    /// Leaves the innermost scope.
    pub(crate) fn pop(&mut self) {
        self.ribs.pop();
    }

    /// Inserts a definition written in the root context into the innermost
    /// scope, shadowing any previous definition of the same name there.
    pub(crate) fn insert(&mut self, name: Symbol, def: DefId) {
        self.insert_in(name, SyntaxContextId::ROOT, def);
    }

    /// Inserts a definition written in `ctx` into the innermost scope.
    ///
    /// Re-inserting the same name with the same context replaces the earlier
    /// definition, exactly as shadowing in one scope does; a different context
    /// is a different binding and coexists, which is what lets two expansions
    /// declare the same private name.
    pub(crate) fn insert_in(&mut self, name: Symbol, ctx: SyntaxContextId, def: DefId) {
        debug_assert!(!self.ribs.is_empty(), "insertion outside any scope");
        let Some(rib) = self.ribs.last_mut() else {
            return;
        };
        if let Some(&index) = rib.exact.get(&(name, ctx)) {
            rib.entries[index].def = def;
            return;
        }
        rib.exact.insert((name, ctx), rib.entries.len());
        rib.entries.push(Entry { name, ctx, def });
    }

    /// Looks a root-context name up in the innermost scope only, for duplicate
    /// detection.
    pub(crate) fn current(&self, name: Symbol) -> Option<DefId> {
        self.current_in(name, SyntaxContextId::ROOT)
    }

    /// Looks a name written in `ctx` up in the innermost scope only.
    pub(crate) fn current_in(&self, name: Symbol, ctx: SyntaxContextId) -> Option<DefId> {
        let rib = self.ribs.last()?;
        let index = rib.exact.get(&(name, ctx))?;
        Some(rib.entries[*index].def)
    }

    /// Looks a root-context name up from the innermost scope outwards.
    pub(crate) fn lookup(&self, name: Symbol) -> Option<DefId> {
        self.ribs.iter().rev().find_map(|rib| {
            rib.exact
                .get(&(name, SyntaxContextId::ROOT))
                .map(|index| rib.entries[*index].def)
        })
    }

    /// Looks `name` up for a reference written in `ctx`.
    ///
    /// A root reference sees only root bindings. Any other reference resolves
    /// against the sets in `sets`: every binding whose set is a subset of the
    /// reference's set is a candidate, and the rib and set rules in this
    /// module's documentation select among them.
    pub(crate) fn lookup_in(
        &self,
        name: Symbol,
        ctx: SyntaxContextId,
        hygiene: &Hygiene,
    ) -> Lookup {
        if ctx == SyntaxContextId::ROOT {
            return self.lookup(name).map_or(Lookup::Missing, Lookup::Found);
        }
        let sets = hygiene.sets();
        let Some(reference_id) = hygiene.set_context(ctx) else {
            debug_assert!(false, "a reference carries a context with no scope set");
            return Lookup::Missing;
        };
        let Ok(reference) = sets.scopes_of(reference_id) else {
            debug_assert!(false, "a reference carries a context from another session");
            return Lookup::Missing;
        };
        for rib in self.ribs.iter().rev() {
            let mut candidates: Vec<(&Entry, &ScopeSet)> = Vec::new();
            for entry in &rib.entries {
                if entry.name != name || entry.ctx == SyntaxContextId::ROOT {
                    continue;
                }
                let Some(set_id) = hygiene.set_context(entry.ctx) else {
                    continue;
                };
                let Ok(set) = sets.scopes_of(set_id) else {
                    continue;
                };
                if set.is_subset(reference) {
                    candidates.push((entry, set));
                }
            }
            if candidates.is_empty() {
                continue;
            }
            let kept = maximal(&candidates);
            match kept.len() {
                0 => continue,
                1 => return Lookup::Found(candidates[kept[0]].0.def),
                _ => {
                    let first = candidates[kept[0]].0;
                    let second = candidates[kept[1]].0;
                    if first.def == second.def {
                        return Lookup::Found(first.def);
                    }
                    return Lookup::Ambiguous {
                        first: first.def,
                        second: second.def,
                    };
                }
            }
        }
        Lookup::Missing
    }
}

/// Returns the indices of the candidates no other candidate is more specific
/// than.
fn maximal(candidates: &[(&Entry, &ScopeSet)]) -> Vec<usize> {
    let sets: Vec<&ScopeSet> = candidates.iter().map(|(_, set)| *set).collect();
    maximal_indices(&sets)
}

/// Returns the indices of the sets no other set is a proper superset of.
///
/// A set dominates another when it carries every scope the other does plus at
/// least one, so it is strictly closer to the reference. Equal sets cannot reach
/// here as different bindings — the interner gives one set one context, and one
/// rib holds one binding per context.
pub(crate) fn maximal_indices(sets: &[&ScopeSet]) -> Vec<usize> {
    let mut kept = Vec::new();
    for (index, set) in sets.iter().enumerate() {
        let dominated = sets.iter().enumerate().any(|(other, other_set)| {
            other != index && other_set.len() > set.len() && set.is_subset(other_set)
        });
        if !dominated {
            kept.push(index);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use seal_def::{DefData, DefKind, Definitions};
    use seal_expand::{DefSite, Hygiene};
    use seal_span::Span;
    use seal_symbol::{Interner, SyntaxContextId};

    use super::{Lookup, Scopes};

    fn define(definitions: &mut Definitions, name: seal_symbol::Symbol) -> seal_def::DefId {
        definitions.push(DefData::new(
            DefKind::Binding,
            name,
            Span::default(),
            Span::default(),
            None,
            false,
        ))
    }

    #[test]
    fn inner_scopes_shadow_outer_ones() {
        let interner = Interner::new();
        let name = interner.intern("x");
        let mut definitions = Definitions::new();
        let outer = define(&mut definitions, name);
        let inner = define(&mut definitions, name);

        let mut scopes = Scopes::default();
        scopes.push();
        scopes.insert(name, outer);
        scopes.push();
        scopes.insert(name, inner);

        assert_eq!(scopes.lookup(name), Some(inner));
        assert_eq!(scopes.current(name), Some(inner));

        scopes.pop();
        assert_eq!(scopes.lookup(name), Some(outer));
        scopes.pop();
        assert_eq!(scopes.lookup(name), None);
    }

    #[test]
    fn same_scope_insertion_replaces_the_definition() {
        let interner = Interner::new();
        let name = interner.intern("shadowed");
        let mut definitions = Definitions::new();
        let first = define(&mut definitions, name);
        let second = define(&mut definitions, name);

        let mut scopes = Scopes::default();
        scopes.push();
        scopes.insert(name, first);
        scopes.insert(name, second);

        assert_eq!(scopes.current(name), Some(second));
        scopes.pop();
    }

    /// Builds a hygiene table with one definition site and two fresh contexts
    /// over it, returning the table and the two contexts.
    fn two_fresh_contexts() -> (Hygiene, SyntaxContextId, SyntaxContextId) {
        let mut hygiene = Hygiene::new();
        let site = hygiene.intern_site(DefSite {
            module: 1,
            ..DefSite::default()
        });
        let definition = hygiene.definition_context(site);
        let left = hygiene
            .fresh_over(definition)
            .expect("the definition context is live");
        let right = hygiene
            .fresh_over(definition)
            .expect("the definition context is live");
        (hygiene, left, right)
    }

    #[test]
    fn a_wider_binding_shadows_a_narrower_one() {
        let interner = Interner::new();
        let name = interner.intern("x");
        let mut definitions = Definitions::new();
        let narrow = define(&mut definitions, name);
        let wide = define(&mut definitions, name);
        let (mut hygiene, left, right) = two_fresh_contexts();
        let joined = hygiene
            .join_contexts(left, right)
            .expect("one definition-site family");

        let mut scopes = Scopes::default();
        scopes.push();
        scopes.insert_in(name, left, narrow);
        scopes.insert_in(name, joined, wide);

        assert_eq!(
            scopes.lookup_in(name, joined, &hygiene),
            Lookup::Found(wide)
        );
        assert_eq!(
            scopes.lookup_in(name, left, &hygiene),
            Lookup::Found(narrow)
        );
    }

    #[test]
    fn incomparable_bindings_are_ambiguous() {
        let interner = Interner::new();
        let name = interner.intern("x");
        let mut definitions = Definitions::new();
        let first = define(&mut definitions, name);
        let second = define(&mut definitions, name);
        let (mut hygiene, left, right) = two_fresh_contexts();
        let joined = hygiene
            .join_contexts(left, right)
            .expect("one definition-site family");

        let mut scopes = Scopes::default();
        scopes.push();
        scopes.insert_in(name, left, first);
        scopes.insert_in(name, right, second);

        assert_eq!(
            scopes.lookup_in(name, joined, &hygiene),
            Lookup::Ambiguous { first, second }
        );
        assert_eq!(scopes.lookup_in(name, left, &hygiene), Lookup::Found(first));
        assert_eq!(
            scopes.lookup_in(name, right, &hygiene),
            Lookup::Found(second)
        );
    }

    #[test]
    fn a_root_reference_does_not_see_a_generated_binding() {
        let interner = Interner::new();
        let name = interner.intern("x");
        let mut definitions = Definitions::new();
        let generated = define(&mut definitions, name);
        let mut hygiene = Hygiene::new();
        let site = hygiene.intern_site(DefSite {
            module: 1,
            ..DefSite::default()
        });
        let ctx = hygiene.definition_context(site);

        let mut scopes = Scopes::default();
        scopes.push();
        scopes.insert_in(name, ctx, generated);

        assert_eq!(scopes.lookup(name), None);
        assert_eq!(
            scopes.lookup_in(name, ctx, &hygiene),
            Lookup::Found(generated)
        );
        assert_eq!(
            scopes.lookup_in(name, SyntaxContextId::ROOT, &hygiene),
            Lookup::Missing
        );
    }
}

//! The declarations one module owns, grouped by namespace.
//!
//! A module scope holds the names whose declaration token lives in the module
//! itself. Imports, globs, re-exports, the prelude, and names an expansion
//! emitted are kept in their own tables, so a consumer resolves a path by
//! composing this scope with the module's exports, the file's imports, and the
//! package prelude. Keeping the declarations alone in one value is what lets an
//! editor cache and compare one module's scope without reading its imports.
//!
//! Equality is semantic: two scopes are equal when they bind the same name to
//! the same definition in every namespace, regardless of the order they were
//! built in.

use seal_def::DefId;
use seal_hash::FxHashMap;
use seal_symbol::Symbol;

use crate::module::Namespace;

/// The declarations of one module, one table per namespace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleScope {
    values: FxHashMap<Symbol, DefId>,
    types: FxHashMap<Symbol, DefId>,
    traits: FxHashMap<Symbol, DefId>,
    macros: FxHashMap<Symbol, DefId>,
}

impl ModuleScope {
    /// Returns the definition `name` names in `namespace`, when this module
    /// declares it.
    ///
    /// The answer ignores imports, re-exports, and the prelude: a name this
    /// module does not declare is not part of its scope.
    pub fn get(&self, namespace: Namespace, name: Symbol) -> Option<DefId> {
        self.table(namespace).get(&name).copied()
    }

    /// Returns whether this module declares `name` in `namespace`.
    pub fn contains(&self, namespace: Namespace, name: Symbol) -> bool {
        self.table(namespace).contains_key(&name)
    }

    /// Returns every declaration of `namespace` as `(name, definition)`.
    pub fn names(&self, namespace: Namespace) -> impl Iterator<Item = (Symbol, DefId)> + '_ {
        self.table(namespace)
            .iter()
            .map(|(name, definition)| (*name, *definition))
    }

    /// Returns the number of declarations across every namespace.
    pub fn len(&self) -> usize {
        self.values.len() + self.types.len() + self.traits.len() + self.macros.len()
    }

    /// Returns whether the module declares nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Records one declaration.
    ///
    /// A repeated name replaces the previous definition; the duplicate has
    /// already been reported by the caller, and the later declaration is the
    /// one the module keeps.
    pub(crate) fn insert(&mut self, namespace: Namespace, name: Symbol, definition: DefId) {
        self.table_mut(namespace).insert(name, definition);
    }

    fn table(&self, namespace: Namespace) -> &FxHashMap<Symbol, DefId> {
        match namespace {
            Namespace::Value => &self.values,
            Namespace::Type => &self.types,
            Namespace::Trait => &self.traits,
            Namespace::Macro => &self.macros,
        }
    }

    fn table_mut(&mut self, namespace: Namespace) -> &mut FxHashMap<Symbol, DefId> {
        match namespace {
            Namespace::Value => &mut self.values,
            Namespace::Type => &mut self.types,
            Namespace::Trait => &mut self.traits,
            Namespace::Macro => &mut self.macros,
        }
    }
}

#[cfg(test)]
mod tests {
    use seal_def::DefId;
    use seal_index::Idx;
    use seal_symbol::Interner;

    use super::ModuleScope;
    use crate::module::Namespace;

    fn names() -> Interner {
        Interner::default()
    }

    #[test]
    fn a_scope_answers_per_namespace() {
        let interner = names();
        let value = interner.intern("value");
        let mut scope = ModuleScope::default();
        scope.insert(Namespace::Value, value, DefId::from_usize(1));
        assert_eq!(
            scope.get(Namespace::Value, value),
            Some(DefId::from_usize(1))
        );
        assert_eq!(scope.get(Namespace::Type, value), None);
        assert!(scope.contains(Namespace::Value, value));
        assert!(!scope.is_empty());
        assert_eq!(scope.len(), 1);
    }

    #[test]
    fn scopes_compare_by_binding() {
        let interner = names();
        let name = interner.intern("item");
        let mut first = ModuleScope::default();
        let mut second = ModuleScope::default();
        first.insert(Namespace::Type, name, DefId::from_usize(3));
        second.insert(Namespace::Type, name, DefId::from_usize(3));
        assert_eq!(first, second);
        second.insert(Namespace::Type, name, DefId::from_usize(4));
        assert_ne!(first, second);
    }

    #[test]
    fn names_reports_every_declaration_of_one_namespace() {
        let interner = names();
        let first = interner.intern("first");
        let second = interner.intern("second");
        let mut scope = ModuleScope::default();
        scope.insert(Namespace::Value, first, DefId::from_usize(0));
        scope.insert(Namespace::Value, second, DefId::from_usize(1));
        scope.insert(Namespace::Trait, second, DefId::from_usize(2));
        let mut values: Vec<DefId> = scope.names(Namespace::Value).map(|(_, def)| def).collect();
        values.sort_unstable();
        assert_eq!(values, vec![DefId::from_usize(0), DefId::from_usize(1)]);
        assert_eq!(scope.names(Namespace::Trait).count(), 1);
    }
}

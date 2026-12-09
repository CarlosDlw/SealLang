//! Position-free identities for the declarations a module owns.
//!
//! A compiler `DefId` is a dense arena index: inserting one item renumbers
//! every later definition, so a `DefId` cannot be the key of a cached value.
//! The analysis instead keys a declaration by its file, kind, name, and the
//! ordinal among declarations of the same kind and name in that file. That key
//! survives a body edit, a comment edit, and the insertion of an unrelated item,
//! which is what lets the header values backdate.
//!
//! A declaration holds no span. Spans belong to the text of one revision; a
//! value that kept them would change when an edit moved the declaration, even
//! though its meaning did not. Features that need a range read it from the
//! parse of the revision they serve.

use std::collections::HashMap;

use seal_ast::MacroKind;
use seal_def::{DefKind, Visibility};
use seal_symbol::Symbol;
use seal_vfs::FileId;

pub use seal_hir::Namespace;

/// The stable identity of one top-level declaration inside one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemKey {
    /// The file that declares the item.
    pub file: FileId,
    /// What the item declares.
    pub kind: DefKind,
    /// The declared name.
    pub name: Symbol,
    /// The position among same-named declarations of the same kind in `file`.
    ///
    /// A duplicate spelling produces two keys; an unrelated insertion moves
    /// neither. A rename produces a different key, which is the intended
    /// invalidation.
    pub ordinal: u32,
}

/// What kind of member a declaration introduces inside another declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MemberKind {
    /// A named struct, union, or variant field.
    Field,
    /// An enum variant.
    Variant,
    /// A method signature declared by a trait.
    TraitMethod,
    /// An associated type declared by a trait or implementation.
    AssocType,
    /// An associated constant declared by a trait or implementation.
    AssocConst,
    /// A function declared inside an implementation block.
    ImplMethod,
}

impl MemberKind {
    /// Returns a human-readable description for hover and diagnostics.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Field => "field",
            Self::Variant => "variant",
            Self::TraitMethod => "trait method",
            Self::AssocType => "associated type",
            Self::AssocConst => "associated constant",
            Self::ImplMethod => "method",
        }
    }
}

/// The kind of declaration a [`DeclKey`] names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeclKind {
    /// A module-level declaration.
    Item(DefKind),
    /// A declaration nested inside another declaration.
    Member(MemberKind),
}

impl DeclKind {
    /// Returns a human-readable description for hover and diagnostics.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Item(kind) => kind.description(),
            Self::Member(kind) => kind.description(),
        }
    }
}

/// The stable identity of one declaration inside one file.
///
/// Unlike [`ItemKey`], this key also names members: fields, variants, trait
/// methods, associated types, and implementation methods. The ordinal is
/// counted among declarations of the same kind and name in source order, so an
/// unrelated insertion moves no key. A member key does not encode its owner;
/// the file is part of the identity and a name is unique enough to locate the
/// declaration for hover. A later semantic snapshot can add the owner without
/// invalidating this key because the ordinal remains the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeclKey {
    /// The file that declares the item or member.
    pub file: FileId,
    /// What the declaration introduces.
    pub kind: DeclKind,
    /// The declared name.
    pub name: Symbol,
    /// The position among same-named declarations of the same kind in `file`.
    pub ordinal: u32,
}

impl DeclKey {
    /// Returns the key of a module-level declaration.
    pub const fn from_item(key: ItemKey) -> Self {
        Self {
            file: key.file,
            kind: DeclKind::Item(key.kind),
            name: key.name,
            ordinal: key.ordinal,
        }
    }

    /// Returns the module-level key this declaration names.
    ///
    /// `None` for a nested declaration, which no supermacro can be.
    pub const fn item_key(self) -> Option<ItemKey> {
        match self.kind {
            DeclKind::Item(kind) => Some(ItemKey {
                file: self.file,
                kind,
                name: self.name,
                ordinal: self.ordinal,
            }),
            DeclKind::Member(_) => None,
        }
    }

    /// Returns the key of a nested declaration.
    pub const fn member(file: FileId, kind: MemberKind, name: Symbol, ordinal: u32) -> Self {
        Self {
            file,
            kind: DeclKind::Member(kind),
            name,
            ordinal,
        }
    }
}

/// One declaration a module owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// The stable identity of the declaration.
    pub key: ItemKey,
    /// What the declaration introduces.
    pub kind: DefKind,
    /// Whether the declaration is private, internal, or public.
    pub visibility: Visibility,
    /// The output position a declarative macro promises, when it is one.
    pub macro_kind: Option<MacroKind>,
}

/// The declarations of one module, one table per namespace.
///
/// The scope holds only the names declared in the module itself: imports,
/// re-exports, the prelude, and names an expansion emitted live in their own
/// tables. Equality is semantic (same name, namespace, key, kind, and
/// visibility regardless of insertion order), and iteration is deterministic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleScope {
    declarations: HashMap<(Namespace, Symbol), Declaration>,
}

impl ModuleScope {
    /// Returns the declaration `name` names in `namespace`, when the module
    /// declares it.
    pub fn get(&self, namespace: Namespace, name: Symbol) -> Option<&Declaration> {
        self.declarations.get(&(namespace, name))
    }

    /// Returns whether the module declares `name` in `namespace`.
    pub fn contains(&self, namespace: Namespace, name: Symbol) -> bool {
        self.declarations.contains_key(&(namespace, name))
    }

    /// Returns the number of declarations across every namespace.
    pub fn len(&self) -> usize {
        self.declarations.len()
    }

    /// Returns whether the module declares nothing.
    pub fn is_empty(&self) -> bool {
        self.declarations.is_empty()
    }

    /// Returns every declaration in a deterministic order.
    ///
    /// The order is namespace first (values, types, traits, macros), then name,
    /// then the item key. Two scopes with the same declarations iterate the same
    /// way even if they were built from different revisions.
    pub fn declarations(&self) -> Vec<(Namespace, Symbol, &Declaration)> {
        let mut entries: Vec<(Namespace, Symbol, &Declaration)> = self
            .declarations
            .iter()
            .map(|((namespace, name), declaration)| (*namespace, *name, declaration))
            .collect();
        entries.sort_by(|left, right| {
            namespace_rank(left.0)
                .cmp(&namespace_rank(right.0))
                .then_with(|| left.1.cmp(&right.1))
                .then_with(|| left.2.key.ordinal.cmp(&right.2.key.ordinal))
        });
        entries
    }

    /// Returns every declaration of `namespace` in name order.
    pub fn names(&self, namespace: Namespace) -> Vec<(Symbol, &Declaration)> {
        let mut entries: Vec<(Symbol, &Declaration)> = self
            .declarations
            .iter()
            .filter(|((entry_namespace, _), _)| *entry_namespace == namespace)
            .map(|((_, name), declaration)| (*name, declaration))
            .collect();
        entries.sort_by_key(|(name, declaration)| (*name, declaration.key.ordinal));
        entries
    }

    /// Records one declaration.
    ///
    /// A repeated name replaces the previous declaration. The compiler reports
    /// the duplicate, and the later declaration is the one the module keeps;
    /// mirroring that here keeps the scope equal to the compiler's.
    pub(crate) fn insert(&mut self, namespace: Namespace, name: Symbol, declaration: Declaration) {
        self.declarations.insert((namespace, name), declaration);
    }
}

/// Returns the ordering rank of a namespace.
pub(crate) const fn namespace_rank(namespace: Namespace) -> u8 {
    match namespace {
        Namespace::Value => 0,
        Namespace::Type => 1,
        Namespace::Trait => 2,
        Namespace::Macro => 3,
    }
}

#[cfg(test)]
mod tests {
    use seal_def::{DefKind, Visibility};
    use seal_symbol::Interner;
    use seal_vfs::FileId;

    use super::{Declaration, ItemKey, ModuleScope, Namespace};

    fn file() -> FileId {
        let mut batch = seal_vfs::ChangeBatch::new();
        let path = seal_vfs::VfsPath::parse("/ws/scope.sl").expect("path parses");
        batch.push(seal_vfs::Change::SetFile {
            path,
            state: seal_vfs::FileState::Absent,
        });
        seal_vfs::Vfs::new()
            .apply(&batch)
            .changed
            .into_iter()
            .next()
            .expect("one file")
            .id
    }

    fn declaration(name: seal_symbol::Symbol, ordinal: u32) -> Declaration {
        Declaration {
            key: ItemKey {
                file: file(),
                kind: DefKind::Function,
                name,
                ordinal,
            },
            kind: DefKind::Function,
            visibility: Visibility::Private,
            macro_kind: None,
        }
    }

    #[test]
    fn a_scope_answers_per_namespace() {
        let interner = Interner::default();
        let value = interner.intern("value");
        let mut scope = ModuleScope::default();
        scope.insert(Namespace::Value, value, declaration(value, 0));
        assert!(scope.get(Namespace::Value, value).is_some());
        assert!(scope.get(Namespace::Type, value).is_none());
        assert!(scope.contains(Namespace::Value, value));
        assert!(!scope.contains(Namespace::Type, value));
        assert_eq!(scope.len(), 1);
        assert!(!scope.is_empty());
    }

    #[test]
    fn scopes_compare_by_declaration() {
        let interner = Interner::default();
        let name = interner.intern("item");
        let mut first = ModuleScope::default();
        let mut second = ModuleScope::default();
        first.insert(Namespace::Type, name, declaration(name, 0));
        second.insert(Namespace::Type, name, declaration(name, 0));
        assert_eq!(first, second);
        second.insert(Namespace::Type, name, declaration(name, 1));
        assert_ne!(first, second);
    }

    #[test]
    fn iteration_is_deterministic() {
        let interner = Interner::default();
        let first = interner.intern("first");
        let second = interner.intern("second");
        let mut scope = ModuleScope::default();
        scope.insert(Namespace::Trait, second, declaration(second, 0));
        scope.insert(Namespace::Type, first, declaration(first, 0));
        scope.insert(Namespace::Value, second, declaration(second, 0));
        let names: Vec<(Namespace, &str)> = scope
            .declarations()
            .into_iter()
            .map(|(namespace, name, _)| (namespace, interner.resolve(name)))
            .collect();
        assert_eq!(
            names,
            vec![
                (Namespace::Value, "second"),
                (Namespace::Type, "first"),
                (Namespace::Trait, "second")
            ]
        );
        assert_eq!(scope.names(Namespace::Value).len(), 1);
    }
}

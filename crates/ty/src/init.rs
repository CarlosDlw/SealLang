//! Definite initialization over move paths.
//!
//! A move path is a storage root plus the fields traversed from it. Type
//! checking and borrow checking both need the same lattice, so it lives here,
//! generic over the root handle: type checking uses a `DefId`, borrow checking
//! uses a MIR local.
//!
//! Fields are tracked with the nearest-entry rule: the state of a path is the
//! state of the longest recorded prefix. Assigning a path records
//! `Initialized`; moving it records `Moved`; recording a path drops descendant
//! entries because the parent now covers them. A whole read requires every
//! descendant field to be initialized and none to be moved, which is why the
//! lattice needs the field types.

use std::hash::Hash;
use std::sync::Arc;

use seal_def::DefId;
use seal_hash::{FxHashMap, FxHashSet};

use crate::id::{AdtId, TyId};
use crate::kind::TyKind;

/// One step of a move path inside a local.
///
/// Fields are selected by definition, tuple elements by their position, and
/// array elements by their constant index. A dynamic index cannot name one
/// element at compile time, so callers use the parent array path instead; the
/// state of the whole array then covers the access conservatively.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathElem {
    /// A named struct or union field.
    Field(DefId),
    /// A union field, which also selects the union's active member.
    UnionField(DefId),
    /// A tuple element, named by its zero-based position.
    TupleField(u32),
    /// A constant array index.
    Index(u64),
}

/// The initialization state of one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InitState {
    /// No path from the root to this place is initialized.
    Uninitialized,
    /// Some, but not all, fields are initialized.
    PartiallyInitialized,
    /// The whole place is initialized.
    Initialized,
    /// The place is initialized, but one or more fields were moved out.
    PartiallyMoved,
    /// The place itself was moved out.
    Moved,
    /// The field exists, but another field of the same union is active.
    Inactive,
    /// The union is initialized, but its active field is not proven.
    UnionUnknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Initialized,
    Moved,
    UnionActive(DefId),
    UnionUnknown,
}

/// The initialization entries recorded for one root.
type PathMap = FxHashMap<Box<[PathElem]>, Entry>;

/// All roots of one snapshot, each path map shared with other snapshots.
type RootMap<K> = FxHashMap<K, Arc<PathMap>>;

/// Definite-initialization facts for a set of move paths.
///
/// The dataflow passes snapshot the state before every statement. Sharing each
/// map behind an `Arc` makes a snapshot a reference-count bump instead of a
/// deep copy of every root and path; a mutation clones only the map it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitPaths<K: Copy + Eq + Hash> {
    entries: Arc<RootMap<K>>,
}

impl<K: Copy + Eq + Hash> Default for InitPaths<K> {
    fn default() -> Self {
        Self {
            entries: Arc::new(FxHashMap::default()),
        }
    }
}

impl<K: Copy + Eq + Hash> InitPaths<K> {
    /// Creates an empty set of facts: every path is uninitialized.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the paths recorded for `root`, if any.
    fn paths(&self, root: K) -> Option<&PathMap> {
        self.entries.get(&root).map(Arc::as_ref)
    }

    /// Returns the paths recorded for `root`, creating them if needed, and
    /// copies them only when another snapshot still shares them.
    fn paths_mut(&mut self, root: K) -> &mut PathMap {
        let entries = Arc::make_mut(&mut self.entries);
        let paths = entries
            .entry(root)
            .or_insert_with(|| Arc::new(FxHashMap::default()));
        Arc::make_mut(paths)
    }

    /// Drops the paths of `root`; the outer map is copied only when shared.
    fn remove_root(&mut self, root: K) {
        if self.entries.contains_key(&root) {
            Arc::make_mut(&mut self.entries).remove(&root);
        }
    }

    /// Records that `root` plus `path` is initialized, covering descendants.
    pub fn assign(&mut self, root: K, path: &[PathElem]) {
        if let Some(PathElem::UnionField(field)) = path.last() {
            self.assign_union(root, &path[..path.len() - 1], *field);
            return;
        }
        self.set(root, path, Entry::Initialized);
    }

    /// Records that the union at `union_path` has `field` active.
    pub fn assign_union(&mut self, root: K, union_path: &[PathElem], field: DefId) {
        self.set(root, union_path, Entry::UnionActive(field));
    }

    /// Records that the union at `union_path` is initialized but has no proven
    /// active field.
    pub fn assign_union_unknown(&mut self, root: K, union_path: &[PathElem]) {
        self.set(root, union_path, Entry::UnionUnknown);
    }

    /// Records that `root` plus `path` was moved out.
    ///
    /// Moving any field of a union moves the whole union: all fields share one
    /// storage region.
    pub fn move_out(&mut self, root: K, path: &[PathElem]) {
        let effective = path
            .iter()
            .rposition(|element| matches!(element, PathElem::UnionField(_)))
            .map_or(path, |index| &path[..index]);
        self.set(root, effective, Entry::Moved);
    }

    /// Copies every recorded fact at or below `source_path` to `destination`.
    pub fn copy_subtree(
        &mut self,
        destination: K,
        destination_path: &[PathElem],
        source: K,
        source_path: &[PathElem],
    ) {
        let Some(paths) = self.paths(source) else {
            return;
        };
        let mut copied = Vec::new();
        for (path, entry) in paths {
            if path.len() < source_path.len() || !path.starts_with(source_path) {
                continue;
            }
            let mut target = destination_path.to_vec();
            target.extend_from_slice(&path[source_path.len()..]);
            copied.push((target, *entry));
        }
        copied.sort_by_key(|(path, _)| path.len());
        for (path, entry) in copied {
            self.set(destination, &path, entry);
        }
    }

    /// Records that every union at or below `path` lost its proven active
    /// field.
    ///
    /// An exclusive borrow can replace the active field without a write, so
    /// the field it selected is no longer proven. A path that selects a union
    /// field invalidates the outermost union it belongs to, because all fields
    /// of a union share the same bytes; a path that names an aggregate clears
    /// every union fact stored inside it.
    pub fn invalidate_unions(&mut self, root: K, path: &[PathElem]) {
        if let Some(index) = path
            .iter()
            .position(|element| matches!(element, PathElem::UnionField(_)))
        {
            let union_path = &path[..index];
            if matches!(
                self.nearest(root, union_path),
                Some(Entry::Initialized | Entry::UnionActive(_) | Entry::UnionUnknown)
            ) {
                self.assign_union_unknown(root, union_path);
            }
            return;
        }

        if self.entries.contains_key(&root) {
            let paths = self.paths_mut(root);
            // What is invalidated is the proof of which field is active, not
            // the presence of the value: the union keeps holding its bytes.
            // Every removed activity fact becomes an initialized one, so a
            // later read reports the unknown active field instead of a missing
            // value.
            let mut invalidated = Vec::new();
            paths.retain(|existing, entry| {
                let at_or_below = existing.as_ref() == path
                    || (existing.len() > path.len() && existing.starts_with(path));
                if at_or_below && matches!(entry, Entry::UnionActive(_) | Entry::UnionUnknown) {
                    invalidated.push(existing.clone());
                    false
                } else {
                    true
                }
            });
            for existing in invalidated {
                paths.insert(existing, Entry::Initialized);
            }
            if paths.is_empty() {
                self.remove_root(root);
            }
        }
    }

    /// Drops every recorded fact at or below `path`.
    pub fn clear(&mut self, root: K, path: &[PathElem]) {
        if self.entries.contains_key(&root) {
            let paths = self.paths_mut(root);
            paths.retain(|existing, _| {
                !(existing.as_ref() == path
                    || (existing.len() > path.len() && existing.starts_with(path)))
            });
            if paths.is_empty() {
                self.remove_root(root);
            }
        }
    }

    /// Returns every proven union-active fact at or below `base_path`,
    /// relative to that path.
    ///
    /// Only active-field facts are copied between places. A whole assignment
    /// already records the destination as initialized, so initialization and
    /// move facts would add nothing, and copying a `Moved` fact would wrongly
    /// claim that the destination was consumed.
    pub fn union_facts(&self, root: K, base_path: &[PathElem]) -> Vec<(Vec<PathElem>, DefId)> {
        let Some(paths) = self.paths(root) else {
            return Vec::new();
        };
        let mut facts = Vec::new();
        for (path, entry) in paths {
            if let Entry::UnionActive(field) = entry
                && path.len() >= base_path.len()
                && path.starts_with(base_path)
            {
                facts.push((path[base_path.len()..].to_vec(), *field));
            }
        }
        facts.sort_by_key(|(path, _)| path.len());
        facts
    }

    /// Returns every root that carries at least one union activity fact.
    ///
    /// A loop body is checked on a copy of the flow, so the facts it records
    /// never reach the exit. Callers compare the roots of both copies to drop
    /// every fact the loop could have changed.
    pub fn union_roots(&self) -> FxHashSet<K> {
        self.entries
            .iter()
            .filter(|(_, paths)| {
                paths
                    .values()
                    .any(|entry| matches!(entry, Entry::UnionActive(_) | Entry::UnionUnknown))
            })
            .map(|(root, _)| *root)
            .collect()
    }

    /// Returns the proven active field of the union at `union_path`.
    pub fn union_active(&self, root: K, union_path: &[PathElem]) -> Option<DefId> {
        match self.nearest(root, union_path) {
            Some(Entry::UnionActive(field)) => Some(field),
            _ => None,
        }
    }

    fn set(&mut self, root: K, path: &[PathElem], entry: Entry) {
        let paths = self.paths_mut(root);
        paths.retain(|existing, _| !(existing.len() > path.len() && existing.starts_with(path)));
        paths.insert(path.into(), entry);
    }

    /// Returns the state of `root` plus `fields`.
    ///
    /// `root_ty` is the type of the place before any field is applied; it is
    /// needed to know which fields a whole read must cover.
    pub fn state(
        &self,
        root: K,
        path: &[PathElem],
        tcx: &dyn crate::TypeView,
        root_ty: TyId,
    ) -> InitState {
        // A union field is readable only when the union holding it carries a
        // value. The field itself has no separate initialization state, so the
        // union prefix decides the presence of storage and the active fact
        // decides which field that storage holds.
        if let Some(index) = path
            .iter()
            .rposition(|element| matches!(element, PathElem::UnionField(_)))
        {
            return match self.state(root, &path[..index], tcx, root_ty) {
                InitState::Initialized => self
                    .union_field_state(root, path)
                    .unwrap_or(InitState::UnionUnknown),
                InitState::PartiallyMoved => InitState::PartiallyMoved,
                other => other,
            };
        }
        match self.nearest(root, path) {
            Some(Entry::Moved) => InitState::Moved,
            Some(Entry::Initialized) => {
                if self.descendant_moved(root, path) {
                    InitState::PartiallyMoved
                } else {
                    InitState::Initialized
                }
            }
            Some(Entry::UnionActive(field)) => {
                let entry_len = self.nearest_len(root, path).unwrap_or(0);
                match path.get(entry_len) {
                    Some(PathElem::UnionField(selected)) if *selected != field => {
                        InitState::Inactive
                    }
                    _ if self.descendant_moved(root, path) => InitState::PartiallyMoved,
                    _ => InitState::Initialized,
                }
            }
            Some(Entry::UnionUnknown) => InitState::UnionUnknown,
            None => {
                let ty = place_type(tcx, root_ty, path).unwrap_or_else(|| tcx.error_ty());
                if matches!(
                    tcx.kind(ty),
                    TyKind::Adt { .. } | TyKind::Array { .. } | TyKind::Tuple(_)
                ) && self.fully_initialized(root, path, tcx, ty, &mut FxHashSet::default())
                {
                    InitState::Initialized
                } else if self.descendant_moved(root, path) {
                    InitState::PartiallyMoved
                } else if self.has_descendants(root, path) {
                    InitState::PartiallyInitialized
                } else {
                    InitState::Uninitialized
                }
            }
        }
    }

    fn nearest_len(&self, root: K, path: &[PathElem]) -> Option<usize> {
        let paths = self.paths(root)?;
        (0..=path.len())
            .rev()
            .find(|len| paths.contains_key(&path[..*len]))
    }

    /// Returns the state of the last union field in `path` when the union that
    /// holds it is initialized. The active fact lives at the union prefix, not
    /// at the field.
    fn union_field_state(&self, root: K, path: &[PathElem]) -> Option<InitState> {
        let (index, field) = path
            .iter()
            .enumerate()
            .rfind(|(_, element)| matches!(element, PathElem::UnionField(_)))?;
        let PathElem::UnionField(field) = field else {
            return None;
        };
        match self.union_active(root, &path[..index]) {
            Some(active) if active == *field => Some(InitState::Initialized),
            Some(_) => Some(InitState::Inactive),
            None => Some(InitState::UnionUnknown),
        }
    }

    /// Joins another fact set into this one at a control-flow merge.
    ///
    /// A path is definitely initialized only when both inputs initialize it. A
    /// path moved on either side is treated as moved, because the merged point
    /// may observe the moved value.
    pub fn join(&mut self, other: &Self) {
        let mut roots: Vec<K> = Vec::with_capacity(self.entries.len() + other.entries.len());
        for &root in self.entries.keys() {
            roots.push(root);
        }
        for &root in other.entries.keys() {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        let mut entries = std::mem::take(&mut self.entries);
        let map = Arc::make_mut(&mut entries);

        for root in roots {
            let left = map.get(&root).cloned();
            let right = other.entries.get(&root).cloned();
            let mut merged: PathMap = FxHashMap::default();

            match (left.as_deref(), right.as_deref()) {
                (Some(left), Some(right)) => {
                    let paths: FxHashSet<&Box<[PathElem]>> =
                        left.keys().chain(right.keys()).collect();
                    for path in paths {
                        let entry = match (left.get(path), right.get(path)) {
                            (Some(a), Some(b)) if a == b => *a,
                            // A move on either side leaves the merged point able
                            // to observe the moved value.
                            (Some(Entry::Moved), Some(_)) | (Some(_), Some(Entry::Moved)) => {
                                Entry::Moved
                            }
                            // Two different union facts (different active fields,
                            // or active against unknown) agree on nothing.
                            (Some(_), Some(_)) => Entry::UnionUnknown,
                            (Some(Entry::Moved), None) | (None, Some(Entry::Moved)) => Entry::Moved,
                            // Initialized or active on one side only: not definite.
                            (Some(_), None) | (None, Some(_)) => continue,
                            (None, None) => continue,
                        };
                        merged.insert(path.clone(), entry);
                    }
                }
                (Some(left), None) => {
                    for (path, entry) in left {
                        if *entry == Entry::Moved {
                            merged.insert(path.clone(), Entry::Moved);
                        }
                    }
                }
                (None, Some(right)) => {
                    for (path, entry) in right {
                        if *entry == Entry::Moved {
                            merged.insert(path.clone(), Entry::Moved);
                        }
                    }
                }
                (None, None) => {}
            }

            if merged.is_empty() {
                map.remove(&root);
            } else {
                map.insert(root, Arc::new(merged));
            }
        }
        self.entries = entries;
    }

    fn nearest(&self, root: K, path: &[PathElem]) -> Option<Entry> {
        let paths = self.paths(root)?;
        for len in (0..=path.len()).rev() {
            if let Some(entry) = paths.get(&path[..len]) {
                return Some(*entry);
            }
        }
        None
    }

    fn descendant_moved(&self, root: K, path: &[PathElem]) -> bool {
        self.paths(root).is_some_and(|paths| {
            paths.iter().any(|(candidate, entry)| {
                *entry == Entry::Moved
                    && candidate.len() > path.len()
                    && candidate.starts_with(path)
            })
        })
    }

    fn has_descendants(&self, root: K, path: &[PathElem]) -> bool {
        self.paths(root).is_some_and(|paths| {
            paths
                .keys()
                .any(|candidate| candidate.len() > path.len() && candidate.starts_with(path))
        })
    }

    fn fully_initialized(
        &self,
        root: K,
        path: &[PathElem],
        tcx: &dyn crate::TypeView,
        ty: TyId,
        visiting: &mut FxHashSet<(AdtId, crate::SubstsId)>,
    ) -> bool {
        match self.nearest(root, path) {
            Some(Entry::Moved) => return false,
            Some(Entry::Initialized) => return !self.descendant_moved(root, path),
            Some(Entry::UnionActive(_)) | Some(Entry::UnionUnknown) => return true,
            None => {}
        }

        match tcx.kind(ty) {
            TyKind::Adt { adt, args, .. } => {
                let key = (adt, args);
                if !visiting.insert(key) {
                    return false;
                }
                let def = tcx.adt(adt);
                if def.is_union() {
                    visiting.remove(&key);
                    return false;
                }
                if def.fields.is_empty() {
                    visiting.remove(&key);
                    return false;
                }
                let initialized = def.fields.iter().all(|field| {
                    let mut nested = path.to_vec();
                    nested.push(PathElem::Field(field.def));
                    let field_ty = tcx.substitute(field.ty, args);
                    self.fully_initialized(root, &nested, tcx, field_ty, visiting)
                });
                visiting.remove(&key);
                initialized
            }
            TyKind::Array { element, length } => {
                let recorded = self.paths(root).map_or(0, |paths| paths.len());
                // A symbolic length has no finite walk here; only a concrete
                // length can prove every element initialized.
                let Some(length) = tcx.const_to_u64(length) else {
                    return false;
                };
                // Do not walk a huge length: a whole-array assignment was
                // already found by `nearest`, so per-index entries can only
                // cover as many elements as there are recorded paths.
                if length > recorded as u64 {
                    return false;
                }
                (0..length).all(|index| {
                    let mut nested = path.to_vec();
                    nested.push(PathElem::Index(index));
                    self.fully_initialized(root, &nested, tcx, element, visiting)
                })
            }
            TyKind::Tuple(tuple) => {
                tcx.tuple_elements(tuple)
                    .iter()
                    .enumerate()
                    .all(|(index, element)| {
                        let mut nested = path.to_vec();
                        nested.push(PathElem::TupleField(index as u32));
                        self.fully_initialized(root, &nested, tcx, *element, visiting)
                    })
            }
            _ => false,
        }
    }
}

/// Returns the type reached by applying `path` to `root_ty`.
pub fn place_type(tcx: &dyn crate::TypeView, root_ty: TyId, path: &[PathElem]) -> Option<TyId> {
    let mut ty = root_ty;
    for element in path {
        match (tcx.kind(ty), element) {
            (TyKind::Adt { adt, args, regions }, PathElem::Field(field))
            | (TyKind::Adt { adt, args, regions }, PathElem::UnionField(field)) => {
                ty = tcx.field_ty_with_regions(adt, args, regions, *field)?;
            }
            (TyKind::Tuple(tuple), PathElem::TupleField(index)) => {
                ty = tcx.tuple_element(tuple, *index as usize)?;
            }
            (TyKind::Array { element, length }, PathElem::Index(index)) => {
                if let Some(length) = tcx.const_to_u64(length)
                    && *index >= length
                {
                    return None;
                }
                ty = element;
            }
            _ => return None,
        }
    }
    Some(ty)
}

#[cfg(test)]
mod tests {
    use seal_def::DefId;
    use seal_symbol::Interner;

    use super::{InitPaths, InitState, PathElem};
    use crate::{AdtId, FieldDef, IntTy, TyCtxt, TyId};

    fn def(index: u32) -> DefId {
        DefId::from_u32(index).expect("test definitions are small")
    }

    fn point(ctxt: &TyCtxt, interner: &Interner) -> (TyId, AdtId) {
        let name = interner.intern("Point");
        let struct_def = def(0);
        let adt = ctxt.push_adt(struct_def, name, crate::AdtKind::Struct);
        let int = ctxt.int_ty(IntTy::I32);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(1),
                    name: Some(interner.intern("x")),
                    ty: int,
                },
                FieldDef {
                    def: def(2),
                    name: Some(interner.intern("y")),
                    ty: int,
                },
            ],
        );
        (ctxt.adt_ty(adt), adt)
    }

    #[test]
    fn a_whole_assignment_initializes_every_field() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (point, _) = point(&ctxt, &interner);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign(def(9), &[]);
        assert_eq!(
            init.state(def(9), &[], &ctxt, point),
            InitState::Initialized
        );
        assert_eq!(
            init.state(def(9), &[PathElem::Field(def(1))], &ctxt, point),
            InitState::Initialized
        );
    }

    #[test]
    fn fields_initialize_independently() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (point, _) = point(&ctxt, &interner);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign(def(9), &[PathElem::Field(def(1))]);
        assert_eq!(
            init.state(def(9), &[PathElem::Field(def(1))], &ctxt, point),
            InitState::Initialized
        );
        assert_eq!(
            init.state(def(9), &[PathElem::Field(def(2))], &ctxt, point),
            InitState::Uninitialized
        );
        assert_eq!(
            init.state(def(9), &[], &ctxt, point),
            InitState::PartiallyInitialized
        );

        init.assign(def(9), &[PathElem::Field(def(2))]);
        assert_eq!(
            init.state(def(9), &[], &ctxt, point),
            InitState::Initialized
        );
    }

    #[test]
    fn moving_a_field_is_visible_from_the_whole_place() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (point, _) = point(&ctxt, &interner);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign(def(9), &[]);
        init.move_out(def(9), &[PathElem::Field(def(1))]);
        assert_eq!(
            init.state(def(9), &[PathElem::Field(def(1))], &ctxt, point),
            InitState::Moved
        );
        assert_eq!(
            init.state(def(9), &[PathElem::Field(def(2))], &ctxt, point),
            InitState::Initialized
        );
        assert_eq!(
            init.state(def(9), &[], &ctxt, point),
            InitState::PartiallyMoved
        );
    }

    #[test]
    fn join_keeps_only_definite_facts() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (point, _) = point(&ctxt, &interner);

        let mut left: InitPaths<DefId> = InitPaths::new();
        left.assign(def(9), &[]);
        let mut right: InitPaths<DefId> = InitPaths::new();
        left.join(&right);
        assert_eq!(
            left.state(def(9), &[], &ctxt, point),
            InitState::Uninitialized
        );

        right.assign(def(9), &[]);
        let mut merged: InitPaths<DefId> = InitPaths::new();
        merged.assign(def(9), &[]);
        merged.join(&right);
        assert_eq!(
            merged.state(def(9), &[], &ctxt, point),
            InitState::Initialized
        );

        let mut moved: InitPaths<DefId> = InitPaths::new();
        moved.move_out(def(9), &[]);
        merged.join(&moved);
        assert_eq!(merged.state(def(9), &[], &ctxt, point), InitState::Moved);
    }

    #[test]
    fn array_elements_initialize_independently() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let array = ctxt.array_ty(int, 2);
        let mut init: InitPaths<DefId> = InitPaths::new();

        init.assign(def(9), &[PathElem::Index(0)]);
        assert_eq!(
            init.state(def(9), &[PathElem::Index(0)], &ctxt, array),
            InitState::Initialized
        );
        assert_eq!(
            init.state(def(9), &[PathElem::Index(1)], &ctxt, array),
            InitState::Uninitialized
        );
        assert_eq!(
            init.state(def(9), &[], &ctxt, array),
            InitState::PartiallyInitialized
        );

        init.assign(def(9), &[PathElem::Index(1)]);
        assert_eq!(
            init.state(def(9), &[], &ctxt, array),
            InitState::Initialized
        );
    }

    #[test]
    fn moving_an_array_element_leaves_its_sibling_initialized() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let array = ctxt.array_ty(int, 2);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign(def(9), &[]);
        init.move_out(def(9), &[PathElem::Index(0)]);
        assert_eq!(
            init.state(def(9), &[PathElem::Index(0)], &ctxt, array),
            InitState::Moved
        );
        assert_eq!(
            init.state(def(9), &[PathElem::Index(1)], &ctxt, array),
            InitState::Initialized
        );
        assert_eq!(
            init.state(def(9), &[], &ctxt, array),
            InitState::PartiallyMoved
        );
    }

    #[test]
    fn generic_fields_are_instantiated_in_place_types() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let owner = def(0);
        let adt = ctxt.push_adt(owner, interner.intern("Holder"), crate::AdtKind::Struct);
        ctxt.set_generic_count(adt, 1);
        let param = ctxt.push_param(def(10), owner, 0, interner.intern("T"));
        let param_ty = ctxt.param_ty(param);
        let int = ctxt.int_ty(IntTy::I32);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(1),
                    name: Some(interner.intern("value")),
                    ty: param_ty,
                },
                FieldDef {
                    def: def(2),
                    name: Some(interner.intern("marker")),
                    ty: int,
                },
                FieldDef {
                    def: def(3),
                    name: Some(interner.intern("values")),
                    ty: ctxt.array_ty(param_ty, 2),
                },
                FieldDef {
                    def: def(4),
                    name: Some(interner.intern("packed")),
                    ty: ctxt.tuple_ty(&[param_ty, int]),
                },
            ],
        );
        let uint = ctxt.uint_ty(crate::UintTy::U8);
        let holder = ctxt.adt_ty_with(adt, ctxt.substs(&[uint]));

        assert_eq!(
            super::place_type(&ctxt, holder, &[PathElem::Field(def(1))]),
            Some(uint)
        );
        assert_eq!(
            super::place_type(&ctxt, holder, &[PathElem::Field(def(2))]),
            Some(int)
        );
        assert_eq!(
            super::place_type(
                &ctxt,
                holder,
                &[PathElem::Field(def(3)), PathElem::Index(1)]
            ),
            Some(uint)
        );
        assert_eq!(
            super::place_type(
                &ctxt,
                holder,
                &[PathElem::Field(def(4)), PathElem::TupleField(0)]
            ),
            Some(uint)
        );

        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign(def(9), &[]);
        init.move_out(def(9), &[PathElem::Field(def(1))]);
        assert_eq!(
            init.state(def(9), &[PathElem::Field(def(1))], &ctxt, holder),
            InitState::Moved
        );
        assert_eq!(
            init.state(def(9), &[PathElem::Field(def(2))], &ctxt, holder),
            InitState::Initialized
        );
        assert_eq!(
            init.state(def(9), &[], &ctxt, holder),
            InitState::PartiallyMoved
        );
    }

    #[test]
    fn array_paths_type_check_every_index() {
        let ctxt = TyCtxt::new();
        let int = ctxt.int_ty(IntTy::I32);
        let array = ctxt.array_ty(int, 2);
        assert_eq!(
            super::place_type(&ctxt, array, &[PathElem::Index(1)]),
            Some(int)
        );
        assert_eq!(super::place_type(&ctxt, array, &[PathElem::Index(2)]), None);
    }

    /// Builds `union Value { a: i32, b: i32 }` for the active-field tests.
    fn value_union(ctxt: &TyCtxt, interner: &Interner) -> (TyId, AdtId) {
        let adt = ctxt.push_adt(def(0), interner.intern("Value"), crate::AdtKind::Union);
        let int = ctxt.int_ty(IntTy::I32);
        ctxt.fill_adt(
            adt,
            vec![
                FieldDef {
                    def: def(1),
                    name: Some(interner.intern("a")),
                    ty: int,
                },
                FieldDef {
                    def: def(2),
                    name: Some(interner.intern("b")),
                    ty: int,
                },
            ],
        );
        (ctxt.adt_ty(adt), adt)
    }

    #[test]
    fn a_union_construction_records_its_active_field() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign_union(def(9), &[], def(1));

        assert_eq!(
            init.state(def(9), &[], &ctxt, value),
            InitState::Initialized
        );
        assert_eq!(init.union_active(def(9), &[]), Some(def(1)));
        assert_eq!(
            init.state(def(9), &[PathElem::UnionField(def(1))], &ctxt, value),
            InitState::Initialized
        );
        assert_eq!(
            init.state(def(9), &[PathElem::UnionField(def(2))], &ctxt, value),
            InitState::Inactive
        );
    }

    #[test]
    fn writing_a_field_selects_it_as_the_new_active_one() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign_union(def(9), &[], def(1));
        init.assign(def(9), &[PathElem::UnionField(def(2))]);

        assert_eq!(init.union_active(def(9), &[]), Some(def(2)));
        assert_eq!(
            init.state(def(9), &[PathElem::UnionField(def(2))], &ctxt, value),
            InitState::Initialized
        );
        assert_eq!(
            init.state(def(9), &[PathElem::UnionField(def(1))], &ctxt, value),
            InitState::Inactive
        );
    }

    #[test]
    fn moving_an_active_field_moves_the_whole_union() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign_union(def(9), &[], def(1));
        init.move_out(def(9), &[PathElem::UnionField(def(1))]);

        assert_eq!(init.state(def(9), &[], &ctxt, value), InitState::Moved);
        assert_eq!(
            init.state(def(9), &[PathElem::UnionField(def(1))], &ctxt, value),
            InitState::Moved
        );
        assert_eq!(init.union_active(def(9), &[]), None);
    }

    #[test]
    fn joining_the_same_active_field_keeps_the_proof() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let mut left: InitPaths<DefId> = InitPaths::new();
        left.assign_union(def(9), &[], def(1));
        let right = left.clone();
        left.join(&right);

        assert_eq!(left.union_active(def(9), &[]), Some(def(1)));
        assert_eq!(
            left.state(def(9), &[PathElem::UnionField(def(2))], &ctxt, value),
            InitState::Inactive
        );
    }

    #[test]
    fn joining_different_active_fields_leaves_the_field_unknown() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let mut left: InitPaths<DefId> = InitPaths::new();
        left.assign_union(def(9), &[], def(1));
        let mut right: InitPaths<DefId> = InitPaths::new();
        right.assign_union(def(9), &[], def(2));
        left.join(&right);

        assert_eq!(left.union_active(def(9), &[]), None);
        assert_eq!(
            left.state(def(9), &[PathElem::UnionField(def(1))], &ctxt, value),
            InitState::UnionUnknown
        );
        assert_eq!(
            left.state(def(9), &[PathElem::UnionField(def(2))], &ctxt, value),
            InitState::UnionUnknown
        );
    }

    #[test]
    fn an_exclusive_borrow_makes_the_union_field_unknown() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign_union(def(9), &[], def(1));
        init.invalidate_unions(def(9), &[PathElem::UnionField(def(1))]);

        assert_eq!(init.union_active(def(9), &[]), None);
        assert_eq!(
            init.state(def(9), &[PathElem::UnionField(def(1))], &ctxt, value),
            InitState::UnionUnknown
        );
        // The union still holds a value; only the proof of which field is
        // active is gone, which is exactly what `UnionUnknown` records.
        assert_eq!(
            init.state(def(9), &[], &ctxt, value),
            InitState::UnionUnknown
        );
        // The union itself keeps `Initialized` when the invalidation names the
        // whole place instead of one field.
        let mut whole: InitPaths<DefId> = InitPaths::new();
        whole.assign_union(def(9), &[], def(1));
        whole.invalidate_unions(def(9), &[]);
        assert_eq!(whole.union_active(def(9), &[]), None);
    }

    #[test]
    fn an_exclusive_borrow_of_the_whole_union_keeps_it_initialized() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign_union(def(9), &[], def(1));
        init.invalidate_unions(def(9), &[]);

        assert_eq!(
            init.state(def(9), &[], &ctxt, value),
            InitState::Initialized
        );
        assert_eq!(
            init.state(def(9), &[PathElem::UnionField(def(1))], &ctxt, value),
            InitState::UnionUnknown
        );
    }

    #[test]
    fn bitwise_rules_track_a_union_inside_a_struct_and_an_array() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let holder = ctxt.push_adt(def(20), interner.intern("Holder"), crate::AdtKind::Struct);
        ctxt.fill_adt(
            holder,
            vec![FieldDef {
                def: def(21),
                name: Some(interner.intern("value")),
                ty: value,
            }],
        );
        let holder = ctxt.adt_ty(holder);
        let array = ctxt.array_ty(value, 2);

        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign(def(9), &[]);
        init.assign_union(def(9), &[PathElem::Field(def(21))], def(2));
        assert_eq!(
            init.state(
                def(9),
                &[PathElem::Field(def(21)), PathElem::UnionField(def(2))],
                &ctxt,
                holder
            ),
            InitState::Initialized
        );
        assert_eq!(
            init.state(
                def(9),
                &[PathElem::Field(def(21)), PathElem::UnionField(def(1))],
                &ctxt,
                holder
            ),
            InitState::Inactive
        );
        // Parent-first seeding: the containing struct is initialized as a
        // whole, so the union path itself is readable.
        assert_eq!(
            init.state(def(9), &[PathElem::Field(def(21))], &ctxt, holder),
            InitState::Initialized
        );

        init.assign_union(def(9), &[PathElem::Index(1)], def(1));
        assert_eq!(
            init.state(
                def(9),
                &[PathElem::Index(1), PathElem::UnionField(def(1))],
                &ctxt,
                array
            ),
            InitState::Initialized
        );
        assert_eq!(
            init.state(
                def(9),
                &[PathElem::Index(0), PathElem::UnionField(def(1))],
                &ctxt,
                array
            ),
            InitState::UnionUnknown
        );
    }

    #[test]
    fn a_whole_assignment_evicts_the_stale_active_fact() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign_union(def(9), &[], def(1));
        init.assign(def(9), &[]);

        assert_eq!(
            init.state(def(9), &[], &ctxt, value),
            InitState::Initialized
        );
        // A whole-value assignment says nothing about which field is active.
        assert_eq!(
            init.state(def(9), &[PathElem::UnionField(def(1))], &ctxt, value),
            InitState::UnionUnknown
        );
    }

    #[test]
    fn an_uninitialized_union_has_no_readable_field() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let init: InitPaths<DefId> = InitPaths::new();
        assert_eq!(
            init.state(def(9), &[], &ctxt, value),
            InitState::Uninitialized
        );
        assert_eq!(
            init.state(def(9), &[PathElem::UnionField(def(1))], &ctxt, value),
            InitState::Uninitialized
        );
    }

    #[test]
    fn union_facts_are_relative_to_the_queried_base() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        let holder = ctxt.push_adt(def(20), interner.intern("Holder"), crate::AdtKind::Struct);
        ctxt.fill_adt(
            holder,
            vec![FieldDef {
                def: def(21),
                name: Some(interner.intern("value")),
                ty: value,
            }],
        );
        let mut init: InitPaths<DefId> = InitPaths::new();
        init.assign(def(9), &[]);
        init.assign_union(def(9), &[PathElem::Field(def(21))], def(1));

        assert_eq!(
            init.union_facts(def(9), &[PathElem::Field(def(21))]),
            vec![(Vec::new(), def(1))]
        );
        assert_eq!(
            init.union_facts(def(9), &[]),
            vec![(vec![PathElem::Field(def(21))], def(1))]
        );
    }

    #[test]
    fn union_place_types_substitute_the_field() {
        let ctxt = TyCtxt::new();
        let interner = Interner::new();
        let (value, _) = value_union(&ctxt, &interner);
        assert_eq!(
            super::place_type(&ctxt, value, &[PathElem::UnionField(def(1))]),
            Some(ctxt.int_ty(IntTy::I32))
        );
        assert_eq!(
            super::place_type(&ctxt, value, &[PathElem::UnionField(def(9))]),
            None
        );
    }
}

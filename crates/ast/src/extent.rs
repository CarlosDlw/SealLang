//! Token extents: where each fragment node starts and ends.
//!
//! Spans are source ranges, and they cannot answer this question for a macro
//! expansion: every token a template produces carries the same span, so two
//! nodes with different token ranges can have equal spans. An extent is
//! therefore an index range into the fragment's own token vector, recorded in a
//! side table keyed by the node that owns it.
//!
//! The table belongs to one parse. IDs are dense within one [`crate::Ast`], so
//! two fragments may have an `ItemId(0)` that means different declarations; a
//! table is never shared across fragments.

use std::collections::BTreeMap;

use crate::id::{
    BlockId, ExprId, FieldDeclId, GenericParamId, ItemId, ParamId, PatternId, StmtId,
    TupleFieldDeclId, TypeId, VariantDeclId,
};

/// One half-open range of token indices.
///
/// `lo` is the first token of the construct and `hi` is one past its last
/// token, so `len() == hi - lo`. The range is empty only for a construct that
/// wrote no tokens at all (an absent generic list or where clause).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TokenRange {
    lo: u32,
    hi: u32,
}

impl TokenRange {
    /// Creates a range from its first token and its end.
    ///
    /// A range whose end precedes its start is clamped to an empty range at
    /// `lo`; recordings come from a parser cursor, which never moves backwards,
    /// so the clamp exists for a corrupted table rather than for normal input.
    #[inline]
    pub fn new(lo: u32, hi: u32) -> Self {
        Self { lo, hi: hi.max(lo) }
    }

    /// Creates an empty range at `at`.
    #[inline]
    pub fn empty(at: u32) -> Self {
        Self { lo: at, hi: at }
    }

    /// Returns the first token index.
    #[inline]
    pub const fn lo(self) -> u32 {
        self.lo
    }

    /// Returns one past the last token index.
    #[inline]
    pub const fn hi(self) -> u32 {
        self.hi
    }

    /// Returns how many tokens the range covers.
    #[inline]
    pub const fn len(self) -> u32 {
        self.hi - self.lo
    }

    /// Returns whether the range covers no token.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.lo == self.hi
    }

    /// Returns whether `index` is inside the range.
    #[inline]
    pub const fn contains(self, index: u32) -> bool {
        self.lo <= index && index < self.hi
    }

    /// Returns whether `other` is inside this range.
    #[inline]
    pub const fn contains_range(self, other: Self) -> bool {
        self.lo <= other.lo && other.hi <= self.hi
    }
}

/// The node a token range belongs to.
///
/// The three roles at the end are not arena nodes: a generic list, a where
/// clause, and an impl's trait reference have no ID of their own, so the key
/// names the item that owns them. An item has at most one of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExtentKey {
    /// A top-level, associated, or nested item.
    Item(ItemId),
    /// A named field of a struct, union, or enum variant.
    Field(FieldDeclId),
    /// A positional field of a tuple struct or tuple variant.
    TupleField(TupleFieldDeclId),
    /// One enum variant.
    Variant(VariantDeclId),
    /// One function parameter.
    Param(ParamId),
    /// One generic parameter.
    GenericParam(GenericParamId),
    /// One block.
    Block(BlockId),
    /// One statement.
    Stmt(StmtId),
    /// One expression.
    Expr(ExprId),
    /// One type.
    Type(TypeId),
    /// One pattern.
    Pattern(PatternId),
    /// The `<...>` list written on an item, empty when absent.
    Generics(ItemId),
    /// The `where` clause written on an item, empty when absent.
    WhereClause(ItemId),
    /// The `Trait` path of an `impl Trait for Type`, empty for an inherent impl.
    TraitRef(ItemId),
}

/// The extent table of one fragment.
///
/// Insertion order does not matter: the table is ordered by key, and lookup is a
/// binary search. A later insertion for one key replaces the earlier one, which
/// is what recovery needs when a construct is parsed twice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extents {
    entries: BTreeMap<ExtentKey, TokenRange>,
}

impl Extents {
    /// Creates an empty table.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the range of `key`.
    #[inline]
    pub fn insert(&mut self, key: ExtentKey, range: TokenRange) {
        self.entries.insert(key, range);
    }

    /// Returns the range recorded for `key`.
    #[inline]
    pub fn get(&self, key: ExtentKey) -> Option<TokenRange> {
        self.entries.get(&key).copied()
    }

    /// Returns the range recorded for `key`, or an empty range at `fallback`.
    #[inline]
    pub fn get_or(&self, key: ExtentKey, fallback: u32) -> TokenRange {
        self.get(key).unwrap_or_else(|| TokenRange::empty(fallback))
    }

    /// Returns whether the table records `key`.
    #[inline]
    pub fn contains(&self, key: ExtentKey) -> bool {
        self.entries.contains_key(&key)
    }

    /// Returns how many ranges the table holds.
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether the table holds no range.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates the ranges in key order.
    pub fn iter(&self) -> impl Iterator<Item = (ExtentKey, TokenRange)> + '_ {
        self.entries.iter().map(|(key, range)| (*key, *range))
    }
}

#[cfg(test)]
mod tests {
    use super::{ExtentKey, Extents, TokenRange};
    use crate::id::{ExprId, ItemId, TypeId};

    fn item(index: u32) -> ItemId {
        ItemId::from_u32(index).expect("a valid id")
    }

    fn expr(index: u32) -> ExprId {
        ExprId::from_u32(index).expect("a valid id")
    }

    fn ty(index: u32) -> TypeId {
        TypeId::from_u32(index).expect("a valid id")
    }

    #[test]
    fn a_range_is_half_open_and_counts_its_tokens() {
        let range = TokenRange::new(3, 7);
        assert_eq!((range.lo(), range.hi(), range.len()), (3, 7, 4));
        assert!(range.contains(3));
        assert!(range.contains(6));
        assert!(!range.contains(7));
        assert!(!range.contains(2));
        assert!(range.contains_range(TokenRange::new(4, 6)));
        assert!(!range.contains_range(TokenRange::new(2, 6)));
        assert!(!range.is_empty());
    }

    #[test]
    fn an_empty_range_holds_no_token() {
        let range = TokenRange::empty(5);
        assert!(range.is_empty());
        assert_eq!(range.len(), 0);
        assert!(!range.contains(5));
    }

    #[test]
    fn a_backwards_range_is_clamped() {
        assert_eq!(TokenRange::new(5, 2).lo(), 5);
        assert_eq!(TokenRange::new(5, 2).hi(), 5);
    }

    #[test]
    fn an_extent_is_found_by_its_key() {
        let mut extents = Extents::new();
        assert!(extents.is_empty());
        extents.insert(ExtentKey::Item(item(0)), TokenRange::new(0, 6));
        extents.insert(ExtentKey::Expr(expr(0)), TokenRange::new(2, 4));
        assert_eq!(extents.len(), 2);
        assert_eq!(
            extents.get(ExtentKey::Item(item(0))),
            Some(TokenRange::new(0, 6))
        );
        assert!(extents.contains(ExtentKey::Expr(expr(0))));
        assert_eq!(extents.get(ExtentKey::Type(ty(0))), None);
    }

    #[test]
    fn an_absent_extent_falls_back_to_an_empty_range() {
        let extents = Extents::new();
        let key = ExtentKey::WhereClause(item(0));
        assert_eq!(extents.get_or(key, 9), TokenRange::empty(9));
        assert_eq!(extents.get(key), None);
    }

    #[test]
    fn a_repeated_key_replaces_its_range() {
        let mut extents = Extents::new();
        let key = ExtentKey::Item(item(0));
        extents.insert(key, TokenRange::new(0, 3));
        extents.insert(key, TokenRange::new(0, 5));
        assert_eq!(extents.len(), 1);
        assert_eq!(extents.get(key), Some(TokenRange::new(0, 5)));
    }

    #[test]
    fn iteration_is_key_order_not_insertion_order() {
        let mut extents = Extents::new();
        extents.insert(ExtentKey::Type(ty(0)), TokenRange::new(1, 2));
        extents.insert(ExtentKey::Item(item(0)), TokenRange::new(0, 3));
        let keys: Vec<ExtentKey> = extents.iter().map(|(key, _)| key).collect();
        assert_eq!(keys, [ExtentKey::Item(item(0)), ExtentKey::Type(ty(0))]);
    }
}

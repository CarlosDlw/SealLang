//! Dense set of loan IDs.
//!
//! Most bodies hold only a handful of loans, so the first 64 loans live in an
//! inline word and never allocate. Higher IDs spill into extra words. Bit
//! operations replace hashing and per-set bucket allocation on the hot paths
//! that union loan sets at every join and statement.

use seal_index::Idx;

use crate::id::LoanId;

/// A set of loan IDs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LoanSet {
    /// Bit set for loans `0..64`.
    inline: u64,
    /// Additional words for loans at or above 64, with no trailing zero words.
    extra: Vec<u64>,
}

impl LoanSet {
    /// Adds `id` and returns whether it was absent.
    pub(crate) fn insert(&mut self, id: LoanId) -> bool {
        let index = id.index() as usize;
        if index < 64 {
            let mask = 1u64 << index;
            let added = self.inline & mask == 0;
            self.inline |= mask;
            added
        } else {
            let word = index / 64 - 1;
            if word >= self.extra.len() {
                self.extra.resize(word + 1, 0);
            }
            let mask = 1u64 << (index % 64);
            let added = self.extra[word] & mask == 0;
            self.extra[word] |= mask;
            added
        }
    }

    /// Removes `id` and returns whether it was present.
    pub(crate) fn remove(&mut self, id: &LoanId) -> bool {
        let index = id.index() as usize;
        if index < 64 {
            let mask = 1u64 << index;
            let present = self.inline & mask != 0;
            self.inline &= !mask;
            present
        } else {
            let word = index / 64 - 1;
            let Some(slot) = self.extra.get_mut(word) else {
                return false;
            };
            let mask = 1u64 << (index % 64);
            let present = *slot & mask != 0;
            *slot &= !mask;
            if *slot == 0 && word + 1 == self.extra.len() {
                self.extra.pop();
            }
            present
        }
    }

    /// Empties the set.
    pub(crate) fn clear(&mut self) {
        self.inline = 0;
        self.extra.clear();
    }

    /// Returns whether `id` is present.
    pub(crate) fn contains(&self, id: &LoanId) -> bool {
        let index = id.index() as usize;
        if index < 64 {
            self.inline & (1u64 << index) != 0
        } else {
            let word = index / 64 - 1;
            self.extra
                .get(word)
                .is_some_and(|slot| slot & (1u64 << (index % 64)) != 0)
        }
    }

    /// Returns whether the set has no members.
    pub(crate) fn is_empty(&self) -> bool {
        self.inline == 0 && self.extra.is_empty()
    }

    /// Adds every ID produced by `iter`.
    pub(crate) fn extend<I: IntoIterator<Item = LoanId>>(&mut self, iter: I) {
        for id in iter {
            self.insert(id);
        }
    }

    /// Adds every member of `other` and returns whether the set grew.
    pub(crate) fn union_with(&mut self, other: &Self) -> bool {
        let before_inline = self.inline;
        self.inline |= other.inline;
        let mut changed = self.inline != before_inline;
        if other.extra.len() > self.extra.len() {
            self.extra.resize(other.extra.len(), 0);
        }
        for (index, source) in other.extra.iter().enumerate() {
            let before = self.extra[index];
            self.extra[index] |= *source;
            changed |= self.extra[index] != before;
        }
        changed
    }

    /// Returns an iterator over the IDs in ascending order.
    pub(crate) fn iter(&self) -> LoanSetIter<'_> {
        LoanSetIter {
            inline: self.inline,
            extra: &self.extra,
            next: 0,
            current: 0,
            base: 0,
        }
    }
}

impl FromIterator<LoanId> for LoanSet {
    fn from_iter<I: IntoIterator<Item = LoanId>>(iter: I) -> Self {
        let mut set = Self::default();
        set.extend(iter);
        set
    }
}

impl<'a> IntoIterator for &'a LoanSet {
    type Item = LoanId;
    type IntoIter = LoanSetIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for LoanSet {
    type Item = LoanId;
    type IntoIter = LoanSetIntoIter;

    fn into_iter(self) -> Self::IntoIter {
        LoanSetIntoIter {
            inline: self.inline,
            extra: self.extra,
            next: 0,
            current: 0,
            base: 0,
        }
    }
}

/// Iterator over a borrowed [`LoanSet`].
pub(crate) struct LoanSetIter<'a> {
    inline: u64,
    extra: &'a [u64],
    next: usize,
    current: u64,
    base: usize,
}

impl Iterator for LoanSetIter<'_> {
    type Item = LoanId;

    fn next(&mut self) -> Option<LoanId> {
        if self.inline != 0 {
            let bit = self.inline.trailing_zeros() as usize;
            self.inline &= self.inline - 1;
            return Some(LoanId::from_usize(bit));
        }
        loop {
            if self.current != 0 {
                let bit = self.current.trailing_zeros() as usize;
                self.current &= self.current - 1;
                return Some(LoanId::from_usize(self.base + bit));
            }
            if self.next >= self.extra.len() {
                return None;
            }
            self.current = self.extra[self.next];
            self.base = (self.next + 1) * 64;
            self.next += 1;
        }
    }
}

/// Iterator over an owned [`LoanSet`].
pub(crate) struct LoanSetIntoIter {
    inline: u64,
    extra: Vec<u64>,
    next: usize,
    current: u64,
    base: usize,
}

impl Iterator for LoanSetIntoIter {
    type Item = LoanId;

    fn next(&mut self) -> Option<LoanId> {
        if self.inline != 0 {
            let bit = self.inline.trailing_zeros() as usize;
            self.inline &= self.inline - 1;
            return Some(LoanId::from_usize(bit));
        }
        loop {
            if self.current != 0 {
                let bit = self.current.trailing_zeros() as usize;
                self.current &= self.current - 1;
                return Some(LoanId::from_usize(self.base + bit));
            }
            if self.next >= self.extra.len() {
                return None;
            }
            self.current = self.extra[self.next];
            self.base = (self.next + 1) * 64;
            self.next += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use seal_index::Idx;

    use super::LoanSet;
    use crate::id::LoanId;

    fn id(index: usize) -> LoanId {
        LoanId::from_usize(index)
    }

    #[test]
    fn inline_members_iterate_in_order() {
        let mut set = LoanSet::default();
        assert!(set.is_empty());
        assert!(set.insert(id(5)));
        assert!(!set.insert(id(5)));
        assert!(set.insert(id(0)));
        assert!(set.insert(id(63)));
        let members: Vec<_> = set.iter().collect();
        assert_eq!(members, vec![id(0), id(5), id(63)]);
        assert!(set.contains(&id(63)));
        assert!(!set.contains(&id(64)));
    }

    #[test]
    fn spilled_members_keep_order_and_remove_trims() {
        let mut set = LoanSet::default();
        assert!(set.insert(id(64)));
        assert!(set.insert(id(130)));
        assert!(set.insert(id(3)));
        assert_eq!(set.iter().collect::<Vec<_>>(), vec![id(3), id(64), id(130)]);
        assert!(set.remove(&id(130)));
        assert!(!set.remove(&id(130)));
        assert_eq!(set.iter().collect::<Vec<_>>(), vec![id(3), id(64)]);
        assert!(set.contains(&id(64)));
    }

    #[test]
    fn union_reports_growth_and_matches_iteration() {
        let mut left = LoanSet::default();
        left.insert(id(1));
        let mut right = LoanSet::default();
        right.insert(id(1));
        right.insert(id(70));
        assert!(left.union_with(&right));
        assert!(!left.union_with(&right));
        assert_eq!(left.iter().collect::<Vec<_>>(), vec![id(1), id(70)]);
        assert_eq!(left, right);
        left.clear();
        assert!(left.is_empty());
        assert!(left.iter().next().is_none());
    }

    #[test]
    fn owned_iteration_yields_every_member() {
        let mut set = LoanSet::default();
        for index in [0, 7, 63, 64, 200] {
            set.insert(id(index));
        }
        assert_eq!(
            set.clone().into_iter().collect::<Vec<_>>(),
            vec![id(0), id(7), id(63), id(64), id(200)]
        );
    }
}

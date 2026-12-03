//! Ordered sets of scopes.
//!
//! Sets are compared, unioned, and intersected on every resolution query, so the
//! two properties that matter are determinism and a cheap subset test. Small sets
//! keep their scopes in one sorted vector; a set with 64 or more scopes switches
//! to a two-level bitset with an inline first word, which keeps the common case
//! allocation-free and makes subset a word loop.
//!
//! The representation is canonical: a set is stored as a vector exactly when it
//! has fewer than 64 scopes. Equality, hashing, and ordering compare contents, so
//! two sets built by different operations that end up holding the same scopes are
//! the same value.

use std::cmp::Ordering;
use std::fmt;

use crate::scope::ScopeId;

/// The number of scopes at which a set switches to the bitset representation.
pub(crate) const SMALL_LIMIT: usize = 64;

/// A set of scopes with deterministic iteration order.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ScopeSet {
    repr: Repr,
}

/// The two representations of a set.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Repr {
    /// Fewer than [`SMALL_LIMIT`] scopes, sorted ascending.
    Small(Vec<ScopeId>),
    /// [`SMALL_LIMIT`] or more scopes, as a bitset.
    Large(Bits),
}

/// A two-level bitset: the first 64 scopes live in one inline word.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Bits {
    /// Scopes `0..64`.
    inline: u64,
    /// Scopes `64..`, one word per block of 64, with no trailing empty words.
    extra: Vec<u64>,
}

impl Bits {
    fn empty() -> Self {
        Self {
            inline: 0,
            extra: Vec::new(),
        }
    }

    fn insert(&mut self, scope: ScopeId) {
        let index = scope.index();
        let (word, bit) = (index / 64, 1_u64 << (index % 64));
        if word == 0 {
            self.inline |= bit;
            return;
        }
        let slot = word - 1;
        if self.extra.len() <= slot {
            self.extra.resize(slot + 1, 0);
        }
        self.extra[slot] |= bit;
    }

    fn remove(&mut self, scope: ScopeId) {
        let index = scope.index();
        let (word, bit) = (index / 64, 1_u64 << (index % 64));
        if word == 0 {
            self.inline &= !bit;
            return;
        }
        let slot = word - 1;
        if let Some(word) = self.extra.get_mut(slot) {
            *word &= !bit;
            while self.extra.last() == Some(&0) {
                self.extra.pop();
            }
        }
    }

    fn contains(&self, scope: ScopeId) -> bool {
        let index = scope.index();
        let (word, bit) = (index / 64, 1_u64 << (index % 64));
        if word == 0 {
            return self.inline & bit != 0;
        }
        self.extra.get(word - 1).is_some_and(|word| word & bit != 0)
    }

    fn len(&self) -> usize {
        self.inline.count_ones() as usize
            + self
                .extra
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum::<usize>()
    }

    fn union(&self, other: &Self) -> Self {
        let inline = self.inline | other.inline;
        let width = self.extra.len().max(other.extra.len());
        let mut extra = Vec::with_capacity(width);
        for index in 0..width {
            let left = self.extra.get(index).copied().unwrap_or(0);
            let right = other.extra.get(index).copied().unwrap_or(0);
            extra.push(left | right);
        }
        Self { inline, extra }
    }

    fn intersection(&self, other: &Self) -> Self {
        let inline = self.inline & other.inline;
        let width = self.extra.len().min(other.extra.len());
        let mut extra = Vec::with_capacity(width);
        for index in 0..width {
            extra.push(self.extra[index] & other.extra[index]);
        }
        while extra.last() == Some(&0) {
            extra.pop();
        }
        Self { inline, extra }
    }

    fn is_subset(&self, other: &Self) -> bool {
        if self.inline & !other.inline != 0 {
            return false;
        }
        self.extra
            .iter()
            .enumerate()
            .all(|(index, word)| *word & !other.extra.get(index).copied().unwrap_or(0) == 0)
    }

    fn iter(&self) -> impl Iterator<Item = ScopeId> + '_ {
        let inline = self.inline;
        let extra = self.extra.clone();
        let first = bits_of(inline).map(ScopeId::from_index);
        let rest = extra.into_iter().enumerate().flat_map(|(index, word)| {
            bits_of(word).map(move |bit| ScopeId::from_index((index + 1) * 64 + bit))
        });
        first.chain(rest)
    }

    /// Returns how many words the bitset occupies, including the inline one.
    fn words(&self) -> usize {
        1 + self.extra.len()
    }
}

/// Iterates the set bits of one word, lowest first.
fn bits_of(mut word: u64) -> impl Iterator<Item = usize> {
    let mut bit = 0;
    std::iter::from_fn(move || {
        while bit < 64 {
            let current = bit;
            bit += 1;
            if word & (1_u64 << current) != 0 {
                word &= !(1_u64 << current);
                return Some(current);
            }
        }
        None
    })
}

impl Default for ScopeSet {
    fn default() -> Self {
        Self::new()
    }
}

impl ScopeSet {
    /// Returns the empty set.
    pub const fn new() -> Self {
        Self {
            repr: Repr::Small(Vec::new()),
        }
    }

    /// Returns the number of scopes in the set.
    pub fn len(&self) -> usize {
        match &self.repr {
            Repr::Small(scopes) => scopes.len(),
            Repr::Large(bits) => bits.len(),
        }
    }

    /// Returns whether the set holds no scope.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns whether the scope is a member.
    pub fn contains(&self, scope: ScopeId) -> bool {
        match &self.repr {
            Repr::Small(scopes) => scopes.binary_search(&scope).is_ok(),
            Repr::Large(bits) => bits.contains(scope),
        }
    }

    /// Inserts a scope. Inserting a member twice changes nothing.
    pub fn insert(&mut self, scope: ScopeId) {
        match &mut self.repr {
            Repr::Small(scopes) => match scopes.binary_search(&scope) {
                Ok(_) => {}
                Err(index) => {
                    scopes.insert(index, scope);
                    if scopes.len() >= SMALL_LIMIT {
                        let bits = bits_from_sorted(scopes);
                        self.repr = Repr::Large(bits);
                    }
                }
            },
            Repr::Large(bits) => bits.insert(scope),
        }
    }

    /// Removes a scope. Removing a non-member changes nothing.
    pub fn remove(&mut self, scope: ScopeId) {
        match &mut self.repr {
            Repr::Small(scopes) => {
                if let Ok(index) = scopes.binary_search(&scope) {
                    scopes.remove(index);
                }
            }
            Repr::Large(bits) => {
                bits.remove(scope);
                if bits.len() < SMALL_LIMIT {
                    let scopes = bits.iter().collect::<Vec<_>>();
                    self.repr = Repr::Small(scopes);
                }
            }
        }
    }

    /// Returns the scopes in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = ScopeId> + '_ {
        let small = match &self.repr {
            Repr::Small(scopes) => Some(scopes.as_slice()),
            Repr::Large(_) => None,
        };
        match small {
            Some(scopes) => Either::Left(scopes.iter().copied()),
            None => match &self.repr {
                Repr::Large(bits) => Either::Right(bits.iter()),
                Repr::Small(_) => unreachable!("the small representation was handled above"),
            },
        }
    }

    /// Returns the sorted scopes when the set is small, for the resolver's fast
    /// path.
    pub fn as_small_slice(&self) -> Option<&[ScopeId]> {
        match &self.repr {
            Repr::Small(scopes) => Some(scopes),
            Repr::Large(_) => None,
        }
    }

    /// Returns whether every scope of `self` is in `other`.
    pub fn is_subset(&self, other: &ScopeSet) -> bool {
        if self.len() > other.len() {
            return false;
        }
        match (&self.repr, &other.repr) {
            (Repr::Small(left), Repr::Small(right)) => {
                left.iter().all(|scope| right.binary_search(scope).is_ok())
            }
            (Repr::Small(left), Repr::Large(right)) => {
                left.iter().all(|scope| right.contains(*scope))
            }
            (Repr::Large(_), Repr::Small(_)) => false,
            (Repr::Large(left), Repr::Large(right)) => left.is_subset(right),
        }
    }

    /// Returns whether every scope of `other` is in `self`.
    pub fn is_superset(&self, other: &ScopeSet) -> bool {
        other.is_subset(self)
    }

    /// Returns the union of two sets.
    pub fn union(&self, other: &ScopeSet) -> ScopeSet {
        match (&self.repr, &other.repr) {
            (Repr::Small(left), Repr::Small(right)) => {
                let mut merged = Vec::with_capacity(left.len() + right.len());
                let (mut i, mut j) = (0, 0);
                while i < left.len() && j < right.len() {
                    match left[i].cmp(&right[j]) {
                        Ordering::Less => {
                            merged.push(left[i]);
                            i += 1;
                        }
                        Ordering::Greater => {
                            merged.push(right[j]);
                            j += 1;
                        }
                        Ordering::Equal => {
                            merged.push(left[i]);
                            i += 1;
                            j += 1;
                        }
                    }
                }
                merged.extend_from_slice(&left[i..]);
                merged.extend_from_slice(&right[j..]);
                if merged.len() < SMALL_LIMIT {
                    ScopeSet {
                        repr: Repr::Small(merged),
                    }
                } else {
                    ScopeSet {
                        repr: Repr::Large(bits_from_sorted(&merged)),
                    }
                }
            }
            _ => {
                let bits = self.to_bits().union(&other.to_bits());
                ScopeSet::from_bits(bits)
            }
        }
    }

    /// Returns the scopes present in both sets.
    pub fn intersection(&self, other: &ScopeSet) -> ScopeSet {
        match (&self.repr, &other.repr) {
            (Repr::Small(left), Repr::Small(right)) => {
                let scopes = left
                    .iter()
                    .filter(|scope| right.binary_search(scope).is_ok())
                    .copied()
                    .collect::<Vec<_>>();
                ScopeSet {
                    repr: Repr::Small(scopes),
                }
            }
            _ => ScopeSet::from_bits(self.to_bits().intersection(&other.to_bits())),
        }
    }

    /// Returns the scopes of `self` that are not in `other`.
    pub fn difference(&self, other: &ScopeSet) -> ScopeSet {
        let mut result = self.clone();
        for scope in other.iter() {
            result.remove(scope);
        }
        result
    }

    /// Returns how many words the set occupies when it is a bitset.
    ///
    /// A small set reports zero. The number is exposed so tests and diagnostics
    /// can assert that a large set grows its words without changing
    /// representation, instead of only observing that lookups still work.
    pub fn words(&self) -> usize {
        match &self.repr {
            Repr::Small(_) => 0,
            Repr::Large(bits) => bits.words(),
        }
    }

    /// Returns whether the set uses the bitset representation.
    pub fn is_large(&self) -> bool {
        matches!(self.repr, Repr::Large(_))
    }

    fn to_bits(&self) -> Bits {
        match &self.repr {
            Repr::Small(scopes) => bits_from_sorted(scopes),
            Repr::Large(bits) => bits.clone(),
        }
    }

    fn from_bits(bits: Bits) -> ScopeSet {
        if bits.len() < SMALL_LIMIT {
            ScopeSet {
                repr: Repr::Small(bits.iter().collect()),
            }
        } else {
            ScopeSet {
                repr: Repr::Large(bits),
            }
        }
    }
}

/// Builds a bitset from a sorted, deduplicated slice.
fn bits_from_sorted(scopes: &[ScopeId]) -> Bits {
    let mut bits = Bits::empty();
    for scope in scopes {
        bits.insert(*scope);
    }
    bits
}

impl fmt::Debug for ScopeSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        for (index, scope) in self.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{}", scope.as_u32())?;
        }
        f.write_str("}")
    }
}

impl Ord for ScopeSet {
    fn cmp(&self, other: &Self) -> Ordering {
        self.iter().cmp(other.iter())
    }
}

impl PartialOrd for ScopeSet {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl FromIterator<ScopeId> for ScopeSet {
    fn from_iter<T: IntoIterator<Item = ScopeId>>(iter: T) -> Self {
        let mut scopes = iter.into_iter().collect::<Vec<_>>();
        scopes.sort_unstable();
        scopes.dedup();
        if scopes.len() < SMALL_LIMIT {
            Self {
                repr: Repr::Small(scopes),
            }
        } else {
            Self {
                repr: Repr::Large(bits_from_sorted(&scopes)),
            }
        }
    }
}

/// A small iterator selection without a boxed trait object.
enum Either<L, R> {
    Left(L),
    Right(R),
}

impl<L, R, T> Iterator for Either<L, R>
where
    L: Iterator<Item = T>,
    R: Iterator<Item = T>,
{
    type Item = T;

    fn next(&mut self) -> Option<T> {
        match self {
            Either::Left(left) => left.next(),
            Either::Right(right) => right.next(),
        }
    }
}

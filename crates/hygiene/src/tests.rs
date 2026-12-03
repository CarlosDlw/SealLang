//! Set algebra, context operations, and determinism.

mod context;
mod determinism;
mod set;

/// A deterministic pseudo-random generator for the property tests.
///
/// The crate takes no test-only dependency, and a fixed sequence is what makes a
/// failure reproducible.
pub(crate) struct Lcg(u64);

impl Lcg {
    pub(crate) const fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 17
    }

    pub(crate) fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// Builds a set from raw scope numbers.
pub(crate) fn set_of(scopes: &[u32]) -> crate::ScopeSet {
    scopes
        .iter()
        .map(|scope| crate::ScopeId::from_index(*scope as usize))
        .collect()
}

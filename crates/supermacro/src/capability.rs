//! Capabilities: what a macro may do, and what the kernel grants it.
//!
//! A capability is declared on the macro definition and enforced twice: when the
//! macro is compiled, and again when a host operation is dispatched. This module
//! owns the vocabulary and the grant set; the policy that produces a grant lives
//! in the driver, which is the only layer that knows a package's manifest.

use std::fmt;

/// One group of host operations.
///
/// The set is small on purpose: a capability that grants one operation is a
/// permission flag, not a capability, and a review cannot reason about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    /// Create tokens, streams, groups, and expansions.
    Emit,
    /// Read signatures, types, implementations, layout, and constant values.
    Query,
    /// Read source text beyond the invocation's own tokens.
    Source,
    /// Read the package's manifest configuration.
    Config,
    /// Read the package's declared environment values.
    Env,
    /// Run another macro programmatically.
    Expand,
    /// Record diagnostics.
    Diag,
    /// Record structured trace events.
    Trace,
    /// Read the compilation target's facts.
    Target,
    /// Read how much of the budget remains.
    Budget,
}

impl Capability {
    /// Every capability, in declaration order.
    pub const ALL: [Self; 10] = [
        Self::Emit,
        Self::Query,
        Self::Source,
        Self::Config,
        Self::Env,
        Self::Expand,
        Self::Diag,
        Self::Trace,
        Self::Target,
        Self::Budget,
    ];

    /// The capabilities a macro receives when it declares none.
    ///
    /// This is everything with no authority over the build machine: a macro that
    /// says nothing can create code, ask questions, and report diagnostics, but
    /// it cannot read a file, read a manifest, or read the environment.
    pub const ALWAYS: [Self; 7] = [
        Self::Emit,
        Self::Query,
        Self::Expand,
        Self::Diag,
        Self::Trace,
        Self::Target,
        Self::Budget,
    ];

    /// Returns the name written in `@supermacro(capabilities(...))`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Emit => "emit",
            Self::Query => "query",
            Self::Source => "source",
            Self::Config => "config",
            Self::Env => "env",
            Self::Expand => "expand",
            Self::Diag => "diag",
            Self::Trace => "trace",
            Self::Target => "target",
            Self::Budget => "budget",
        }
    }

    /// Returns the capability with this name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|capability| capability.name() == name)
    }

    /// Returns the bit this capability occupies in a [`Grants`] set.
    const fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// The set of capabilities one invocation may use.
///
/// The set is a value, not state: the driver builds it from the definition and
/// the package policy, and the kernel only asks whether it contains a
/// capability.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Grants {
    bits: u16,
}

impl Grants {
    /// Creates a set with no capability granted.
    pub const fn none() -> Self {
        Self { bits: 0 }
    }

    /// Creates a set with the default grant.
    pub fn always() -> Self {
        Self::from_capabilities(Capability::ALWAYS)
    }

    /// Creates a set from every capability the iterator yields.
    pub fn from_capabilities(capabilities: impl IntoIterator<Item = Capability>) -> Self {
        let mut grants = Self::none();
        for capability in capabilities {
            grants.insert(capability);
        }
        grants
    }

    /// Adds one capability.
    pub fn insert(&mut self, capability: Capability) {
        self.bits |= capability.bit();
    }

    /// Returns the capabilities in the set, in declaration order.
    pub fn names(self) -> Vec<&'static str> {
        Capability::ALL
            .into_iter()
            .filter(|capability| self.contains(*capability))
            .map(Capability::name)
            .collect()
    }

    /// Removes one capability.
    pub fn remove(&mut self, capability: Capability) {
        self.bits &= !capability.bit();
    }

    /// Returns whether the set contains `capability`.
    pub fn contains(self, capability: Capability) -> bool {
        self.bits & capability.bit() != 0
    }

    /// Returns the raw bits, which is what a fingerprint records.
    pub const fn bits(self) -> u16 {
        self.bits
    }

    /// Names the granted capabilities in declaration order.
    pub fn iter(self) -> impl Iterator<Item = Capability> {
        Capability::ALL
            .into_iter()
            .filter(move |capability| self.contains(*capability))
    }
}

impl fmt::Display for Grants {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.iter().map(Capability::name).collect();
        formatter.write_str(&names.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::{Capability, Grants};

    #[test]
    fn the_default_grant_excludes_authority_over_the_machine() {
        let grants = Grants::always();
        assert!(grants.contains(Capability::Emit));
        assert!(grants.contains(Capability::Query));
        assert!(!grants.contains(Capability::Source));
        assert!(!grants.contains(Capability::Config));
        assert!(!grants.contains(Capability::Env));
        assert_eq!(grants.iter().count(), Capability::ALWAYS.len());
    }

    #[test]
    fn names_round_trip() {
        for capability in Capability::ALL {
            assert_eq!(Capability::from_name(capability.name()), Some(capability));
        }
        assert_eq!(Capability::from_name("network"), None);
        assert_eq!(Capability::from_name(""), None);
    }

    #[test]
    fn an_empty_grant_denies_everything() {
        let grants = Grants::none();
        assert!(grants.iter().next().is_none());
        assert_eq!(grants.bits(), 0);
        assert_eq!(grants.to_string(), "");
    }

    #[test]
    fn the_display_lists_grants_in_declaration_order() {
        let grants = Grants::from_capabilities([Capability::Source, Capability::Emit]);
        assert_eq!(grants.to_string(), "emit, source");
        assert_eq!(
            Grants::from_capabilities(Capability::ALL).to_string(),
            Capability::ALL
                .iter()
                .map(|capability| capability.name())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}

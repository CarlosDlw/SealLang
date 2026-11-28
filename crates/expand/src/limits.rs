//! Language limits for macro definitions and expansion.
//!
//! The limits are language constants, not profile settings: the same source must
//! be accepted or rejected identically at every optimization level and in every
//! mode. They exist so a hostile or accidental macro cannot make the compiler do
//! unbounded work or exhaust the process stack.
//!
//! Every limit is checked *before* the work that would exceed it, so reaching a
//! limit produces a diagnostic instead of a partially applied expansion.

/// One limit that a definition or an expansion exceeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    /// A macro declares too many rules.
    Rules,
    /// A matcher is too large.
    MatcherTokens,
    /// Repetitions are nested too deeply.
    RepetitionDepth,
    /// Expansions are nested too deeply.
    ExpansionDepth,
    /// An expansion emitted too many tokens.
    EmittedTokens,
    /// A matcher used too many steps.
    MatcherSteps,
    /// The item fixed point ran too many rounds.
    Rounds,
}

impl LimitKind {
    /// Returns the human-readable name of the limit.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rules => "rules",
            Self::MatcherTokens => "matcher tokens",
            Self::RepetitionDepth => "repetition depth",
            Self::ExpansionDepth => "expansion depth",
            Self::EmittedTokens => "emitted tokens",
            Self::MatcherSteps => "matcher steps",
            Self::Rounds => "expansion rounds",
        }
    }
}

/// The bounds the language guarantees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum rules in one macro definition.
    pub rules: usize,
    /// Maximum tokens in one rule matcher.
    pub matcher_tokens: usize,
    /// Maximum nesting depth of repetitions in a matcher or template.
    pub repetition_depth: u16,
    /// Maximum nesting depth of macro calls in one expansion.
    pub expansion_depth: usize,
    /// Maximum tokens one top-level expansion may emit.
    pub emitted_tokens: usize,
    /// Maximum matcher steps one top-level expansion may use.
    pub matcher_steps: usize,
    /// Maximum rounds of the item fixed point.
    pub rounds: usize,
}

impl Limits {
    /// The limits the language specifies.
    pub const LANGUAGE: Self = Self {
        rules: 256,
        matcher_tokens: 4_096,
        repetition_depth: 16,
        expansion_depth: 128,
        emitted_tokens: 1_000_000,
        matcher_steps: 10_000_000,
        rounds: 64,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::LANGUAGE
    }
}

/// A running count of the work one top-level expansion has done.
///
/// Nested calls share the budget, so a macro that calls an expanding macro
/// cannot multiply the cost. Callers create one budget per top-level expansion.
#[derive(Clone, Debug)]
pub struct Budget {
    limits: Limits,
    tokens: usize,
    steps: usize,
    depth: usize,
}

impl Budget {
    /// Creates a budget for one top-level expansion.
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            tokens: 0,
            steps: 0,
            depth: 0,
        }
    }

    /// Returns the limits this budget enforces.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Returns the number of emitted tokens so far.
    pub fn tokens(&self) -> usize {
        self.tokens
    }

    /// Returns the number of matcher steps so far.
    pub fn steps(&self) -> usize {
        self.steps
    }

    /// Returns the current expansion depth.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Returns the value of one limit, so a diagnostic can print the number the
    /// expansion reached.
    pub fn limit(&self, kind: LimitKind) -> usize {
        match kind {
            LimitKind::Rules => self.limits.rules,
            LimitKind::MatcherTokens => self.limits.matcher_tokens,
            LimitKind::RepetitionDepth => usize::from(self.limits.repetition_depth),
            LimitKind::ExpansionDepth => self.limits.expansion_depth,
            LimitKind::EmittedTokens => self.limits.emitted_tokens,
            LimitKind::MatcherSteps => self.limits.matcher_steps,
            LimitKind::Rounds => self.limits.rounds,
        }
    }

    /// Charges `count` matcher steps.
    pub fn charge_steps(&mut self, count: usize) -> Result<(), LimitKind> {
        self.steps = self.steps.saturating_add(count);
        if self.steps > self.limits.matcher_steps {
            return Err(LimitKind::MatcherSteps);
        }
        Ok(())
    }

    /// Charges one matcher step.
    pub fn step(&mut self) -> Result<(), LimitKind> {
        self.charge_steps(1)
    }

    /// Charges `count` emitted tokens without emitting them yet.
    pub fn charge_tokens(&mut self, count: usize) -> Result<(), LimitKind> {
        self.tokens = self.tokens.saturating_add(count);
        if self.tokens > self.limits.emitted_tokens {
            return Err(LimitKind::EmittedTokens);
        }
        Ok(())
    }

    /// Records that one nested expansion started, failing at the limit.
    pub fn enter(&mut self) -> Result<(), LimitKind> {
        if self.depth >= self.limits.expansion_depth {
            return Err(LimitKind::ExpansionDepth);
        }
        self.depth += 1;
        Ok(())
    }

    /// Records that one nested expansion finished.
    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

impl Default for Budget {
    fn default() -> Self {
        Self::new(Limits::LANGUAGE)
    }
}

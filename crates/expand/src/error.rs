//! Typed expansion errors.
//!
//! Every failure the engine can produce is a value with a stable code, a span,
//! and the context a user needs to fix the definition or the call. The engine
//! never panics on tokens, spans, or counts derived from user input: an invalid
//! rule is diagnosed, and a call that cannot expand reports why.
//!
//! The message, the secondary label, the help, and the notes of each code are
//! built here and nowhere else, so the text of one code cannot drift between the
//! two lowering paths that report it.

use seal_ast::CaptureKind;
use seal_error_codes::{self as codes, ErrorCode};
use seal_span::Span;

use crate::limits::LimitKind;

/// One rule's progress when no rule matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleAttempt {
    /// The rule's index in the definition, zero-based.
    pub rule: usize,
    /// How many input tokens the rule consumed before failing.
    pub progress: usize,
    /// What the rule expected at that position.
    pub expected: String,
    /// What the argument list held at that position, for the user to read.
    pub found: String,
    /// A short explanation of the failure.
    pub reason: String,
    /// The span of the rule's matcher.
    pub span: Span,
}

impl RuleAttempt {
    /// Returns the label that points at this rule from the no-rule report.
    ///
    /// The count is spelled in arguments rather than in tokens because the
    /// matcher's position is an index into the flattened argument list, and the
    /// user counts the arguments they wrote.
    pub fn label(&self) -> String {
        format!(
            "rule {} expected {} after {} argument token(s)",
            self.rule + 1,
            self.expected,
            self.progress
        )
    }
}

/// Everything that can go wrong while defining or expanding a macro.
#[derive(Clone, Debug, PartialEq)]
pub enum ExpandError {
    /// A definition is structurally malformed (`E2200`).
    MalformedDefinition {
        /// Where the malformed piece is.
        span: Span,
        /// What is wrong.
        message: String,
    },
    /// A kind spelling is not part of the fixed set (`E2201`).
    UnknownKind {
        /// Where the kind is written.
        span: Span,
        /// The rejected spelling.
        name: String,
        /// Whether the spelling named a macro kind or a capture kind.
        capture: bool,
    },
    /// A capture has no boundary in its matcher (`E2202`).
    UnboundedCapture {
        /// The capture that cannot end.
        span: Span,
        /// The capture's kind spelling.
        kind: String,
        /// Why the boundary is missing.
        message: String,
    },
    /// A repetition is malformed (`E2203`).
    BadRepetition {
        /// The repetition or its separator.
        span: Span,
        /// What is wrong.
        message: String,
    },
    /// One capture name is bound twice in a rule (`E2204`).
    DuplicateCapture {
        /// The second binding.
        span: Span,
        /// The capture name.
        name: String,
        /// The first binding.
        previous: Span,
    },
    /// A depth is invalid (`E2205`).
    Depth {
        /// The construct with the invalid depth.
        span: Span,
        /// The capture whose depth is wrong, when one is involved.
        capture: Option<String>,
        /// What is wrong.
        message: String,
    },
    /// A template does not parse in its output grammar (`E2206`).
    TemplateParse {
        /// The start of the template.
        span: Span,
        /// What is wrong.
        message: String,
    },
    /// A hole is in a position its kind cannot fill (`E2207`).
    HolePosition {
        /// The hole.
        span: Span,
        /// The capture kind.
        kind: CaptureKind,
        /// The text the parser produced for the position, from
        /// [`seal_parser::hole_position_message`], so both paths agree.
        message: String,
    },
    /// A template uses a capture the rule does not bind (`E2208`).
    UnknownCapture {
        /// The use in the template.
        span: Span,
        /// The unknown name.
        name: String,
        /// The captures the rule does bind, in binding order.
        bound: Vec<String>,
    },
    /// An identifier template cannot produce a valid identifier (`E2209`).
    IdentTemplate {
        /// The template token.
        span: Span,
        /// What is wrong.
        message: String,
    },
    /// Two rules normalize to the same matcher (`E2210`).
    DuplicateRule {
        /// The later rule.
        span: Span,
        /// The earlier rule.
        previous: Span,
    },
    /// No rule matched the call (`E2222`).
    NoRule {
        /// The call site.
        span: Span,
        /// The rules that made the most progress, ordered.
        attempts: Vec<RuleAttempt>,
    },
    /// A `tt` splice produced tokens that do not parse (`E2223`).
    SpliceParse {
        /// The hole that supplied the tokens.
        span: Span,
        /// The parser's message.
        message: String,
    },
    /// A budget was exhausted (`E2224`, `E2225`, `E2226`).
    Budget {
        /// The call or definition that exhausted it.
        span: Span,
        /// Which limit was reached.
        kind: LimitKind,
        /// The value of that limit.
        limit: usize,
        /// The chain of calls, outermost first.
        chain: Vec<String>,
    },
    /// Two captures drive one repetition with different lengths (`E2228`).
    RepetitionLength {
        /// The template repetition.
        span: Span,
        /// The first capture.
        left: String,
        /// Its count.
        left_count: usize,
        /// Where the first capture is spliced.
        left_span: Span,
        /// The second capture.
        right: String,
        /// Its count.
        right_count: usize,
        /// Where the second capture is spliced.
        right_span: Span,
    },
    /// A macro body cannot see an item at its definition site (`E2240`).
    Hygiene {
        /// The body path.
        span: Span,
        /// What could not be resolved.
        message: String,
    },
    /// `#` is used without a name (`E2241`).
    HashMisuse {
        /// The `#` token.
        span: Span,
        /// What is wrong.
        message: String,
    },
}

impl ExpandError {
    /// Returns the stable diagnostic code.
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::MalformedDefinition { .. } => codes::E2200,
            Self::UnknownKind { .. } => codes::E2201,
            Self::UnboundedCapture { .. } => codes::E2202,
            Self::BadRepetition { .. } => codes::E2203,
            Self::DuplicateCapture { .. } => codes::E2204,
            Self::Depth { .. } => codes::E2205,
            Self::TemplateParse { .. } => codes::E2206,
            Self::HolePosition { .. } => codes::E2207,
            Self::UnknownCapture { .. } => codes::E2208,
            Self::IdentTemplate { .. } => codes::E2209,
            Self::DuplicateRule { .. } => codes::E2210,
            Self::NoRule { .. } => codes::E2222,
            Self::SpliceParse { .. } => codes::E2223,
            Self::Budget { kind, .. } => match kind {
                LimitKind::ExpansionDepth => codes::E2224,
                LimitKind::Rounds => codes::E2226,
                _ => codes::E2225,
            },
            Self::RepetitionLength { .. } => codes::E2228,
            Self::Hygiene { .. } => codes::E2240,
            Self::HashMisuse { .. } => codes::E2241,
        }
    }

    /// Returns the primary span.
    pub fn span(&self) -> Span {
        match self {
            Self::MalformedDefinition { span, .. }
            | Self::UnknownKind { span, .. }
            | Self::UnboundedCapture { span, .. }
            | Self::BadRepetition { span, .. }
            | Self::DuplicateCapture { span, .. }
            | Self::Depth { span, .. }
            | Self::TemplateParse { span, .. }
            | Self::HolePosition { span, .. }
            | Self::UnknownCapture { span, .. }
            | Self::IdentTemplate { span, .. }
            | Self::DuplicateRule { span, .. }
            | Self::NoRule { span, .. }
            | Self::SpliceParse { span, .. }
            | Self::Budget { span, .. }
            | Self::RepetitionLength { span, .. }
            | Self::Hygiene { span, .. }
            | Self::HashMisuse { span, .. } => *span,
        }
    }

    /// Returns the message a diagnostic shows.
    pub fn message(&self) -> String {
        match self {
            Self::MalformedDefinition { message, .. }
            | Self::BadRepetition { message, .. }
            | Self::Depth { message, .. }
            | Self::TemplateParse { message, .. }
            | Self::IdentTemplate { message, .. }
            | Self::Hygiene { message, .. }
            | Self::HashMisuse { message, .. } => message.clone(),
            Self::SpliceParse { message, .. } => format!(
                "the tokens spliced from a `tt` capture do not parse in this position: {message}"
            ),
            Self::UnknownKind {
                name,
                capture: true,
                ..
            } => format!("`{name}` is not a capture kind"),
            Self::UnknownKind {
                name,
                capture: false,
                ..
            } => format!("`{name}` is not a macro output kind"),
            Self::UnboundedCapture { kind, message, .. } => {
                format!("a `{kind}` capture has no boundary: {message}")
            }
            Self::DuplicateCapture { name, .. } => {
                format!("the capture `{name}` is bound twice in one rule")
            }
            Self::HolePosition { message, .. } => message.clone(),
            Self::UnknownCapture { name, .. } => {
                format!("the template uses `{name}`, which this rule does not capture")
            }
            Self::DuplicateRule { .. } => {
                "this rule has the same matcher as an earlier rule".to_owned()
            }
            Self::NoRule { .. } => "no rule of this macro matches the call".to_owned(),
            // A nesting budget is about the shape of the expansion, so it reads
            // as depth; every other budget is about its size.
            Self::Budget { kind, limit, .. } if *kind == LimitKind::ExpansionDepth => {
                format!("macro expansion is nested more than {limit} levels deep")
            }
            Self::Budget { kind, limit, .. } if *kind == LimitKind::Rounds => {
                format!("macro expansion did not settle within {limit} rounds")
            }
            Self::Budget { kind, limit, .. } => {
                format!(
                    "macro expansion exceeded the {} limit of {limit}",
                    kind.as_str()
                )
            }
            Self::RepetitionLength {
                left,
                left_count,
                right,
                right_count,
                ..
            } => format!(
                "`{left}` repeats {} but `{right}` repeats {}",
                times(*left_count),
                times(*right_count)
            ),
        }
    }

    /// Returns the secondary labels, in the order they should be read.
    ///
    /// A definition error points at the second place of a relationship: the
    /// earlier binding, the earlier rule, the other capture of a repetition. A
    /// no-rule report points at each rule that got close, ordered by how far it
    /// got, so the first label is the best attempt.
    pub fn secondaries(&self) -> Vec<(Span, String)> {
        match self {
            Self::DuplicateCapture { previous, .. } => {
                vec![(*previous, "first bound here".to_owned())]
            }
            Self::DuplicateRule { previous, .. } => {
                vec![(*previous, "first rule with this matcher".to_owned())]
            }
            Self::NoRule { attempts, .. } => attempts
                .iter()
                .map(|attempt| (attempt.span, attempt.label()))
                .collect(),
            Self::RepetitionLength {
                left,
                left_count,
                left_span,
                right,
                right_count,
                right_span,
                ..
            } => vec![
                (
                    *left_span,
                    format!("`{left}` supplies {} here", elements(*left_count)),
                ),
                (
                    *right_span,
                    format!("`{right}` supplies {} here", elements(*right_count)),
                ),
            ],
            _ => Vec::new(),
        }
    }

    /// Returns the help a definition error shows.
    ///
    /// A call error names the fix at the call site in `4.2`; until then only the
    /// definition codes carry one.
    pub fn help(&self) -> Option<String> {
        let help = match self {
            Self::MalformedDefinition { .. } => {
                "write `macro name -> kind { (matcher) => template; }`; `expr`, `ty`, \
                 and `pat` templates end with `;`"
            }
            Self::UnknownKind { capture: true, .. } => {
                "the capture kinds are `expr`, `ty`, `pat`, `path`, `ident`, `literal`, \
                 `block`, `item`, `stmt`, `attr`, `vis`, and `tt`"
            }
            Self::UnknownKind { .. } => {
                "the output kinds are `expr`, `ty`, `pat`, `stmt`, and `item`"
            }
            Self::UnboundedCapture { .. } => {
                "separate the captures with a literal token, or make the first one \
                 single-token (`ident`, `literal`, `tt`, `item`, `stmt`)"
            }
            Self::BadRepetition { .. } => {
                "write `$( ... )` followed by `*`, `+`, or `?`, with at most one \
                 separator token"
            }
            Self::DuplicateCapture { name, .. } => {
                return Some(format!(
                    "rename one of the two `{name}` captures, or bind the first one \
                     outside the repetition"
                ));
            }
            Self::Depth {
                capture: Some(_), ..
            } => {
                "repeat the value inside the same repetition, or bind it once outside \
                 every repetition"
            }
            Self::Depth { .. } => {
                "give the repetition a repeated capture to drive it, and nest fewer \
                 repetitions"
            }
            Self::TemplateParse { .. } => seal_parser::template_parse_help(),
            Self::HolePosition { .. } => seal_parser::hole_position_help(),
            Self::UnknownCapture { .. } => {
                "add the capture to the matcher, or correct the spelling in the template"
            }
            Self::IdentTemplate { .. } => {
                "adjust the fixed text, or capture the variable part as `$name:ident`"
            }
            Self::DuplicateRule { .. } => {
                "remove the duplicate, or change one matcher so the rules accept \
                 different input"
            }
            Self::NoRule { .. } => {
                "add a rule that accepts these arguments, or change the call so it \
                 matches a rule"
            }
            Self::SpliceParse { .. } => {
                "splice tokens the position can accept, or move the `tt` hole to a \
                 position that accepts any token"
            }
            Self::Budget { kind, .. } => match kind {
                LimitKind::ExpansionDepth => {
                    "split the macro into smaller ones, or stop the recursion with \
                     another rule"
                }
                LimitKind::Rounds => {
                    "generate the item in one round instead of waiting for a call a \
                     later round would produce"
                }
                _ => {
                    "make each expansion do less work, or split the macro so no single \
                     call emits or matches this much"
                }
            },
            Self::RepetitionLength { .. } => {
                "make both captures repeat the same number of times, or drop one of \
                 them from the repetition"
            }
            _ => return None,
        };
        Some(help.to_owned())
    }

    /// Returns the notes a diagnostic shows.
    pub fn notes(&self) -> Vec<String> {
        match self {
            // The best attempt already says where the arguments stopped; this
            // note names the token itself, which is the fastest way to see that
            // the call does not start the way any rule expects.
            Self::NoRule { attempts, .. } => {
                let Some(best) = attempts.first() else {
                    return Vec::new();
                };
                if best.progress == 0 {
                    return vec![format!("the arguments start with {}", best.found)];
                }
                vec![format!(
                    "no rule matched past {} argument token(s); the arguments hold {} there",
                    best.progress, best.found
                )]
            }
            Self::Budget { chain, .. } if !chain.is_empty() => {
                vec![format!("the expansion chain is {}", render_chain(chain))]
            }
            Self::UnknownCapture { bound, .. } if bound.is_empty() => vec![
                "this rule binds no capture at all, so the template can only use fixed \
                 text and `#name`"
                    .to_owned(),
            ],
            Self::UnknownCapture { bound, .. } => vec![format!(
                "the captures this rule binds are {}",
                bound
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )],
            Self::UnknownKind {
                name,
                capture: false,
                ..
            } if name.is_empty() => Vec::new(),
            _ => Vec::new(),
        }
    }
}

/// Renders `count` as a number of repetition elements.
fn elements(count: usize) -> String {
    if count == 1 {
        "1 element".to_owned()
    } else {
        format!("{count} elements")
    }
}

/// Renders `count` as a repetition count.
fn times(count: usize) -> String {
    if count == 1 {
        "1 time".to_owned()
    } else {
        format!("{count} times")
    }
}

/// Renders a call chain for the budget note.
///
/// A recursive macro repeats its own name once per level, so a run of the same
/// name collapses into a count; a chain longer than a few steps keeps its ends
/// and hides the middle, because the end nearest the failure is what the reader
/// needs and the first step names the call they wrote.
fn render_chain(chain: &[String]) -> String {
    /// How many steps the note keeps on each side of the ellipsis.
    const SHOWN: usize = 3;
    let mut steps: Vec<String> = Vec::new();
    let mut index = 0;
    while index < chain.len() {
        let name = &chain[index];
        let mut run = 1;
        while index + run < chain.len() && &chain[index + run] == name {
            run += 1;
        }
        steps.push(if run == 1 {
            format!("`{name}`")
        } else {
            format!("`{name}` x{run}")
        });
        index += run;
    }
    if steps.len() > 2 * SHOWN {
        let head = steps[..SHOWN].join(" -> ");
        let tail = steps[steps.len() - SHOWN..].join(" -> ");
        return format!("{head} -> … -> {tail}");
    }
    steps.join(" -> ")
}

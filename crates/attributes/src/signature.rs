//! The call-site signature declared by `@supermacro(signature(...))`.
//!
//! A macro's implementation signature is one parameter bound to the invocation.
//! The call-site signature is the shape a *caller* writes, and it is declared
//! here so the compiler can validate a call before the body runs and an editor
//! can describe it without executing anything.
//!
//! Every kind is decided from tokens alone: matching a call never parses an
//! expression, resolves a type, evaluates a constant, or runs the macro. The
//! body keeps the deep grammar of the tokens it receives; this list is the
//! shallow surface the compiler can promise.
//!
//! The list is a promise, so it is a closed vocabulary. A kind that the
//! compiler cannot decide from tokens would be a promise nobody keeps.

use seal_span::Span;
use seal_symbol::{Interner, Symbol};

pub use seal_ast::SignatureMarker;

/// One kind of call-site parameter.
///
/// The names are the ones a macro author writes; the shapes are what a caller
/// writes for them, and both are used in diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignatureKind {
    /// One expression.
    Expr,
    /// One type.
    Ty,
    /// One pattern.
    Pat,
    /// One identifier.
    Ident,
    /// One path such as `core::cmp::Eq`.
    Path,
    /// One literal of any kind.
    Literal,
    /// One string literal.
    Str,
    /// One string literal the editor reads as a format string.
    ///
    /// The compiler treats it exactly as `str`; the difference is what the
    /// editor knows: the `{name}` holes of the literal select the `field`
    /// parameters written in the same call.
    Format,
    /// One integer literal.
    Int,
    /// One token tree: a group or a single token.
    ///
    /// This is the escape hatch for a macro whose call grammar the kinds do not
    /// model; the macro parses those tokens itself.
    Tokens,
    /// A `name = expression` pair.
    Field,
    /// A `label: expression` pair, such as `target: "db"`.
    Keyword,
}

impl SignatureKind {
    /// Every kind, in the order the documentation lists them.
    pub const ALL: &'static [SignatureKind] = &[
        SignatureKind::Expr,
        SignatureKind::Ty,
        SignatureKind::Pat,
        SignatureKind::Ident,
        SignatureKind::Path,
        SignatureKind::Literal,
        SignatureKind::Str,
        SignatureKind::Format,
        SignatureKind::Int,
        SignatureKind::Tokens,
        SignatureKind::Field,
        SignatureKind::Keyword,
    ];

    /// Returns the name written in the declaration.
    pub fn name(self) -> &'static str {
        match self {
            SignatureKind::Expr => "expr",
            SignatureKind::Ty => "ty",
            SignatureKind::Pat => "pat",
            SignatureKind::Ident => "ident",
            SignatureKind::Path => "path",
            SignatureKind::Literal => "literal",
            SignatureKind::Str => "str",
            SignatureKind::Format => "format",
            SignatureKind::Int => "int",
            SignatureKind::Tokens => "tokens",
            SignatureKind::Field => "field",
            SignatureKind::Keyword => "keyword",
        }
    }

    /// Looks up a kind by the name written in the declaration.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|kind| kind.name() == name)
    }

    /// Returns what a caller writes for this kind, for diagnostics.
    pub fn shape(self) -> &'static str {
        match self {
            SignatureKind::Expr => "one expression",
            SignatureKind::Ty => "one type",
            SignatureKind::Pat => "one pattern",
            SignatureKind::Ident => "one identifier",
            SignatureKind::Path => "one path",
            SignatureKind::Literal => "one literal",
            SignatureKind::Str => "one string literal",
            SignatureKind::Format => "one format string",
            SignatureKind::Int => "one integer literal",
            SignatureKind::Tokens => "one token tree",
            SignatureKind::Field => "a `name = expression` pair",
            SignatureKind::Keyword => "a `label: expression` pair",
        }
    }
}

/// One declared call-site parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureParameter {
    /// The parameter name, which is what the editor shows.
    pub name: Symbol,
    /// The span of the name in the declaration.
    pub name_span: Span,
    /// The kind of value a caller writes.
    pub kind: SignatureKind,
    /// The span of the kind name in the declaration.
    pub kind_span: Span,
    /// How many times a caller may write the parameter.
    pub marker: SignatureMarker,
    /// The span from the name through the marker.
    pub span: Span,
}

impl SignatureParameter {
    /// Returns the parameter as written, such as `args: expr*`.
    ///
    /// The rendered text is what signature help labels the parameter with, so
    /// it spells the marker: a caller reads `*` and `?` exactly as the macro's
    /// author wrote them.
    pub fn label(&self, interner: &Interner) -> String {
        format!(
            "{}: {}{}",
            interner.resolve(self.name),
            self.kind.name(),
            self.marker_text()
        )
    }

    /// Returns the cardinality marker, or the empty string when there is none.
    pub fn marker_text(&self) -> &'static str {
        match self.marker {
            SignatureMarker::Required => "",
            SignatureMarker::Repetition => "*",
            SignatureMarker::Optional => "?",
        }
    }
}

/// The declared call-site shape of one macro.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signature {
    /// The parameters, in the order a caller writes them.
    pub parameters: Vec<SignatureParameter>,
}

impl Signature {
    /// Returns whether the macro declares no parameter at all.
    ///
    /// An empty signature is not the same as an absent one: an empty list means
    /// a call writes nothing, while an absent list means the macro takes raw
    /// tokens and declares no shape.
    pub fn is_empty(&self) -> bool {
        self.parameters.is_empty()
    }

    /// Returns the parameters in one line, such as `message: str, args: expr*`.
    pub fn render(&self, interner: &Interner) -> String {
        self.parameters
            .iter()
            .map(|parameter| parameter.label(interner))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_a_unique_name_and_round_trips() {
        let mut names = SignatureKind::ALL
            .iter()
            .map(|kind| kind.name())
            .collect::<Vec<_>>();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
        for kind in SignatureKind::ALL {
            assert_eq!(SignatureKind::parse(kind.name()), Some(*kind));
        }
    }

    #[test]
    fn every_kind_names_the_shape_a_caller_writes() {
        for kind in SignatureKind::ALL {
            assert!(!kind.shape().is_empty(), "{kind:?}");
        }
        assert_eq!(SignatureKind::Str.shape(), "one string literal");
        assert_eq!(SignatureKind::Field.shape(), "a `name = expression` pair");
        assert_eq!(SignatureKind::Format.shape(), "one format string");
    }

    #[test]
    fn a_kind_is_not_a_language_keyword() {
        assert_eq!(SignatureKind::parse("Expr"), None);
        assert_eq!(SignatureKind::parse(""), None);
        assert_eq!(SignatureKind::parse("tt"), None);
    }

    #[test]
    fn a_parameter_label_spells_its_marker() {
        let interner = Interner::new();
        let parameter = |marker| SignatureParameter {
            name: interner.intern("args"),
            name_span: Span::default(),
            kind: SignatureKind::Expr,
            kind_span: Span::default(),
            marker,
            span: Span::default(),
        };
        assert_eq!(
            parameter(SignatureMarker::Required).label(&interner),
            "args: expr"
        );
        assert_eq!(
            parameter(SignatureMarker::Repetition).label(&interner),
            "args: expr*"
        );
        assert_eq!(
            parameter(SignatureMarker::Optional).label(&interner),
            "args: expr?"
        );
    }

    #[test]
    fn rendering_joins_the_parameters_in_source_order() {
        let interner = Interner::new();
        let parameter = |name: &str, kind, marker| SignatureParameter {
            name: interner.intern(name),
            name_span: Span::default(),
            kind,
            kind_span: Span::default(),
            marker,
            span: Span::default(),
        };
        let signature = Signature {
            parameters: vec![
                parameter("message", SignatureKind::Format, SignatureMarker::Required),
                parameter("args", SignatureKind::Expr, SignatureMarker::Repetition),
            ],
        };
        assert_eq!(signature.render(&interner), "message: format, args: expr*");
        assert!(!signature.is_empty());
        assert!(Signature::default().is_empty());
    }
}

//! Declarative-macro syntax shared by the parser and the expansion engine.
//!
//! A macro definition is stored as token trees, not as typed nodes: its matcher
//! and template are sequences of tokens and groups whose meaning depends on
//! capture kinds and repetition operators, not on the program grammar. The
//! expansion engine compiles these trees into its own matcher; the parser keeps
//! them verbatim so spans and syntax contexts survive.
//!
//! [`MacroKind`] is the position a macro produces, [`CaptureKind`] is the
//! fragment a matcher captures, and [`TokenTree`] is the tree both use. The
//! closed sets match the language specification; adding a variant is a language
//! change, not an implementation detail.

use seal_span::Span;
use seal_symbol::Symbol;

use crate::generics::PathSegment;

/// The syntactic position a macro's expansion occupies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MacroKind {
    /// Produces one expression.
    Expr,
    /// Produces one type.
    Ty,
    /// Produces one pattern.
    Pat,
    /// Produces a statement list.
    Stmt,
    /// Produces an item list.
    Item,
}

impl MacroKind {
    /// Every macro kind, in declaration order.
    pub const ALL: [Self; 5] = [Self::Expr, Self::Ty, Self::Pat, Self::Stmt, Self::Item];

    /// Returns the source spelling of the kind.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Expr => "expr",
            Self::Ty => "ty",
            Self::Pat => "pat",
            Self::Stmt => "stmt",
            Self::Item => "item",
        }
    }

    /// Parses a kind by its source spelling.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "expr" => Self::Expr,
            "ty" => Self::Ty,
            "pat" => Self::Pat,
            "stmt" => Self::Stmt,
            "item" => Self::Item,
            _ => return None,
        })
    }

    /// Returns `true` for the kinds that produce a braced item or statement
    /// list rather than a single expression, type, or pattern.
    #[inline]
    pub const fn is_list(self) -> bool {
        matches!(self, Self::Stmt | Self::Item)
    }
}

/// The fragment grammar a matcher capture accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CaptureKind {
    /// One expression.
    Expr,
    /// One type.
    Ty,
    /// One pattern.
    Pat,
    /// One path.
    Path,
    /// One non-keyword identifier.
    Ident,
    /// One literal token.
    Literal,
    /// One braced block.
    Block,
    /// One item.
    Item,
    /// One statement.
    Stmt,
    /// One attribute.
    Attr,
    /// One visibility modifier.
    Vis,
    /// One token tree.
    Tt,
}

impl CaptureKind {
    /// Every capture kind, in declaration order.
    pub const ALL: [Self; 12] = [
        Self::Expr,
        Self::Ty,
        Self::Pat,
        Self::Path,
        Self::Ident,
        Self::Literal,
        Self::Block,
        Self::Item,
        Self::Stmt,
        Self::Attr,
        Self::Vis,
        Self::Tt,
    ];

    /// Returns the source spelling of the kind.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Expr => "expr",
            Self::Ty => "ty",
            Self::Pat => "pat",
            Self::Path => "path",
            Self::Ident => "ident",
            Self::Literal => "literal",
            Self::Block => "block",
            Self::Item => "item",
            Self::Stmt => "stmt",
            Self::Attr => "attr",
            Self::Vis => "vis",
            Self::Tt => "tt",
        }
    }

    /// Parses a capture kind by its source spelling.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "expr" => Self::Expr,
            "ty" => Self::Ty,
            "pat" => Self::Pat,
            "path" => Self::Path,
            "ident" => Self::Ident,
            "literal" => Self::Literal,
            "block" => Self::Block,
            "item" => Self::Item,
            "stmt" => Self::Stmt,
            "attr" => Self::Attr,
            "vis" => Self::Vis,
            "tt" => Self::Tt,
            _ => return None,
        })
    }

    /// Returns `true` when the extent of a match is known without parsing: one
    /// token, one tree, or one self-delimiting construct.
    ///
    /// Two adjacent captures are legal only when the first one is self
    /// delimiting, because otherwise the engine cannot tell where it ends.
    #[inline]
    pub const fn is_self_delimiting(self) -> bool {
        matches!(
            self,
            Self::Ident
                | Self::Literal
                | Self::Vis
                | Self::Tt
                | Self::Block
                | Self::Item
                | Self::Stmt
        )
    }

    /// Returns the macro kind a bare capture produces, when it has one.
    ///
    /// `Expr`, `Ty`, and `Pat` captures parse in the same grammar as the
    /// corresponding output kind; list and auxiliary kinds do not.
    #[inline]
    pub const fn as_macro_kind(self) -> Option<MacroKind> {
        match self {
            Self::Expr => Some(MacroKind::Expr),
            Self::Ty => Some(MacroKind::Ty),
            Self::Pat => Some(MacroKind::Pat),
            _ => None,
        }
    }
}

/// One of the three delimiter pairs a token tree group can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Delimiter {
    /// `( ... )`
    Paren,
    /// `[ ... ]`
    Bracket,
    /// `{ ... }`
    Brace,
}

impl Delimiter {
    /// Every delimiter, in declaration order.
    pub const ALL: [Self; 3] = [Self::Paren, Self::Bracket, Self::Brace];

    /// Returns the opening spelling.
    #[inline]
    pub const fn open(self) -> &'static str {
        match self {
            Self::Paren => "(",
            Self::Bracket => "[",
            Self::Brace => "{",
        }
    }

    /// Returns the closing spelling.
    #[inline]
    pub const fn close(self) -> &'static str {
        match self {
            Self::Paren => ")",
            Self::Bracket => "]",
            Self::Brace => "}",
        }
    }
}

/// A token or a delimiter-matched group of token trees.
///
/// An empty group is one tree, exactly like a single token. Groups own their
/// children through a `Vec`, so the tree is a plain value: no arena, no
/// recursion through `Box`, and `Clone` is a deep copy.
#[derive(Clone, Debug, PartialEq)]
pub enum TokenTree {
    /// One token.
    Token(seal_lexer::Token),
    /// A delimited group, with both delimiter tokens kept for exact spans and
    /// contexts.
    Group {
        /// Which delimiter pair encloses the group.
        delimiter: Delimiter,
        /// The opening delimiter token.
        open: seal_lexer::Token,
        /// The closing delimiter token.
        close: seal_lexer::Token,
        /// The trees between the delimiters.
        tokens: Vec<TokenTree>,
    },
}

impl TokenTree {
    /// Returns the span of the tree; a group covers both delimiters.
    #[inline]
    pub fn span(&self) -> Span {
        match self {
            Self::Token(token) => token.span,
            Self::Group { open, close, .. } => open.span.cover(close.span),
        }
    }

    /// Returns `true` for a group.
    #[inline]
    pub const fn is_group(&self) -> bool {
        matches!(self, Self::Group { .. })
    }
}

/// A path parsed on its own, outside a larger expression or type.
///
/// The parser's [`crate::TypePath`] only holds one segment because ordinary code
/// writes qualified types through `TypeKind::PathMulti`. A fragment has no
/// enclosing node, so it needs a self-contained form with the root, an optional
/// leading `::`, and every following segment.
#[derive(Clone, Debug, PartialEq)]
pub struct PathFragment {
    /// Whether the path starts with `::`.
    pub absolute: bool,
    /// Span of the leading `::`, when present.
    pub absolute_span: Span,
    /// The first segment.
    pub root: Symbol,
    /// Span of the first segment.
    pub root_span: Span,
    /// Generic arguments on the first segment.
    pub args: Option<crate::GenericArgs>,
    /// Every following segment, in source order.
    pub segments: Vec<PathSegment>,
    /// The whole path.
    pub span: Span,
}

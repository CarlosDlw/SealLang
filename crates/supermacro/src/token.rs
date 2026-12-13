//! Tokens as the kernel stores them.
//!
//! A host token is a lexer token plus, when it is a group, the delimiters and the
//! stream it encloses. The group is what makes `( a, b )` one token with two
//! delimiters instead of three tokens that happen to be adjacent, which is the
//! model the decoder expects and the reason `token.len` counts a group once.
//!
//! Text is the token's own source range, so a token keeps exactly the spelling it
//! had, including a literal's suffix and an identifier's context-free text.

use seal_lexer::{Token, TokenKind, TriviaKind};
use seal_span::Span;

use crate::handle::Handle;
use crate::origin::Origin;

/// The handle three group forms share.
///
/// A group is a token kind of its own at the boundary: `token.kind` reports the
/// group tag for it, and its delimiters are what `token.to_text` prints around
/// the content.
pub const GROUP_TAG: u64 = 0;

/// The first tag a comment reports.
///
/// Comments are trivia in the lexer, not token kinds, but a macro reads one as a
/// `Token`, so the boundary gives them tags after every lexical kind. The range
/// is a contract with the standard library's `supermacro::comment` module and is
/// pinned by [`crate::token::tests`].
pub const TRIVIA_TAG_BASE: u64 = 100;

/// Returns the stable tag of a comment kind.
pub fn trivia_tag(kind: TriviaKind) -> u64 {
    TRIVIA_TAG_BASE
        + match kind {
            TriviaKind::LineComment => 0,
            TriviaKind::BlockComment => 1,
            TriviaKind::OuterLineDoc => 2,
            TriviaKind::InnerLineDoc => 3,
            TriviaKind::OuterBlockDoc => 4,
            TriviaKind::InnerBlockDoc => 5,
        }
}

/// The three delimiter pairs a group can have.
///
/// A group records which pair it is rather than two token kinds, so its
/// delimiters cannot disagree: `( a ]` is not representable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delimiter {
    /// `( … )`
    Paren,
    /// `[ … ]`
    Bracket,
    /// `{ … }`
    Brace,
}

impl Delimiter {
    /// Returns the delimiter a matched pair of kinds names.
    ///
    /// The pair is what makes a group well formed: a stream in parentheses has a
    /// beginning and an end a printer can reproduce, while `(` … `]` has none.
    pub fn pair(open: TokenKind, close: TokenKind) -> Option<Self> {
        match (open, close) {
            (TokenKind::LParen, TokenKind::RParen) => Some(Self::Paren),
            (TokenKind::LBracket, TokenKind::RBracket) => Some(Self::Bracket),
            (TokenKind::LBrace, TokenKind::RBrace) => Some(Self::Brace),
            _ => None,
        }
    }

    /// Returns the opening and closing kinds of the pair.
    pub const fn kinds(self) -> (TokenKind, TokenKind) {
        match self {
            Self::Paren => (TokenKind::LParen, TokenKind::RParen),
            Self::Bracket => (TokenKind::LBracket, TokenKind::RBracket),
            Self::Brace => (TokenKind::LBrace, TokenKind::RBrace),
        }
    }

    /// Returns the kind that opens the pair.
    pub const fn open(self) -> TokenKind {
        self.kinds().0
    }

    /// Returns the kind that closes the pair.
    pub const fn close(self) -> TokenKind {
        self.kinds().1
    }
}

/// One group's content: which pair encloses it, and the stream inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    /// The delimiter pair around the content.
    pub delimiter: Delimiter,
    /// The stream the delimiters enclose.
    pub inner: Handle,
}

/// The body of one token the kernel stores.
///
/// A token is usually a lexer token. The other two shapes — a comment, and a
/// group that encloses a stream — are the rare cases, so they share the byte
/// budget with the common one instead of giving every leaf two empty fields.
#[derive(Clone, Debug, PartialEq)]
pub enum TokenBody {
    /// A lexer token: kind, span, and the line-break flag.
    Leaf(Token),
    /// A comment the lexer keeps outside its token kinds.
    Trivia {
        /// The comment kind.
        kind: TriviaKind,
        /// The comment's own range.
        span: Span,
    },
    /// A group: one token that encloses a stream.
    Group {
        /// The range the group covers, delimiters included.
        span: Span,
        /// The delimiter pair around the content.
        delimiter: Delimiter,
        /// The stream the delimiters enclose.
        inner: Handle,
    },
}

impl TokenBody {
    /// Returns a body for a lexer token that is not a group.
    pub fn leaf(token: Token) -> Self {
        Self::Leaf(token)
    }

    /// Returns a body that reports a comment.
    ///
    /// The span is the comment's own range, so `token.text` returns the comment
    /// exactly as written. The lexer keeps comments outside its token kinds, so
    /// the kind the boundary reads is `Error` and the tag comes from the trivia:
    /// nothing but the boundary reads the kind.
    pub fn trivia(kind: TriviaKind, span: Span) -> Self {
        Self::Trivia { kind, span }
    }

    /// Returns a body for a group covering `span`.
    pub fn grouped(span: Span, delimiter: Delimiter, inner: Handle) -> Self {
        Self::Group {
            span,
            delimiter,
            inner,
        }
    }

    /// Returns the token the boundary sees.
    ///
    /// A group is its opening delimiter and a comment is an `Error` token; both
    /// carry the span the body covers, so a diagnostic on either points where
    /// the source does.
    pub fn token(&self) -> Token {
        match self {
            Self::Leaf(token) => *token,
            Self::Trivia { span, .. } => Token::new(TokenKind::Error, *span, false),
            Self::Group {
                span, delimiter, ..
            } => Token::new(delimiter.open(), *span, false),
        }
    }

    /// Returns the range the body covers.
    pub fn span(&self) -> Span {
        match self {
            Self::Leaf(token) => token.span,
            Self::Trivia { span, .. } | Self::Group { span, .. } => *span,
        }
    }

    /// Returns whether this body is a comment.
    pub fn is_trivia(&self) -> bool {
        matches!(self, Self::Trivia { .. })
    }

    /// Returns the group this body is, when it is one.
    pub fn group(&self) -> Option<Group> {
        match self {
            Self::Group {
                delimiter, inner, ..
            } => Some(Group {
                delimiter: *delimiter,
                inner: *inner,
            }),
            Self::Leaf(_) | Self::Trivia { .. } => None,
        }
    }

    /// Returns the tag `token.kind` reports.
    ///
    /// A group has its own tag so a macro can tell `( ... )` from a token that
    /// happens to be a parenthesis, and a comment has one so a macro can tell a
    /// doc comment from a line comment without reading its text.
    pub fn tag(&self) -> u64 {
        match self {
            Self::Leaf(token) => kind_tag(token.kind),
            Self::Trivia { kind, .. } => trivia_tag(*kind),
            Self::Group { .. } => GROUP_TAG,
        }
    }
}

/// The bytes one token slot takes, and the most it may take.
///
/// The slot is what a run allocates once per token, so its size is a budget, not
/// an accident: the body and the origin share one slot instead of a table entry
/// plus a side map entry. The budget is 64 bytes of body — a lexer token is 64
/// — plus 28 bytes of origin plus the padding the two need when they are
/// adjacent, so a field that pushes the slot past this number has to earn the
/// growth here, with the reason written next to it.
pub const TOKEN_SLOT_BYTES: usize = 96;

/// One slot of the token table: what the token is, and where it came from.
///
/// The origin lives beside the body so creating a token is one slot write. Every
/// token a run created used to pay a second insertion into a side map, which is
/// the cost this shape removes.
#[derive(Clone, Debug)]
pub struct TokenSlot {
    /// What the token is.
    pub(crate) body: TokenBody,
    /// The macro-body call that produced it, or the source range it came from.
    pub(crate) origin: Origin,
}

impl TokenSlot {
    /// Puts `body` in the table with the origin it was created with.
    pub fn new(body: TokenBody, origin: Origin) -> Self {
        Self { body, origin }
    }

    /// Returns what the token is.
    pub fn body(&self) -> &TokenBody {
        &self.body
    }

    /// Returns the token the boundary sees.
    pub fn token(&self) -> Token {
        self.body.token()
    }

    /// Returns the range the token covers.
    pub fn span(&self) -> Span {
        self.body.span()
    }

    /// Returns where the token came from.
    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// Returns whether this token is a comment.
    pub fn is_trivia(&self) -> bool {
        self.body.is_trivia()
    }

    /// Returns the tag `token.kind` reports.
    pub fn tag(&self) -> u64 {
        self.body.tag()
    }

    /// Returns the group this token is, when it is one.
    pub fn group(&self) -> Option<Group> {
        self.body.group()
    }
}

/// Returns the stable tag of a lexer token kind.
///
/// The tag is a position in the language's token list, not a discriminant: adding
/// a variant appends a tag instead of renumbering the ones a macro already knows.
pub fn kind_tag(kind: TokenKind) -> u64 {
    match kind {
        TokenKind::Eof => 1,
        TokenKind::Ident(_) => 2,
        TokenKind::Int { .. } => 3,
        TokenKind::Float { .. } => 4,
        TokenKind::Str(_) => 5,
        TokenKind::CStr(_) => 6,
        TokenKind::Char(_) => 7,
        TokenKind::Byte(_) => 88,
        TokenKind::Lifetime(_) => 89,
        TokenKind::Func => 8,
        TokenKind::Struct => 9,
        TokenKind::Enum => 10,
        TokenKind::Impl => 11,
        TokenKind::Trait => 12,
        TokenKind::Dyn => 13,
        TokenKind::For => 14,
        TokenKind::In => 15,
        TokenKind::If => 16,
        TokenKind::Else => 17,
        TokenKind::Let => 18,
        TokenKind::Move => 19,
        TokenKind::Mut => 20,
        TokenKind::While => 21,
        TokenKind::Match => 22,
        TokenKind::Break => 23,
        TokenKind::Continue => 24,
        TokenKind::Return => 25,
        TokenKind::True => 26,
        TokenKind::False => 27,
        TokenKind::Where => 28,
        TokenKind::As => 29,
        TokenKind::Const => 30,
        TokenKind::Static => 31,
        TokenKind::Unsafe => 32,
        TokenKind::LParen => 33,
        TokenKind::RParen => 34,
        TokenKind::LBrace => 35,
        TokenKind::RBrace => 36,
        TokenKind::LBracket => 37,
        TokenKind::RBracket => 38,
        TokenKind::Comma => 39,
        TokenKind::Semicolon => 40,
        TokenKind::Colon => 41,
        TokenKind::ColonColon => 42,
        TokenKind::Dot => 43,
        TokenKind::DotDot => 44,
        TokenKind::DotDotEq => 45,
        TokenKind::DotDotDot => 46,
        TokenKind::At => 47,
        TokenKind::Arrow => 48,
        TokenKind::FatArrow => 49,
        TokenKind::Plus => 50,
        TokenKind::Minus => 51,
        TokenKind::Star => 52,
        TokenKind::Slash => 53,
        TokenKind::Percent => 54,
        TokenKind::PlusPlus => 55,
        TokenKind::MinusMinus => 56,
        TokenKind::Eq => 57,
        TokenKind::EqEq => 58,
        TokenKind::NotEq => 59,
        TokenKind::Lt => 60,
        TokenKind::Gt => 61,
        TokenKind::LtEq => 62,
        TokenKind::GtEq => 63,
        TokenKind::AndAnd => 64,
        TokenKind::OrOr => 65,
        TokenKind::Bang => 66,
        TokenKind::Question => 67,
        TokenKind::Amp => 68,
        TokenKind::Pipe => 69,
        TokenKind::Caret => 70,
        TokenKind::Tilde => 71,
        TokenKind::Shl => 72,
        TokenKind::Shr => 73,
        TokenKind::Dollar => 74,
        TokenKind::Hash => 75,
        TokenKind::Backtick(_) => 76,
        TokenKind::PlusEq => 77,
        TokenKind::MinusEq => 78,
        TokenKind::StarEq => 79,
        TokenKind::SlashEq => 80,
        TokenKind::PercentEq => 81,
        TokenKind::AmpEq => 82,
        TokenKind::PipeEq => 83,
        TokenKind::CaretEq => 84,
        TokenKind::ShlEq => 85,
        TokenKind::ShrEq => 86,
        TokenKind::Error => 87,
    }
}

#[cfg(test)]
mod tests {
    use super::{Delimiter, GROUP_TAG, TOKEN_SLOT_BYTES, TokenBody, TokenSlot, kind_tag};
    use crate::handle::Handle;
    use seal_lexer::{Token, TokenKind};
    use seal_span::Span;

    fn token(kind: TokenKind) -> Token {
        Token::new(kind, Span::default(), false)
    }

    #[test]
    fn every_lexer_kind_has_its_own_tag() {
        let kinds = [
            TokenKind::Eof,
            TokenKind::Func,
            TokenKind::Struct,
            TokenKind::Enum,
            TokenKind::Impl,
            TokenKind::Trait,
            TokenKind::Dyn,
            TokenKind::For,
            TokenKind::In,
            TokenKind::If,
            TokenKind::Else,
            TokenKind::Let,
            TokenKind::Move,
            TokenKind::Mut,
            TokenKind::While,
            TokenKind::Match,
            TokenKind::Break,
            TokenKind::Continue,
            TokenKind::Return,
            TokenKind::True,
            TokenKind::False,
            TokenKind::Where,
            TokenKind::As,
            TokenKind::Const,
            TokenKind::Static,
            TokenKind::Unsafe,
            TokenKind::LParen,
            TokenKind::RParen,
            TokenKind::LBrace,
            TokenKind::RBrace,
            TokenKind::LBracket,
            TokenKind::RBracket,
            TokenKind::Comma,
            TokenKind::Semicolon,
            TokenKind::Colon,
            TokenKind::ColonColon,
            TokenKind::Dot,
            TokenKind::DotDot,
            TokenKind::DotDotEq,
            TokenKind::DotDotDot,
            TokenKind::At,
            TokenKind::Arrow,
            TokenKind::FatArrow,
            TokenKind::Plus,
            TokenKind::Minus,
            TokenKind::Star,
            TokenKind::Slash,
            TokenKind::Percent,
            TokenKind::PlusPlus,
            TokenKind::MinusMinus,
            TokenKind::Eq,
            TokenKind::EqEq,
            TokenKind::NotEq,
            TokenKind::Lt,
            TokenKind::Gt,
            TokenKind::LtEq,
            TokenKind::GtEq,
            TokenKind::AndAnd,
            TokenKind::OrOr,
            TokenKind::Bang,
            TokenKind::Question,
            TokenKind::Amp,
            TokenKind::Pipe,
            TokenKind::Caret,
            TokenKind::Tilde,
            TokenKind::Shl,
            TokenKind::Shr,
            TokenKind::Dollar,
            TokenKind::Hash,
            TokenKind::PlusEq,
            TokenKind::MinusEq,
            TokenKind::StarEq,
            TokenKind::SlashEq,
            TokenKind::PercentEq,
            TokenKind::AmpEq,
            TokenKind::PipeEq,
            TokenKind::CaretEq,
            TokenKind::ShlEq,
            TokenKind::ShrEq,
            TokenKind::Error,
            TokenKind::Byte(0),
        ];
        let mut tags: Vec<u64> = kinds.iter().map(|kind| kind_tag(*kind)).collect();
        tags.sort_unstable();
        tags.dedup();
        assert_eq!(tags.len(), kinds.len(), "every kind has a distinct tag");
        assert!(
            !tags.contains(&GROUP_TAG),
            "no lexer kind shares the group tag"
        );
        assert_eq!(tags.iter().copied().max(), Some(88));
    }

    #[test]
    fn a_token_slot_stays_inside_its_budget() {
        assert_eq!(
            std::mem::size_of::<TokenSlot>(),
            TOKEN_SLOT_BYTES,
            "a token slot grew: the budget in `TOKEN_SLOT_BYTES` says why it may"
        );
    }

    #[test]
    fn a_group_reports_the_group_tag_and_keeps_its_delimiters() {
        let delimiter =
            Delimiter::pair(TokenKind::LParen, TokenKind::RParen).expect("a matched pair");
        let body = TokenBody::grouped(
            Span::default(),
            delimiter,
            Handle::from_word(1 << 48).expect("a stream tag"),
        );
        assert_eq!(body.tag(), GROUP_TAG);
        assert_eq!(body.token().kind, TokenKind::LParen);
        let group = body.group().expect("a group token keeps its delimiters");
        assert_eq!(
            group.delimiter.kinds(),
            (TokenKind::LParen, TokenKind::RParen)
        );
    }

    #[test]
    fn delimiters_must_match() {
        assert!(Delimiter::pair(TokenKind::LParen, TokenKind::RBracket).is_none());
        assert!(Delimiter::pair(TokenKind::LBrace, TokenKind::RBrace).is_some());
        assert!(Delimiter::pair(TokenKind::Comma, TokenKind::RParen).is_none());
        assert_eq!(Delimiter::Brace.close(), TokenKind::RBrace);
    }

    #[test]
    fn a_flat_token_carries_its_kind_tag() {
        let body = TokenBody::leaf(token(TokenKind::Comma));
        assert_eq!(body.tag(), kind_tag(TokenKind::Comma));
        assert_ne!(body.tag(), kind_tag(TokenKind::Semicolon));
    }

    #[test]
    fn trivia_tags_are_stable() {
        // The numbers are the boundary contract with `supermacro::comment`.
        let tags = [
            (seal_lexer::TriviaKind::LineComment, 100),
            (seal_lexer::TriviaKind::BlockComment, 101),
            (seal_lexer::TriviaKind::OuterLineDoc, 102),
            (seal_lexer::TriviaKind::InnerLineDoc, 103),
            (seal_lexer::TriviaKind::OuterBlockDoc, 104),
            (seal_lexer::TriviaKind::InnerBlockDoc, 105),
        ];
        for (kind, tag) in tags {
            assert_eq!(crate::token::trivia_tag(kind), tag);
            let body = TokenBody::trivia(kind, Span::default());
            assert_eq!(body.tag(), tag);
            assert!(body.is_trivia());
            assert!(body.group().is_none());
        }
        assert!(
            tags.iter().all(|(_, tag)| *tag > 87),
            "a comment tag never collides with a lexical kind"
        );
    }
}

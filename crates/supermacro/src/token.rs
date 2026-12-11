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

use crate::handle::Handle;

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

/// One group: its delimiters and the stream they enclose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Group {
    /// The opening delimiter's kind.
    pub open: TokenKind,
    /// The closing delimiter's kind.
    pub close: TokenKind,
    /// The stream the delimiters enclose.
    pub inner: Handle,
}

impl Group {
    /// Returns the delimiters of a pair of token kinds, if they match.
    ///
    /// The pair is what makes a group well formed: a stream in parentheses has a
    /// beginning and an end a printer can reproduce, while `(` … `]` has none.
    pub fn of(open: TokenKind, close: TokenKind) -> Option<(TokenKind, TokenKind)> {
        let matches = matches!(
            (open, close),
            (TokenKind::LParen, TokenKind::RParen)
                | (TokenKind::LBracket, TokenKind::RBracket)
                | (TokenKind::LBrace, TokenKind::RBrace)
        );
        matches.then_some((open, close))
    }
}

/// One token inside the kernel.
#[derive(Clone, Debug, PartialEq)]
pub struct HostToken {
    /// The token itself: kind, span, and the line-break flag.
    pub token: Token,
    /// The delimiters and content, when this token is a group.
    pub group: Option<Group>,
    /// The comment kind, when this token is trivia rather than source.
    pub trivia: Option<TriviaKind>,
}

impl HostToken {
    /// Creates a token that is not a group.
    pub fn plain(token: Token) -> Self {
        Self {
            token,
            group: None,
            trivia: None,
        }
    }

    /// Creates a group token covering `span`.
    pub fn group(span: Token, group: Group) -> Self {
        Self {
            token: span,
            group: Some(group),
            trivia: None,
        }
    }

    /// Creates a token that reports a comment.
    ///
    /// The span is the comment's own range, so `token.text` returns the comment
    /// exactly as written. The lexer keeps comments outside its token kinds, so
    /// the token's kind is `Error` and the tag comes from the trivia, not from
    /// it: nothing but the boundary reads the kind.
    pub fn trivia(kind: TriviaKind, span: seal_span::Span) -> Self {
        Self {
            token: Token::new(TokenKind::Error, span, false),
            group: None,
            trivia: Some(kind),
        }
    }

    /// Returns whether this token is a comment.
    pub fn is_trivia(&self) -> bool {
        self.trivia.is_some()
    }

    /// Returns the tag `token.kind` reports.
    ///
    /// A group has its own tag so a macro can tell `( ... )` from a token that
    /// happens to be a parenthesis, and a comment has one so a macro can tell a
    /// doc comment from a line comment without reading its text.
    pub fn tag(&self) -> u64 {
        if let Some(kind) = self.trivia {
            return trivia_tag(kind);
        }
        match self.group {
            Some(_) => GROUP_TAG,
            None => kind_tag(self.token.kind),
        }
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
    use super::{GROUP_TAG, Group, HostToken, kind_tag};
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
    fn a_group_reports_the_group_tag_and_keeps_its_delimiters() {
        let (open, close) =
            Group::of(TokenKind::LParen, TokenKind::RParen).expect("a matched pair");
        let host = HostToken::group(
            token(TokenKind::LParen),
            Group {
                open,
                close,
                inner: Handle::from_word(1 << 48).expect("a stream tag"),
            },
        );
        assert_eq!(host.tag(), GROUP_TAG);
        let group = host.group.expect("a group token keeps its delimiters");
        assert_eq!(
            (group.open, group.close),
            (TokenKind::LParen, TokenKind::RParen)
        );
    }

    #[test]
    fn delimiters_must_match() {
        assert!(Group::of(TokenKind::LParen, TokenKind::RBracket).is_none());
        assert!(Group::of(TokenKind::LBrace, TokenKind::RBrace).is_some());
        assert!(Group::of(TokenKind::Comma, TokenKind::RParen).is_none());
    }

    #[test]
    fn a_flat_token_carries_its_kind_tag() {
        let host = HostToken::plain(token(TokenKind::Comma));
        assert_eq!(host.tag(), kind_tag(TokenKind::Comma));
        assert_ne!(host.tag(), kind_tag(TokenKind::Semicolon));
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
            let host = HostToken::trivia(kind, Span::default());
            assert_eq!(host.tag(), tag);
            assert!(host.is_trivia());
            assert!(host.group.is_none());
        }
        assert!(
            tags.iter().all(|(_, tag)| *tag > 87),
            "a comment tag never collides with a lexical kind"
        );
    }
}

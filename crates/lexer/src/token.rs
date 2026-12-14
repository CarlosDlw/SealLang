//! Tokens, trivia, and literal metadata.
//!
//! A [`Token`] is a kind, a span, and a syntax context; everything else about the
//! lexeme lives in the kind or in the source text. Identifiers and string
//! literals are interned, so the token stays `Copy` and cheap to move.
//!
//! The lexer always produces [`SyntaxContextId::ROOT`]: a context records which
//! macro expansion produced a token, and no expansion has run yet. Macro
//! expansion rewrites contexts on the tokens it emits and leaves captured tokens
//! untouched.

use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};

/// The base of an integer literal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericBase {
    /// `0b1010`
    Binary,
    /// `0o755`
    Octal,
    /// `42`
    Decimal,
    /// `0xFF`
    Hexadecimal,
}

impl NumericBase {
    /// Returns the radix used to parse digits written in this base.
    #[inline]
    pub const fn radix(self) -> u32 {
        match self {
            Self::Binary => 2,
            Self::Octal => 8,
            Self::Decimal => 10,
            Self::Hexadecimal => 16,
        }
    }
}

/// A numeric type suffix written on a literal.
///
/// The lexer validates the spelling; whether the value fits the suffix is
/// checked later, when the literal's type is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericSuffix {
    /// `i8`
    I8,
    /// `i16`
    I16,
    /// `i32`
    I32,
    /// `i64`
    I64,
    /// `i128`
    I128,
    /// `isize`
    Isize,
    /// `u8`
    U8,
    /// `u16`
    U16,
    /// `u32`
    U32,
    /// `u64`
    U64,
    /// `u128`
    U128,
    /// `usize`
    Usize,
    /// `f32`
    F32,
    /// `f64`
    F64,
}

impl NumericSuffix {
    /// Returns the source spelling of the suffix.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
            Self::Isize => "isize",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::U128 => "u128",
            Self::Usize => "usize",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    /// Parses a suffix by its source spelling.
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "i128" => Self::I128,
            "isize" => Self::Isize,
            "u8" => Self::U8,
            "u16" => Self::U16,
            "u32" => Self::U32,
            "u64" => Self::U64,
            "u128" => Self::U128,
            "usize" => Self::Usize,
            "f32" => Self::F32,
            "f64" => Self::F64,
            _ => return None,
        })
    }

    /// Returns `true` for `f32` and `f64`.
    #[inline]
    pub const fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    /// Returns `true` for the integer suffixes.
    #[inline]
    pub const fn is_integer(self) -> bool {
        !self.is_float()
    }
}

/// The lexical form of a token.
///
/// Keywords are separate kinds rather than identifiers with a flag, so the
/// parser cannot accidentally treat `func` as a name. Everything that needs the
/// source text (operators, punctuation, keywords) is recoverable from the span.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TokenKind {
    /// End of the file. Always the last token, with an empty span.
    Eof,

    /// An identifier, interned.
    Ident(Symbol),

    /// A region name, written `'a`, `'_`, or `'static`.
    ///
    /// The symbol is the name without the leading `'`. A `'` that closes a
    /// character literal stays part of [`TokenKind::Char`]: the scanner only
    /// produces this token when the identifier is not followed by another `'`, so
    /// `'a'` is a character and `'a` is a region.
    Lifetime(Symbol),

    /// An integer literal and its optional suffix.
    Int {
        /// Value of the digits, ignoring separators.
        value: u128,
        /// Base written in the source.
        base: NumericBase,
        /// Type suffix, if any.
        suffix: Option<NumericSuffix>,
    },

    /// A floating-point literal and its optional suffix.
    Float {
        /// Correctly rounded value of the literal.
        value: f64,
        /// Type suffix, if any.
        suffix: Option<NumericSuffix>,
    },

    /// A string literal; the symbol holds the unescaped contents.
    Str(Symbol),

    /// A C string literal; the symbol holds the unescaped contents.
    ///
    /// The lexer rejects an interior NUL, and code generation appends the
    /// terminator.
    CStr(Symbol),

    /// A character literal.
    Char(char),

    /// A byte literal, written `b'x'`.
    ///
    /// The value is the cooked byte. Unlike a character literal, only one byte
    /// is allowed, `\xNN` covers the full `0x00..=0xFF` range, and a raw source
    /// character must be ASCII.
    Byte(u8),

    /// `func`
    Func,
    /// `struct`
    Struct,
    /// `enum`
    Enum,
    /// `impl`
    Impl,
    /// `trait`
    Trait,
    /// `dyn`
    Dyn,
    /// `for`
    For,
    /// `in`
    In,
    /// `if`
    If,
    /// `else`
    Else,
    /// `let`
    Let,
    /// `move`
    ///
    /// A closure modifier, never an identifier. Reserving it keeps
    /// `move |x| ...` unambiguous with the bitwise-or operator.
    Move,
    /// `mut`
    Mut,
    /// `while`
    While,
    /// `match`
    Match,
    /// `break`
    Break,
    /// `continue`
    Continue,
    /// `return`
    Return,
    /// `true`
    True,
    /// `false`
    False,
    /// `where`
    Where,
    /// `as`
    As,
    /// `const`
    Const,
    /// `static`
    Static,
    /// `unsafe`
    Unsafe,

    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// `[`
    LBracket,
    /// `]`
    RBracket,

    /// `,`
    Comma,
    /// `;`
    Semicolon,
    /// `:`
    Colon,
    /// `::`
    ColonColon,
    /// `.`
    Dot,
    /// `..`
    DotDot,
    /// `..=`
    DotDotEq,
    /// `...`
    DotDotDot,
    /// `@`
    At,
    /// `->`
    Arrow,
    /// `=>`
    FatArrow,

    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `*`
    Star,
    /// `/`
    Slash,
    /// `%`
    Percent,

    /// `++`
    PlusPlus,
    /// `--`
    MinusMinus,

    /// `=`
    Eq,
    /// `==`
    EqEq,
    /// `!=`
    NotEq,
    /// `<`
    Lt,
    /// `>`
    Gt,
    /// `<=`
    LtEq,
    /// `>=`
    GtEq,

    /// `&&`
    AndAnd,
    /// `||`
    OrOr,
    /// `!`
    Bang,
    /// `?`
    ///
    /// The parser accepts this token in bound position, where it introduces
    /// the relaxed `?Sized` bound. It is not part of an expression grammar yet.
    Question,

    /// `&`
    Amp,
    /// `|`
    Pipe,
    /// `^`
    Caret,
    /// `~`
    Tilde,
    /// `<<`
    Shl,
    /// `>>`
    Shr,

    /// `$`
    ///
    /// Starts a macro capture or repetition inside a macro rule. Outside a rule
    /// the parser rejects it with `E1018`.
    Dollar,
    /// `#`
    ///
    /// Escapes one caller name inside a macro template. Outside a template the
    /// parser rejects it with `E1019`.
    Hash,
    /// A backtick-delimited identifier template, with its inner text interned.
    ///
    /// The token covers both delimiters. The expansion engine splits the inner
    /// text into fixed parts and `$ident` holes; the lexer only validates that
    /// the template is closed on its own line.
    Backtick(Symbol),

    /// `+=`
    PlusEq,
    /// `-=`
    MinusEq,
    /// `*=`
    StarEq,
    /// `/=`
    SlashEq,
    /// `%=`
    PercentEq,
    /// `&=`
    AmpEq,
    /// `|=`
    PipeEq,
    /// `^=`
    CaretEq,
    /// `<<=`
    ShlEq,
    /// `>>=`
    ShrEq,

    /// A token that produced a diagnostic.
    ///
    /// The span covers the malformed input. The parser treats this kind as a
    /// recovery point; because the driver stops after errors, it never reaches
    /// semantic analysis.
    Error,
}

impl TokenKind {
    /// Returns `true` when this token can separate repetition elements.
    ///
    /// A separator is one punctuation token. Delimiters and the repetition
    /// operators have syntactic meaning of their own, and `$`, `#`, and a
    /// backtick start a capture or a template form, so none of them can be a
    /// separator.
    pub fn is_separator(self) -> bool {
        let Some(text) = self.spelling() else {
            return false;
        };
        if text
            .chars()
            .next()
            .is_none_or(|first| first.is_ascii_alphanumeric() || first == '_')
        {
            return false;
        }
        !matches!(
            self,
            Self::LParen
                | Self::RParen
                | Self::LBracket
                | Self::RBracket
                | Self::LBrace
                | Self::RBrace
                | Self::Star
                | Self::Plus
                | Self::Question
                | Self::PlusPlus
                | Self::MinusMinus
                | Self::Dollar
                | Self::Hash
                | Self::Backtick(_)
                | Self::Eof
                | Self::Error
        )
    }

    /// Returns the source spelling of a fixed token, or `None` for a token whose
    /// text depends on the literal or the symbol it carries.
    ///
    /// One table serves every phase that quotes a token in a message, so a
    /// keyword or a punctuation mark is spelled in exactly one way.
    pub const fn spelling(self) -> Option<&'static str> {
        Some(match self {
            Self::Func => "func",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Impl => "impl",
            Self::Trait => "trait",
            Self::Dyn => "dyn",
            Self::For => "for",
            Self::In => "in",
            Self::If => "if",
            Self::Else => "else",
            Self::Let => "let",
            Self::Move => "move",
            Self::Mut => "mut",
            Self::While => "while",
            Self::Match => "match",
            Self::Break => "break",
            Self::Continue => "continue",
            Self::Return => "return",
            Self::True => "true",
            Self::False => "false",
            Self::Where => "where",
            Self::As => "as",
            Self::Const => "const",
            Self::Static => "static",
            Self::Unsafe => "unsafe",

            Self::LParen => "(",
            Self::RParen => ")",
            Self::LBrace => "{",
            Self::RBrace => "}",
            Self::LBracket => "[",
            Self::RBracket => "]",

            Self::Comma => ",",
            Self::Semicolon => ";",
            Self::Colon => ":",
            Self::ColonColon => "::",
            Self::Dot => ".",
            Self::DotDot => "..",
            Self::DotDotEq => "..=",
            Self::DotDotDot => "...",
            Self::At => "@",
            Self::Arrow => "->",
            Self::FatArrow => "=>",

            Self::Plus => "+",
            Self::Minus => "-",
            Self::Star => "*",
            Self::Slash => "/",
            Self::Percent => "%",

            Self::PlusPlus => "++",
            Self::MinusMinus => "--",

            Self::Eq => "=",
            Self::EqEq => "==",
            Self::NotEq => "!=",
            Self::Lt => "<",
            Self::Gt => ">",
            Self::LtEq => "<=",
            Self::GtEq => ">=",

            Self::AndAnd => "&&",
            Self::OrOr => "||",
            Self::Bang => "!",
            Self::Question => "?",

            Self::Amp => "&",
            Self::Pipe => "|",
            Self::Caret => "^",
            Self::Tilde => "~",
            Self::Shl => "<<",
            Self::Shr => ">>",

            Self::Dollar => "$",
            Self::Hash => "#",

            Self::PlusEq => "+=",
            Self::MinusEq => "-=",
            Self::StarEq => "*=",
            Self::SlashEq => "/=",
            Self::PercentEq => "%=",
            Self::AmpEq => "&=",
            Self::PipeEq => "|=",
            Self::CaretEq => "^=",
            Self::ShlEq => "<<=",
            Self::ShrEq => ">>=",

            _ => return None,
        })
    }
}

/// A significant token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token {
    /// What the token is.
    pub kind: TokenKind,
    /// The exact source range it covers.
    pub span: Span,
    /// Whether a line break appeared between the previous token and this one,
    /// even if only inside a block comment. Useful for layout-aware parsing and
    /// diagnostics.
    pub preceded_by_newline: bool,
    /// Which expansion produced the token; [`SyntaxContextId::ROOT`] for source.
    pub ctx: SyntaxContextId,
}

impl Token {
    /// Creates a source-context token.
    #[inline]
    pub const fn new(kind: TokenKind, span: Span, preceded_by_newline: bool) -> Self {
        Self {
            kind,
            span,
            preceded_by_newline,
            ctx: SyntaxContextId::ROOT,
        }
    }

    /// Returns this token with a different syntax context.
    #[inline]
    pub const fn with_ctx(self, ctx: SyntaxContextId) -> Self {
        Self { ctx, ..self }
    }
}

/// Comments are preserved as trivia so formatters, documentation tools, and
/// language servers do not need to re-lex the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriviaKind {
    /// `// ...`
    LineComment,
    /// `/* ... */`, possibly nested.
    BlockComment,
    /// `/// ...`
    OuterLineDoc,
    /// `//! ...`
    InnerLineDoc,
    /// `/** ... */`
    OuterBlockDoc,
    /// `/*! ... */`
    InnerBlockDoc,
}

impl TriviaKind {
    /// Returns `true` for the four documentation-comment kinds.
    #[inline]
    pub const fn is_doc(self) -> bool {
        matches!(
            self,
            Self::OuterLineDoc | Self::InnerLineDoc | Self::OuterBlockDoc | Self::InnerBlockDoc
        )
    }
}

/// A comment, kept out of the significant token stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trivia {
    /// What kind of comment it is.
    pub kind: TriviaKind,
    /// The exact source range, delimiters included.
    pub span: Span,
}

/// The result of lexing one file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lexed {
    /// Significant tokens, ending with [`TokenKind::Eof`].
    pub tokens: Vec<Token>,
    /// Comments in source order.
    pub trivia: Vec<Trivia>,
}

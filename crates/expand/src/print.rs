//! Canonical token printing.
//!
//! The printer renders a token sequence as source text that the lexer reads back
//! as the same tokens. It is the debugging surface for `seal expand` and the
//! formatting primitive a future formatter or language server can reuse; it is
//! not a full source formatter.
//!
//! Layout is deterministic: one token per position, a line break and two spaces
//! of indentation per nesting level, and one space between tokens on a line.
//! Separating every token with whitespace is what makes the output relex to the
//! same kinds, including `a . b` and `- 1`.

use seal_hash::StableHasher;
use seal_lexer::{NumericBase, Token, TokenKind};
use seal_symbol::Interner;

/// Renders a flat token sequence, delimiters included.
pub fn print_tokens(tokens: &[Token], interner: &Interner) -> String {
    print_tokens_spanned(tokens, interner).text
}

/// A rendered token stream and the byte range of each token in it.
///
/// The ranges are aligned with the input tokens, so a consumer can place a
/// token at the position it occupies in the printed text. That is what a
/// synthetic file needs: the text is the document, and every token's span is a
/// range into it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Printed {
    /// The rendered text.
    pub text: String,
    /// The `[start, end)` byte range of each token in [`Printed::text`].
    pub ranges: Vec<(u32, u32)>,
}

/// Renders a flat token sequence together with the range of every token.
pub fn print_tokens_spanned(tokens: &[Token], interner: &Interner) -> Printed {
    let mut printer = Printer {
        interner,
        out: String::new(),
        indent: 0,
        at_line_start: true,
        ranges: Vec::with_capacity(tokens.len()),
    };
    for token in tokens {
        printer.token(*token);
    }
    printer.finish()
}

/// Renders one token tree list.
pub fn print_tree(trees: &[seal_ast::TokenTree], interner: &Interner) -> String {
    print_tokens(&crate::token_tree::flatten(trees), interner)
}

/// Returns the source spelling of a token kind that has a fixed one.
pub fn spelling(kind: TokenKind) -> Option<&'static str> {
    Some(match kind {
        TokenKind::Func => "func",
        TokenKind::Struct => "struct",
        TokenKind::Enum => "enum",
        TokenKind::Impl => "impl",
        TokenKind::Trait => "trait",
        TokenKind::Dyn => "dyn",
        TokenKind::For => "for",
        TokenKind::In => "in",
        TokenKind::If => "if",
        TokenKind::Else => "else",
        TokenKind::Let => "let",
        TokenKind::Move => "move",
        TokenKind::Mut => "mut",
        TokenKind::While => "while",
        TokenKind::Match => "match",
        TokenKind::Break => "break",
        TokenKind::Continue => "continue",
        TokenKind::Return => "return",
        TokenKind::True => "true",
        TokenKind::False => "false",
        TokenKind::Where => "where",
        TokenKind::As => "as",
        TokenKind::Const => "const",
        TokenKind::Static => "static",
        TokenKind::Unsafe => "unsafe",
        TokenKind::LParen => "(",
        TokenKind::RParen => ")",
        TokenKind::LBrace => "{",
        TokenKind::RBrace => "}",
        TokenKind::LBracket => "[",
        TokenKind::RBracket => "]",
        TokenKind::Comma => ",",
        TokenKind::Semicolon => ";",
        TokenKind::Colon => ":",
        TokenKind::ColonColon => "::",
        TokenKind::Dot => ".",
        TokenKind::DotDot => "..",
        TokenKind::DotDotEq => "..=",
        TokenKind::DotDotDot => "...",
        TokenKind::At => "@",
        TokenKind::Arrow => "->",
        TokenKind::FatArrow => "=>",
        TokenKind::Plus => "+",
        TokenKind::Minus => "-",
        TokenKind::Star => "*",
        TokenKind::Slash => "/",
        TokenKind::Percent => "%",
        TokenKind::PlusPlus => "++",
        TokenKind::MinusMinus => "--",
        TokenKind::Eq => "=",
        TokenKind::EqEq => "==",
        TokenKind::NotEq => "!=",
        TokenKind::Lt => "<",
        TokenKind::Gt => ">",
        TokenKind::LtEq => "<=",
        TokenKind::GtEq => ">=",
        TokenKind::AndAnd => "&&",
        TokenKind::OrOr => "||",
        TokenKind::Bang => "!",
        TokenKind::Question => "?",
        TokenKind::Amp => "&",
        TokenKind::Pipe => "|",
        TokenKind::Caret => "^",
        TokenKind::Tilde => "~",
        TokenKind::Shl => "<<",
        TokenKind::Shr => ">>",
        TokenKind::PlusEq => "+=",
        TokenKind::MinusEq => "-=",
        TokenKind::StarEq => "*=",
        TokenKind::SlashEq => "/=",
        TokenKind::PercentEq => "%=",
        TokenKind::AmpEq => "&=",
        TokenKind::PipeEq => "|=",
        TokenKind::CaretEq => "^=",
        TokenKind::ShlEq => "<<=",
        TokenKind::ShrEq => ">>=",
        TokenKind::Dollar => "$",
        TokenKind::Hash => "#",
        _ => return None,
    })
}

/// Feeds a token's identity to a stable hasher, ignoring span and context.
///
/// The representation is the token's class and payload, never its span, so two
/// definitions that differ only in whitespace have the same fingerprint.
pub(crate) fn hash_token(token: &Token, hasher: &mut StableHasher) {
    match token.kind {
        TokenKind::Ident(symbol) => {
            hasher.write(b"ident");
            hasher.write_u32(symbol.index() as u32);
        }
        TokenKind::Int {
            value,
            base,
            suffix,
        } => {
            hasher.write(b"int");
            hasher.write_u128(value);
            hasher.write_u8(match base {
                NumericBase::Binary => 0,
                NumericBase::Octal => 1,
                NumericBase::Decimal => 2,
                NumericBase::Hexadecimal => 3,
            });
            hasher.write_u8(suffix.map_or(0, suffix_code));
        }
        TokenKind::Float { value, suffix } => {
            hasher.write(b"float");
            hasher.write_u64(value.to_bits());
            hasher.write_u8(suffix.map_or(0, suffix_code));
        }
        TokenKind::Str(symbol) => {
            hasher.write(b"str");
            hasher.write_u32(symbol.index() as u32);
        }
        TokenKind::CStr(symbol) => {
            hasher.write(b"cstr");
            hasher.write_u32(symbol.index() as u32);
        }
        TokenKind::Char(character) => {
            hasher.write(b"char");
            hasher.write_u32(character as u32);
        }
        TokenKind::Byte(byte) => {
            hasher.write(b"byte");
            hasher.write_u8(byte);
        }
        TokenKind::Backtick(symbol) => {
            hasher.write(b"backtick");
            hasher.write_u32(symbol.index() as u32);
        }
        TokenKind::Lifetime(symbol) => {
            hasher.write(b"lifetime");
            hasher.write_u32(symbol.index() as u32);
        }
        other => {
            hasher.write(b"fixed");
            let text = spelling(other).unwrap_or("?");
            hasher.write(text.as_bytes());
        }
    }
}

/// Returns a stable code for a numeric suffix.
fn suffix_code(suffix: seal_lexer::NumericSuffix) -> u8 {
    match suffix {
        seal_lexer::NumericSuffix::I8 => 1,
        seal_lexer::NumericSuffix::I16 => 2,
        seal_lexer::NumericSuffix::I32 => 3,
        seal_lexer::NumericSuffix::I64 => 4,
        seal_lexer::NumericSuffix::I128 => 5,
        seal_lexer::NumericSuffix::Isize => 6,
        seal_lexer::NumericSuffix::U8 => 7,
        seal_lexer::NumericSuffix::U16 => 8,
        seal_lexer::NumericSuffix::U32 => 9,
        seal_lexer::NumericSuffix::U64 => 10,
        seal_lexer::NumericSuffix::U128 => 11,
        seal_lexer::NumericSuffix::Usize => 12,
        seal_lexer::NumericSuffix::F32 => 13,
        seal_lexer::NumericSuffix::F64 => 14,
    }
}

/// The line-oriented printer state.
struct Printer<'a> {
    interner: &'a Interner,
    out: String,
    indent: usize,
    at_line_start: bool,
    ranges: Vec<(u32, u32)>,
}

impl Printer<'_> {
    fn token(&mut self, token: Token) {
        let range = match token.kind {
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                self.indent = self.indent.saturating_sub(1);
                self.newline();
                self.emit(self.spelling_of(token.kind).to_owned())
            }
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                let range = self.emit(self.spelling_of(token.kind).to_owned());
                self.indent += 1;
                self.newline();
                range
            }
            _ => {
                let text = self.text_of(token);
                self.emit(text)
            }
        };
        self.ranges.push(range);
    }

    fn spelling_of(&self, kind: TokenKind) -> &'static str {
        spelling(kind).unwrap_or("?")
    }

    fn text_of(&self, token: Token) -> String {
        token_text(token, self.interner)
    }
}

/// Renders one token as the source text the lexer reads back as that token.
///
/// The text carries no layout: a fixed spelling is itself, a literal keeps the
/// quotes and escapes the lexer needs, and a name is its interned text. A token
/// the compiler generated has no source to quote, so this is what it spells
/// wherever the spelling matters — a format literal a macro builds, for one.
pub fn token_text(token: Token, interner: &Interner) -> String {
    match token.kind {
        TokenKind::Ident(symbol) => interner.resolve(symbol).to_owned(),
        TokenKind::Int {
            value,
            base,
            suffix,
        } => {
            let digits = match base {
                NumericBase::Binary => format!("0b{value:b}"),
                NumericBase::Octal => format!("0o{value:o}"),
                NumericBase::Decimal => format!("{value}"),
                NumericBase::Hexadecimal => format!("0x{value:x}"),
            };
            match suffix {
                Some(suffix) => format!("{digits}{}", suffix.as_str()),
                None => digits,
            }
        }
        TokenKind::Float { value, suffix } => {
            let digits = format!("{value:?}");
            match suffix {
                Some(suffix) => format!("{digits}{}", suffix.as_str()),
                None => digits,
            }
        }
        TokenKind::Str(symbol) => format!("\"{}\"", escape(interner.resolve(symbol))),
        TokenKind::CStr(symbol) => format!("c\"{}\"", escape(interner.resolve(symbol))),
        TokenKind::Char(character) => format!("'{}'", escape_char(character)),
        TokenKind::Byte(byte) => format!("b'{}'", escape_byte(byte)),
        TokenKind::Backtick(symbol) => format!("`{}`", interner.resolve(symbol)),
        TokenKind::Lifetime(symbol) => {
            let name = interner.resolve(symbol);
            format!("'{name}")
        }
        other => spelling(other).unwrap_or("?").to_owned(),
    }
}

impl Printer<'_> {
    /// Writes one token, separating it from its neighbour.
    ///
    /// Returns the byte range the token's own text occupies, which excludes the
    /// whitespace that separates it from the token before.
    fn emit(&mut self, text: String) -> (u32, u32) {
        if self.at_line_start {
            for _ in 0..self.indent {
                self.out.push_str("  ");
            }
            self.at_line_start = false;
        } else {
            self.out.push(' ');
        }
        let start = u32::try_from(self.out.len()).unwrap_or(u32::MAX);
        self.out.push_str(&text);
        let end = u32::try_from(self.out.len()).unwrap_or(u32::MAX);
        (start, end)
    }

    fn newline(&mut self) {
        self.out.push('\n');
        self.at_line_start = true;
    }

    fn finish(mut self) -> Printed {
        self.out.push('\n');
        Printed {
            text: self.out,
            ranges: self.ranges,
        }
    }
}

/// Escapes string contents so the lexer reads the same characters back.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if character.is_control() => {
                out.push_str(&format!("\\u{{{:x}}}", character as u32));
            }
            character => out.push(character),
        }
    }
    out
}

/// Escapes one byte so the lexer reads the same byte back.
fn escape_byte(byte: u8) -> String {
    match byte {
        b'\'' => "\\'".to_owned(),
        b'\\' => "\\\\".to_owned(),
        b'\n' => "\\n".to_owned(),
        b'\r' => "\\r".to_owned(),
        b'\t' => "\\t".to_owned(),
        0 => "\\0".to_owned(),
        0x20..=0x7E => char::from(byte).to_string(),
        other => format!("\\x{other:02X}"),
    }
}

/// Escapes one character so the lexer reads the same scalar back.
fn escape_char(character: char) -> String {
    match character {
        '\'' => "\\'".to_owned(),
        '\\' => "\\\\".to_owned(),
        '\n' => "\\n".to_owned(),
        '\r' => "\\r".to_owned(),
        '\t' => "\\t".to_owned(),
        character if character.is_control() => format!("\\u{{{:x}}}", character as u32),
        character => character.to_string(),
    }
}

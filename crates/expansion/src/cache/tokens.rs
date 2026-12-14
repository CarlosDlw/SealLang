//! The token block of one entry.
//!
//! A token is written as its kind, its syntax context, its newline flag and its
//! span. The kind is written by value for the kinds that carry one — an
//! identifier's text, a literal's value — and by spelling for the kinds that do
//! not, so a keyword or an operator is stored as the text that produced it and
//! read back through the lexer's own table.
//!
//! Read side, every value is checked: a symbol is interned rather than trusted, a
//! context index must be in the table, a span must be inside the file it names,
//! and a float must be a number. A block that fails any of these is a miss.

use std::sync::Arc;

use seal_hir::{ExpansionOrigin, Provenance};
use seal_lexer::{NumericBase, NumericSuffix, Token, TokenKind};
use seal_span::SourceMap;
use seal_symbol::Interner;

use super::Error;
use super::files::{FileTable, Files, read_span, write_span};
use super::wire::{Reader, Writer};

/// The tags that name a payload-carrying kind.
const TAG_EOF: u8 = 0;
const TAG_ERROR: u8 = 1;
const TAG_SPELLING: u8 = 2;
const TAG_IDENT: u8 = 3;
const TAG_LIFETIME: u8 = 4;
const TAG_INT: u8 = 5;
const TAG_FLOAT: u8 = 6;
const TAG_STR: u8 = 7;
const TAG_CSTR: u8 = 8;
const TAG_CHAR: u8 = 9;
const TAG_BYTE: u8 = 10;
const TAG_BACKTICK: u8 = 11;

/// Every numeric suffix, in the order the format numbers them.
///
/// The table is the format as well as the source: an index here is the byte on
/// disk, so a variant is appended, never inserted.
const SUFFIXES: [NumericSuffix; 14] = [
    NumericSuffix::I8,
    NumericSuffix::I16,
    NumericSuffix::I32,
    NumericSuffix::I64,
    NumericSuffix::I128,
    NumericSuffix::Isize,
    NumericSuffix::U8,
    NumericSuffix::U16,
    NumericSuffix::U32,
    NumericSuffix::U64,
    NumericSuffix::U128,
    NumericSuffix::Usize,
    NumericSuffix::F32,
    NumericSuffix::F64,
];

/// Returns the byte that names `suffix`, or zero for no suffix.
fn suffix_tag(suffix: Option<NumericSuffix>) -> u8 {
    match suffix {
        None => 0,
        Some(suffix) => {
            let position = SUFFIXES
                .iter()
                .position(|known| *known == suffix)
                .expect("every suffix is in the table");
            position as u8 + 1
        }
    }
}

/// Reads a suffix byte.
fn read_suffix(tag: u8) -> Result<Option<NumericSuffix>, Error> {
    match tag {
        0 => Ok(None),
        value => SUFFIXES
            .get(value as usize - 1)
            .copied()
            .map(Some)
            .ok_or(Error::Corrupt("a numeric suffix is not in the table")),
    }
}

/// Returns the byte that names `base`.
fn base_tag(base: NumericBase) -> u8 {
    match base {
        NumericBase::Binary => 0,
        NumericBase::Octal => 1,
        NumericBase::Decimal => 2,
        NumericBase::Hexadecimal => 3,
    }
}

/// Reads a base byte.
fn read_base(tag: u8) -> Result<NumericBase, Error> {
    match tag {
        0 => Ok(NumericBase::Binary),
        1 => Ok(NumericBase::Octal),
        2 => Ok(NumericBase::Decimal),
        3 => Ok(NumericBase::Hexadecimal),
        _ => Err(Error::Corrupt("a numeric base is not one of the four")),
    }
}

/// Writes one token kind.
fn write_kind(writer: &mut Writer, kind: TokenKind, interner: &Interner) -> Result<(), Error> {
    match kind {
        TokenKind::Eof => writer.u8(TAG_EOF),
        TokenKind::Error => writer.u8(TAG_ERROR),
        TokenKind::Ident(symbol) => {
            writer.u8(TAG_IDENT);
            writer.str(interner.resolve(symbol));
        }
        TokenKind::Lifetime(symbol) => {
            writer.u8(TAG_LIFETIME);
            writer.str(interner.resolve(symbol));
        }
        TokenKind::Int {
            value,
            base,
            suffix,
        } => {
            writer.u8(TAG_INT);
            writer.u128(value);
            writer.u8(base_tag(base));
            writer.u8(suffix_tag(suffix));
        }
        TokenKind::Float { value, suffix } => {
            writer.u8(TAG_FLOAT);
            writer.u64(value.to_bits());
            writer.u8(suffix_tag(suffix));
        }
        TokenKind::Str(symbol) => {
            writer.u8(TAG_STR);
            writer.str(interner.resolve(symbol));
        }
        TokenKind::CStr(symbol) => {
            writer.u8(TAG_CSTR);
            writer.str(interner.resolve(symbol));
        }
        TokenKind::Char(value) => {
            writer.u8(TAG_CHAR);
            writer.u32(value as u32);
        }
        TokenKind::Byte(value) => {
            writer.u8(TAG_BYTE);
            writer.u8(value);
        }
        TokenKind::Backtick(symbol) => {
            writer.u8(TAG_BACKTICK);
            writer.str(interner.resolve(symbol));
        }
        other => {
            // A kind that carries nothing is stored as its spelling. A kind that
            // carries something and is not handled above cannot be spelled, and
            // the error keeps the invocation out of the cache instead of writing
            // a token the reader would not recognize.
            let spelling = other.spelling().ok_or(Error::Token(other))?;
            writer.u8(TAG_SPELLING);
            writer.str(spelling);
        }
    }
    Ok(())
}

/// Reads one token kind.
fn read_kind(reader: &mut Reader<'_>, interner: &Interner) -> Result<TokenKind, Error> {
    let tag = reader.u8()?;
    Ok(match tag {
        TAG_EOF => TokenKind::Eof,
        TAG_ERROR => TokenKind::Error,
        TAG_SPELLING => {
            let text = reader.str()?;
            seal_lexer::token_from_spelling(text)
                .ok_or(Error::Corrupt("a token's spelling names no token"))?
        }
        TAG_IDENT => TokenKind::Ident(interner.intern(reader.str()?)),
        TAG_LIFETIME => TokenKind::Lifetime(interner.intern(reader.str()?)),
        TAG_INT => TokenKind::Int {
            value: reader.u128()?,
            base: read_base(reader.u8()?)?,
            suffix: read_suffix(reader.u8()?)?,
        },
        TAG_FLOAT => TokenKind::Float {
            value: f64::from_bits(reader.u64()?),
            suffix: read_suffix(reader.u8()?)?,
        },
        TAG_STR => TokenKind::Str(interner.intern(reader.str()?)),
        TAG_CSTR => TokenKind::CStr(interner.intern(reader.str()?)),
        TAG_CHAR => TokenKind::Char(
            char::from_u32(reader.u32()?)
                .ok_or(Error::Corrupt("a character is not a character"))?,
        ),
        TAG_BYTE => TokenKind::Byte(reader.u8()?),
        TAG_BACKTICK => TokenKind::Backtick(interner.intern(reader.str()?)),
        _ => {
            return Err(Error::Corrupt(
                "a token kind tag is not one this format knows",
            ));
        }
    })
}

/// Writes the token block.
pub(super) fn write_tokens(
    writer: &mut Writer,
    tokens: &[Token],
    indices: &[u32],
    files: &mut Files,
    source_map: &SourceMap,
    interner: &Interner,
) -> Result<(), Error> {
    writer.length(tokens.len());
    for (token, index) in tokens.iter().zip(indices) {
        write_kind(writer, token.kind, interner)?;
        writer.u32(*index);
        writer.u8(u8::from(token.preceded_by_newline));
        write_span(writer, token.span, files, source_map)?;
    }
    Ok(())
}

/// Reads the token block.
pub(super) fn read_tokens(
    bytes: &[u8],
    files: &FileTable,
    contexts: &[seal_symbol::SyntaxContextId],
    source_map: &SourceMap,
    interner: &Interner,
) -> Result<Arc<[Token]>, Error> {
    let mut reader = Reader::new(bytes);
    let count = reader.length()?;
    // The smallest token is a kind tag, a context, a flag and a span.
    super::check_count(&reader, count, 14)?;
    let mut tokens = Vec::with_capacity(count);
    for _ in 0..count {
        let kind = read_kind(&mut reader, interner)?;
        let index = reader.u32()?;
        let ctx = *contexts
            .get(index as usize)
            .ok_or(Error::UnknownContext(index))?;
        let newline = match reader.u8()? {
            0 => false,
            1 => true,
            _ => return Err(Error::Corrupt("a token's newline flag is not a flag")),
        };
        let span = read_span(&mut reader, files, source_map)?;
        tokens.push(Token {
            kind,
            span,
            preceded_by_newline: newline,
            ctx,
        });
    }
    if !reader.at_end() {
        return Err(Error::Corrupt("the token block has trailing bytes"));
    }
    Ok(tokens.into())
}

/// Writes the provenance block.
pub(super) fn write_provenance(
    writer: &mut Writer,
    provenance: &[Provenance],
    files: &mut Files,
    source_map: &SourceMap,
) -> Result<(), Error> {
    writer.length(provenance.len());
    for entry in provenance {
        writer.u32(entry.token);
        match entry.origin {
            ExpansionOrigin::Source(span) => {
                writer.u8(0);
                write_span(writer, span, files, source_map)?;
            }
            ExpansionOrigin::Expanded { site, span } => {
                writer.u8(1);
                write_span(writer, site, files, source_map)?;
                write_span(writer, span, files, source_map)?;
            }
            ExpansionOrigin::Contextual { site, span } => {
                writer.u8(2);
                write_span(writer, site, files, source_map)?;
                write_span(writer, span, files, source_map)?;
            }
        }
    }
    Ok(())
}

/// Reads the provenance block, refusing an index no token has.
pub(super) fn read_provenance(
    bytes: &[u8],
    files: &FileTable,
    tokens: usize,
    source_map: &SourceMap,
) -> Result<Arc<[Provenance]>, Error> {
    let mut reader = Reader::new(bytes);
    let count = reader.length()?;
    super::check_count(&reader, count, 14)?;
    let mut provenance = Vec::with_capacity(count);
    for _ in 0..count {
        let token = reader.u32()?;
        if token as usize >= tokens {
            return Err(Error::Corrupt("a provenance entry names no token"));
        }
        let origin = match reader.u8()? {
            0 => ExpansionOrigin::Source(read_span(&mut reader, files, source_map)?),
            1 => ExpansionOrigin::Expanded {
                site: read_span(&mut reader, files, source_map)?,
                span: read_span(&mut reader, files, source_map)?,
            },
            2 => ExpansionOrigin::Contextual {
                site: read_span(&mut reader, files, source_map)?,
                span: read_span(&mut reader, files, source_map)?,
            },
            _ => {
                return Err(Error::Corrupt(
                    "a provenance origin is not one this format knows",
                ));
            }
        };
        provenance.push(Provenance { token, origin });
    }
    if !reader.at_end() {
        return Err(Error::Corrupt("the provenance block has trailing bytes"));
    }
    Ok(provenance.into())
}

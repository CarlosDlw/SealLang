//! String and character literals, including escapes.
//!
//! Cooked values are built while scanning; errors still consume the whole
//! malformed literal so the next token starts at a sane boundary. A literal with
//! any error becomes [`TokenKind::Error`], which the parser treats as a recovery
//! point.

use seal_unicode::{is_bidi_control, is_ident_continue, is_ident_start};

use crate::scan::Scanner;
use crate::token::TokenKind;

impl Scanner<'_> {
    pub(crate) fn string(&mut self, start: usize, c_string: bool) -> TokenKind {
        self.cursor.bump_byte();
        let mut cooked = String::new();
        let mut had_error = false;

        loop {
            self.checkpoint_stride();
            let Some(character) = self.cursor.first() else {
                let span = self.span(start, self.cursor.position());
                self.error(codes::E0006, span, "string literal is not terminated")
                    .secondary(
                        self.span(start, start + 1),
                        "this string literal starts here",
                    )
                    .help("add a closing `\"`, or use `\\n` for a line break")
                    .emit();
                had_error = true;
                break;
            };
            match character {
                '"' => {
                    self.cursor.bump_byte();
                    break;
                }
                '\n' | '\r' => {
                    let span = self.span(start, self.cursor.position());
                    self.error(
                        codes::E0006,
                        span,
                        "string literal is not terminated before the line break",
                    )
                    .secondary(
                        self.span(start, start + 1),
                        "this string literal starts here",
                    )
                    .help("add a closing `\"`, or escape the line break with `\\`")
                    .emit();
                    had_error = true;
                    break;
                }
                '\\' => self.escape(&mut cooked, false, &mut had_error),
                character if is_bidi_control(character) => {
                    let span = self.span(
                        self.cursor.position(),
                        self.cursor.position() + character.len_utf8(),
                    );
                    self.report_bidi(character, span);
                    had_error = true;
                    self.cursor.bump_char();
                }
                character if character.is_control() && character != '\t' => {
                    let position = self.cursor.position();
                    let span = self.span(position, position + character.len_utf8());
                    self.error(
                        codes::E0013,
                        span,
                        format!(
                            "raw control character `{}` is not allowed in a string literal",
                            character.escape_debug()
                        ),
                    )
                    .help(format!(
                        "write it as an escape, for example `\\u{{{:X}}}`",
                        character as u32
                    ))
                    .emit();
                    had_error = true;
                    self.cursor.bump_char();
                }
                character => {
                    cooked.push(character);
                    self.cursor.bump_char();
                }
            }
        }

        if c_string && cooked.contains('\0') {
            self.error(
                codes::E3090,
                self.span(start, self.cursor.position()),
                "a C string literal cannot contain an interior NUL byte",
            )
            .help("remove the interior `\\0`; the compiler appends the terminator")
            .emit();
            had_error = true;
        }

        if had_error {
            TokenKind::Error
        } else if c_string {
            TokenKind::CStr(self.interner.intern(&cooked))
        } else {
            TokenKind::Str(self.interner.intern(&cooked))
        }
    }

    /// Scans a character literal, or the region token a `'` introduces.
    ///
    /// A `'` followed by an identifier that is not terminated by a second `'` is
    /// a region name: `'a` is a region, `'a'` is a character. An identifier
    /// longer than one character that is closed by `'` stays a character literal
    /// so the existing "exactly one character" diagnostic explains it, instead of
    /// reading `'ab` as a region and leaving a stray `'` behind.
    pub(crate) fn character(&mut self) -> TokenKind {
        if let Some(region) = self.region() {
            return region;
        }
        let start = self.cursor.position();
        self.cursor.bump_byte();
        let mut had_error = false;

        match self.cursor.first() {
            None | Some('\n') | Some('\r') => {
                let span = self.span(start, self.cursor.position());
                self.error(codes::E0010, span, "character literal is not terminated")
                    .secondary(self.span(start, start + 1), "this literal starts here")
                    .help("add a closing `'`")
                    .emit();
                return TokenKind::Error;
            }
            Some('\'') => {
                self.cursor.bump_byte();
                let span = self.span(start, self.cursor.position());
                self.error(codes::E0010, span, "character literal is empty")
                    .help("write `' '` for a space, or use `\"\"` for an empty string")
                    .emit();
                return TokenKind::Error;
            }
            _ => {}
        }

        let mut cooked = String::new();
        if self.cursor.first() == Some('\\') {
            self.escape(&mut cooked, true, &mut had_error);
        } else if let Some(character) = self.cursor.bump_char() {
            if is_bidi_control(character) {
                let span = self.span(start, self.cursor.position());
                self.report_bidi(character, span);
                had_error = true;
            } else if character.is_control() && character != '\t' {
                let span = self.span(start, self.cursor.position());
                self.error(
                    codes::E0013,
                    span,
                    format!(
                        "raw control character `{}` is not allowed in a character literal",
                        character.escape_debug()
                    ),
                )
                .help(format!(
                    "write it as an escape, for example `\\u{{{:X}}}`",
                    character as u32
                ))
                .emit();
                had_error = true;
            }
            cooked.push(character);
        }

        if self.cursor.eat_byte(b'\'') {
            // Closed correctly.
        } else if matches!(self.cursor.first(), None | Some('\n') | Some('\r')) {
            let span = self.span(start, self.cursor.position());
            self.error(codes::E0010, span, "character literal is not terminated")
                .secondary(self.span(start, start + 1), "this literal starts here")
                .help("add a closing `'` before the line break")
                .emit();
            had_error = true;
        } else {
            let span = self.span(start, self.cursor.position());
            self.error(
                codes::E0010,
                span,
                "character literal must contain exactly one character",
            )
            .secondary(span, "this literal is not a single character")
            .help("use a string literal for more than one character, and check the closing `'`")
            .emit();
            had_error = true;
            while let Some(character) = self.cursor.first() {
                self.checkpoint_stride();
                if character == '\'' {
                    self.cursor.bump_byte();
                    break;
                }
                if character == '\n' || character == '\r' {
                    break;
                }
                self.cursor.bump_char();
            }
        }

        let mut characters = cooked.chars();
        match (characters.next(), characters.next()) {
            (Some(character), None) if !had_error => TokenKind::Char(character),
            _ => TokenKind::Error,
        }
    }

    /// Scans a region token when the cursor is on a `'` that introduces one.
    ///
    /// Returns `None` when the `'` starts a character literal, leaving the
    /// cursor untouched. The region name is interned without the leading `'`.
    fn region(&mut self) -> Option<TokenKind> {
        let start = self.cursor.position();
        let rest = self.cursor.rest();
        let mut characters = rest.char_indices();
        characters.next()?; // the `'`
        let (first_index, first) = characters.next()?;
        if !is_ident_start(first) {
            return None;
        }
        let mut name_end = first_index + first.len_utf8();
        for (index, character) in characters {
            if !is_ident_continue(character) {
                break;
            }
            name_end = index + character.len_utf8();
        }
        if rest[name_end..].starts_with('\'') {
            return None;
        }
        self.cursor.bump_byte();
        while self.cursor.position() < start + name_end {
            self.cursor.bump_char();
        }
        let name = &rest[first_index..name_end];
        Some(TokenKind::Lifetime(self.interner.intern(name)))
    }

    /// Scans a byte literal, written `b'x'`.
    ///
    /// A byte literal carries exactly one byte. Escapes produce bytes directly,
    /// so `\xNN` accepts the full byte range; a raw source character must be
    /// ASCII, and a Unicode escape is rejected because it would require encoding
    /// a code point rather than naming one byte.
    pub(crate) fn byte_character(&mut self) -> TokenKind {
        let start = self.cursor.position();
        self.cursor.bump_byte(); // `b`
        self.cursor.bump_byte(); // `'`
        let mut value = 0u8;
        let has_value;
        let mut had_error = false;

        match self.cursor.first() {
            None | Some('\n') | Some('\r') => {
                let span = self.span(start, self.cursor.position());
                self.error(codes::E0010, span, "byte literal is not terminated")
                    .secondary(self.span(start, start + 1), "this literal starts here")
                    .help("add a closing `'`")
                    .emit();
                return TokenKind::Error;
            }
            Some('\'') => {
                self.cursor.bump_byte();
                let span = self.span(start, self.cursor.position());
                self.error(codes::E0010, span, "byte literal is empty")
                    .help("write `b' '` for a space byte, or `b'\\0'` for zero")
                    .emit();
                return TokenKind::Error;
            }
            Some('\\') => {
                has_value = self.byte_escape(start, &mut value, &mut had_error);
            }
            Some(character) => {
                if !character.is_ascii() {
                    let span = self.span(
                        self.cursor.position(),
                        self.cursor.position() + character.len_utf8(),
                    );
                    self.error(
                        codes::E0010,
                        span,
                        "a byte literal cannot contain a non-ASCII character",
                    )
                    .help("write the UTF-8 byte with `\\xNN`, or use a character literal")
                    .emit();
                    had_error = true;
                } else if character.is_control() && character != '\t' {
                    let span = self.span(
                        self.cursor.position(),
                        self.cursor.position() + character.len_utf8(),
                    );
                    self.error(
                        codes::E0013,
                        span,
                        "a raw control character is not allowed in a byte literal",
                    )
                    .help(format!("write it as `\\x{:02X}`", character as u8))
                    .emit();
                    had_error = true;
                }
                value = character as u8;
                has_value = character.is_ascii();
                self.cursor.bump_char();
            }
        }

        if self.cursor.eat_byte(b'\'') {
            // Closed correctly.
        } else if matches!(self.cursor.first(), None | Some('\n') | Some('\r')) {
            let span = self.span(start, self.cursor.position());
            self.error(codes::E0010, span, "byte literal is not terminated")
                .secondary(self.span(start, start + 1), "this literal starts here")
                .help("add a closing `'` before the line break")
                .emit();
            had_error = true;
        } else {
            let span = self.span(start, self.cursor.position());
            self.error(
                codes::E0010,
                span,
                "byte literal must contain exactly one byte",
            )
            .secondary(span, "this literal is not a single byte")
            .help("use a byte string for more than one byte, and check the closing `'`")
            .emit();
            had_error = true;
            while let Some(character) = self.cursor.first() {
                self.checkpoint_stride();
                if character == '\'' {
                    self.cursor.bump_byte();
                    break;
                }
                if character == '\n' || character == '\r' {
                    break;
                }
                self.cursor.bump_char();
            }
        }

        if had_error || !has_value {
            TokenKind::Error
        } else {
            TokenKind::Byte(value)
        }
    }

    /// Scans the escape sequence of a byte literal into `value`.
    ///
    /// Returns whether a byte was produced. The full byte range is legal for
    /// `\xNN`; Unicode escapes are reported and consumed so the rest of the
    /// literal still lexes as one token.
    fn byte_escape(&mut self, start: usize, value: &mut u8, had_error: &mut bool) -> bool {
        let escape_start = self.cursor.position();
        self.cursor.bump_byte(); // `\`
        let Some(character) = self.cursor.first() else {
            let span = self.span(escape_start, self.cursor.position());
            self.error(codes::E0005, span, "escape sequence is incomplete")
                .primary(span, "the file ends after this backslash")
                .emit();
            *had_error = true;
            return false;
        };

        match character {
            '0' => {
                self.cursor.bump_byte();
                *value = 0;
                true
            }
            't' => {
                self.cursor.bump_byte();
                *value = b'\t';
                true
            }
            'n' => {
                self.cursor.bump_byte();
                *value = b'\n';
                true
            }
            'r' => {
                self.cursor.bump_byte();
                *value = b'\r';
                true
            }
            '"' => {
                self.cursor.bump_byte();
                *value = b'"';
                true
            }
            '\'' => {
                self.cursor.bump_byte();
                *value = b'\'';
                true
            }
            '\\' => {
                self.cursor.bump_byte();
                *value = b'\\';
                true
            }
            'x' => {
                self.cursor.bump_byte();
                let mut byte = 0u32;
                let mut digits = 0;
                while digits < 2 {
                    let Some(next) = self.cursor.first_byte() else {
                        break;
                    };
                    let Some(digit) = (next as char).to_digit(16) else {
                        break;
                    };
                    byte = byte * 16 + digit;
                    digits += 1;
                    self.cursor.bump_byte();
                }
                let span = self.span(escape_start, self.cursor.position());
                if digits != 2 {
                    self.error(
                        codes::E0005,
                        span,
                        "`\\x` escape needs exactly two hexadecimal digits",
                    )
                    .help("write `\\x41`, or `\\xFF` for a byte above 0x7F")
                    .emit();
                    *had_error = true;
                    return false;
                }
                *value = byte as u8;
                true
            }
            'u' => {
                self.cursor.bump_byte();
                let mut ignored = String::new();
                self.unicode_escape(escape_start, &mut ignored, had_error);
                let span = self.span(escape_start, self.cursor.position());
                self.error(
                    codes::E0005,
                    span,
                    "`\\u{...}` is not allowed in a byte literal",
                )
                .help("a byte is not a Unicode scalar; write `\\xNN` for one byte")
                .emit();
                *had_error = true;
                false
            }
            '\n' | '\r' => {
                self.cursor.bump_byte();
                if character == '\r' {
                    self.cursor.eat_byte(b'\n');
                }
                let span = self.span(start, self.cursor.position());
                self.error(
                    codes::E0005,
                    span,
                    "a line continuation is not allowed in a byte literal",
                )
                .help("write each byte with an escape instead")
                .emit();
                *had_error = true;
                false
            }
            character => {
                self.cursor.bump_char();
                let span = self.span(escape_start, self.cursor.position());
                self.error(
                    codes::E0005,
                    span,
                    format!("unknown escape sequence `\\{}`", character.escape_debug()),
                )
                .secondary(span, "this escape is not recognized")
                .help("valid byte escapes are `\\0 \\t \\n \\r \\\" \\' \\\\ \\xNN`")
                .emit();
                *had_error = true;
                false
            }
        }
    }

    fn escape(&mut self, cooked: &mut String, in_char: bool, had_error: &mut bool) {
        let start = self.cursor.position();
        self.cursor.bump_byte();
        let Some(character) = self.cursor.first() else {
            let span = self.span(start, self.cursor.position());
            self.error(codes::E0005, span, "escape sequence is incomplete")
                .primary(span, "the file ends after this backslash")
                .emit();
            *had_error = true;
            return;
        };

        match character {
            '0' => {
                self.cursor.bump_byte();
                cooked.push('\0');
            }
            't' => {
                self.cursor.bump_byte();
                cooked.push('\t');
            }
            'n' => {
                self.cursor.bump_byte();
                cooked.push('\n');
            }
            'r' => {
                self.cursor.bump_byte();
                cooked.push('\r');
            }
            '"' => {
                self.cursor.bump_byte();
                cooked.push('"');
            }
            '\'' => {
                self.cursor.bump_byte();
                cooked.push('\'');
            }
            '\\' => {
                self.cursor.bump_byte();
                cooked.push('\\');
            }
            'x' => {
                self.cursor.bump_byte();
                self.hex_escape(start, cooked, had_error);
            }
            'u' => {
                self.cursor.bump_byte();
                self.unicode_escape(start, cooked, had_error);
            }
            '\n' => {
                self.cursor.bump_byte();
                if in_char {
                    self.continuation_in_char(start, had_error);
                } else {
                    self.skip_continuation_whitespace();
                }
            }
            '\r' => {
                self.cursor.bump_byte();
                if self.cursor.eat_byte(b'\n') {
                    if in_char {
                        self.continuation_in_char(start, had_error);
                    } else {
                        self.skip_continuation_whitespace();
                    }
                } else {
                    let span = self.span(start, self.cursor.position());
                    self.error(
                        codes::E0005,
                        span,
                        "line continuation must use a line feed or carriage-return/line-feed pair",
                    )
                    .help("remove the backslash before a bare carriage return")
                    .emit();
                    *had_error = true;
                }
            }
            character => {
                self.cursor.bump_char();
                let span = self.span(start, self.cursor.position());
                self.error(
                    codes::E0005,
                    span,
                    format!("unknown escape sequence `\\{}`", character.escape_debug()),
                )
                .secondary(span, "this escape is not recognized")
                .help("valid escapes are `\\0 \\t \\n \\r \\\" \\' \\\\ \\xNN \\u{...}`")
                .emit();
                *had_error = true;
                cooked.push(character);
            }
        }
    }

    fn continuation_in_char(&mut self, start: usize, had_error: &mut bool) {
        let span = self.span(start, self.cursor.position());
        self.error(
            codes::E0005,
            span,
            "a line continuation is not allowed in a character literal",
        )
        .help("use a string literal if the value spans lines")
        .emit();
        *had_error = true;
    }

    fn skip_continuation_whitespace(&mut self) {
        loop {
            match self.cursor.first_byte() {
                Some(b' ') | Some(b'\t') | Some(b'\n') => {
                    self.cursor.bump_byte();
                }
                Some(b'\r') => {
                    self.cursor.bump_byte();
                    self.cursor.eat_byte(b'\n');
                }
                _ => break,
            }
        }
    }

    fn hex_escape(&mut self, start: usize, cooked: &mut String, had_error: &mut bool) {
        let mut value = 0u32;
        let mut digits = 0;
        while digits < 2 {
            let Some(byte) = self.cursor.first_byte() else {
                break;
            };
            let Some(digit) = (byte as char).to_digit(16) else {
                break;
            };
            value = value * 16 + digit;
            digits += 1;
            self.cursor.bump_byte();
        }
        let span = self.span(start, self.cursor.position());
        if digits != 2 {
            self.error(
                codes::E0005,
                span,
                "`\\x` escape needs exactly two hexadecimal digits",
            )
            .help("write `\\x41`, or use `\\u{...}` for a code point above 0x7F")
            .emit();
            *had_error = true;
            return;
        }
        if value > 0x7F {
            self.error(
                codes::E0005,
                span,
                "`\\x` escape is outside the allowed range 0x00..=0x7F",
            )
            .help("use `\\u{...}` for characters above 0x7F")
            .emit();
            *had_error = true;
            return;
        }
        if let Some(character) = char::from_u32(value) {
            cooked.push(character);
        }
    }

    fn unicode_escape(&mut self, start: usize, cooked: &mut String, had_error: &mut bool) {
        if !self.cursor.eat_byte(b'{') {
            let span = self.span(start, self.cursor.position());
            self.error(codes::E0005, span, "Unicode escapes require braces")
                .help("write `\\u{1F980}`")
                .emit();
            *had_error = true;
            return;
        }

        let mut value = 0u32;
        let mut digits = 0;
        let mut closed = false;
        let mut too_many = false;
        loop {
            match self.cursor.first_byte() {
                Some(b'}') => {
                    self.cursor.bump_byte();
                    closed = true;
                    break;
                }
                Some(byte) if byte.is_ascii_hexdigit() => {
                    if digits == 6 {
                        too_many = true;
                    } else {
                        let digit = (byte as char).to_digit(16).unwrap_or(0);
                        value = value * 16 + digit;
                        digits += 1;
                    }
                    self.cursor.bump_byte();
                }
                _ => break,
            }
        }

        let span = self.span(start, self.cursor.position());
        if digits == 0 {
            self.error(
                codes::E0005,
                span,
                "Unicode escape needs at least one hexadecimal digit",
            )
            .help("write `\\u{41}` for `A`")
            .emit();
            *had_error = true;
            return;
        }
        if too_many {
            self.error(
                codes::E0005,
                span,
                "Unicode escape has more than six hexadecimal digits",
            )
            .help("a code point is at most 0x10FFFF, which needs six digits")
            .emit();
            *had_error = true;
            return;
        }
        if !closed {
            self.error(codes::E0005, span, "Unicode escape is not closed with `}`")
                .help("write `\\u{1F980}`")
                .emit();
            *had_error = true;
            return;
        }
        match char::from_u32(value) {
            Some(character) => cooked.push(character),
            None => {
                self.error(
                    codes::E0005,
                    span,
                    "Unicode escape is not a valid Unicode scalar value",
                )
                .help("surrogates (0xD800..=0xDFFF) and values above 0x10FFFF are not characters")
                .emit();
                *had_error = true;
            }
        }
    }
}

use seal_error_codes as codes;

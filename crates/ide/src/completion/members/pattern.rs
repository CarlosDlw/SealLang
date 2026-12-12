//! Structural matching between an impl key and a receiver type.
//!
//! A trait impl on a type that has no declaration of its own (`impl Clone for
//! *str`, `impl<T> Hash for *[T]`) cannot hang its methods on an aggregate, so
//! the snapshot stores them under the rendered self type. Each generic
//! parameter of the impl is marked as `$T`, which keeps a concrete type such as
//! `*[i32]` from matching a key that names a different type.
//!
//! A receiver type is always a concrete spelling, so the key matches only when
//! every marked parameter corresponds to one complete type argument. The match
//! yields the substitution a method signature needs to render its own generic
//! parameters in terms of the receiver.

use std::ops::Range;

use super::collector::Substitutions;

/// Matches a rendered impl key against a receiver type.
///
/// Returns the substitution for every marked parameter when the key matches,
/// and nothing when it does not.
pub(super) fn match_key(key: &str, actual: &str) -> Option<Substitutions> {
    let pattern = tokens(key);
    let value = tokens(actual);
    let mut map = Substitutions::new();
    unify(&pattern, &value, actual, &mut map).then_some(map)
}

/// One lexical element of a rendered type.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    /// An identifier, with any path segments it names.
    Ident(String),
    /// A marked generic parameter of the impl, spelled `$T`.
    Param(String),
    /// A type punctuation character.
    Punct(char),
    /// An array length or other numeric literal.
    Number(String),
}

/// One token and the source range it covers.
struct Spanned {
    token: Token,
    range: Range<usize>,
}

/// Splits a rendered type into tokens.
///
/// A region (`'a`) is erased: it is never part of type identity, and an impl
/// key may name one where the receiver does not. A shared reference and an
/// exclusive one read as the same punctuation, so `&mut T` and `*mut T` match.
fn tokens(text: &str) -> Vec<Spanned> {
    let mut tokens = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let start = index;
        let rest = &text[index..];
        let character = rest.chars().next().expect("a character follows the index");
        if character.is_whitespace() {
            index += character.len_utf8();
            continue;
        }
        if character == '\'' {
            index += 1;
            while index < bytes.len() && is_ident_byte(bytes[index]) {
                index += 1;
            }
            continue;
        }
        if character == '$' {
            index += 1;
            let name_start = index;
            while index < bytes.len() && is_ident_byte(bytes[index]) {
                index += 1;
            }
            tokens.push(Spanned {
                token: Token::Param(text[name_start..index].to_owned()),
                range: start..index,
            });
            continue;
        }
        if character.is_ascii_digit() {
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            tokens.push(Spanned {
                token: Token::Number(text[start..index].to_owned()),
                range: start..index,
            });
            continue;
        }
        if character == '&' || character == '*' {
            index += 1;
            tokens.push(Spanned {
                token: Token::Punct('*'),
                range: start..index,
            });
            continue;
        }
        if matches!(
            character,
            '[' | ']' | '(' | ')' | '<' | '>' | ',' | ';' | '+' | ':'
        ) {
            index += 1;
            tokens.push(Spanned {
                token: Token::Punct(character),
                range: start..index,
            });
            continue;
        }
        if is_ident_start(character) {
            while index < bytes.len() && is_ident_byte(bytes[index]) {
                index += 1;
            }
            tokens.push(Spanned {
                token: Token::Ident(text[start..index].to_owned()),
                range: start..index,
            });
            continue;
        }
        index += character.len_utf8();
        tokens.push(Spanned {
            token: Token::Punct(character),
            range: start..index,
        });
    }
    tokens
}

fn is_ident_start(character: char) -> bool {
    character == '_' || character.is_alphabetic()
}

fn is_ident_byte(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric()
}

/// Unifies the key one token at a time with the receiver.
fn unify(pattern: &[Spanned], value: &[Spanned], text: &str, map: &mut Substitutions) -> bool {
    let Some(first) = pattern.first() else {
        return value.is_empty();
    };
    if let Token::Param(name) = &first.token {
        let Some(end) = atom(value) else {
            return false;
        };
        let spelling = text[value[0].range.start..value[end - 1].range.end].to_owned();
        if let Some(bound) = map.get(name).cloned() {
            let bound = tokens(&bound);
            if !equal_tokens(&bound, &value[..end]) {
                return false;
            }
            return unify(&pattern[1..], &value[end..], text, map);
        }
        let mut extended = map.clone();
        extended.insert(name.clone(), spelling);
        if unify(&pattern[1..], &value[end..], text, &mut extended) {
            *map = extended;
            return true;
        }
        return false;
    }
    let Some(actual) = value.first() else {
        return false;
    };
    if first.token != actual.token {
        return false;
    }
    unify(&pattern[1..], &value[1..], text, map)
}

/// Returns whether two token lists spell the same type.
fn equal_tokens(left: &[Spanned], right: &[Spanned]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| left.token == right.token)
}

/// Returns the index after the complete type that starts at the front.
///
/// A parameter may stand for a prefixed pointer (`*mut W`), a bracketed group
/// (`[T]`), a path with arguments (`Vec<u8>`, `alloc::Vec<u8>`), or one plain
/// name, so the whole spelling is consumed as one unit.
fn atom(value: &[Spanned]) -> Option<usize> {
    let mut index = 0usize;
    loop {
        match &value.get(index)?.token {
            Token::Punct('*') => {
                index += 1;
                if let Some(Token::Ident(name)) = value.get(index).map(|item| &item.token) {
                    if name == "mut" || name == "raw" {
                        index += 1;
                        if let Some(Token::Ident(name)) = value.get(index).map(|item| &item.token)
                            && name == "mut"
                        {
                            index += 1;
                        }
                    }
                }
                continue;
            }
            Token::Punct('[') | Token::Punct('(') => return group(value, 0),
            Token::Ident(_) | Token::Param(_) | Token::Number(_) => {
                index += 1;
                // A path keeps every segment and then its own arguments, so
                // `alloc::Vec<u8>` is one argument and not three.
                while let Some(Token::Punct(':')) = value.get(index).map(|item| &item.token) {
                    index += 1;
                    if let Some(Token::Ident(_)) = value.get(index).map(|item| &item.token) {
                        index += 1;
                    }
                }
                if let Some(Token::Punct('<')) = value.get(index).map(|item| &item.token) {
                    return group(value, index);
                }
                return Some(index);
            }
            _ => return None,
        }
    }
}

/// Returns the index after the balanced group that opens at `open`.
fn group(value: &[Spanned], open: usize) -> Option<usize> {
    let Token::Punct(first) = value.get(open)?.token else {
        return None;
    };
    let close = match first {
        '[' => ']',
        '(' => ')',
        '<' => '>',
        _ => return None,
    };
    let mut depth = 0usize;
    for (index, item) in value.iter().enumerate().skip(open) {
        let Token::Punct(character) = item.token else {
            continue;
        };
        if character == first {
            depth += 1;
        } else if character == close {
            depth -= 1;
            if depth == 0 {
                return Some(index + 1);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::match_key;

    fn bound(key: &str, actual: &str, name: &str) -> Option<String> {
        match_key(key, actual).and_then(|map| map.get(name).cloned())
    }

    #[test]
    fn a_parameter_matches_one_element_type() {
        assert_eq!(bound("*[$T]", "*[i32]", "T").as_deref(), Some("i32"));
    }

    #[test]
    fn a_parameter_matches_one_generic_argument() {
        assert_eq!(
            bound("*mut $W", "*mut Vec<u8>", "W").as_deref(),
            Some("Vec<u8>")
        );
    }

    #[test]
    fn a_qualifed_argument_stays_one_atom() {
        assert_eq!(
            bound("*[ $T ]", "*[ alloc :: Vec < u8 > ]", "T").as_deref(),
            Some("alloc :: Vec < u8 >")
        );
    }

    #[test]
    fn a_repeated_parameter_must_match_the_same_type() {
        assert!(match_key("($T, $T)", "(i32, i32)").is_some());
        assert!(match_key("($T, $T)", "(i32, u8)").is_none());
    }

    #[test]
    fn a_region_is_erased() {
        assert!(match_key("*mut 'a $T", "*mut Vec<u8>").is_some());
        assert!(match_key("*'a $T", "*Vec<u8>").is_some());
    }

    #[test]
    fn exclusivity_is_part_of_the_match() {
        assert!(match_key("*[$T]", "*mut [i32]").is_none());
        assert!(match_key("*mut $T", "*Foo").is_none());
    }

    #[test]
    fn a_different_type_does_not_match() {
        assert!(match_key("*str", "*[u8]").is_none());
        assert!(match_key("i32", "u32").is_none());
    }

    #[test]
    fn a_key_without_parameters_matches_only_itself() {
        assert!(match_key("*str", "*str").is_some());
        assert!(match_key("str", "*str").is_none());
    }
}

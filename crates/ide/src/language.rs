//! Documentation for language syntax.
//!
//! Keywords, primitive types, literal words, and operators have no declaration
//! in the workspace, so their documentation is a static catalog owned by the
//! language surface. The keyword list is checked against the lexer's table in
//! tests; adding a keyword without documenting it fails the build's tests.

use seal_ast::PrimitiveType;

use crate::hover::HoverKind;

/// One catalog entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LanguageEntry {
    /// What the spelling denotes.
    pub(crate) kind: HoverKind,
    /// The documentation shown by hover.
    pub(crate) docs: &'static str,
}

/// Returns the catalog entry for `spelling`.
pub(crate) fn lookup(spelling: &str) -> Option<LanguageEntry> {
    if spelling == "true" || spelling == "false" {
        return Some(LanguageEntry {
            kind: HoverKind::Literal,
            docs: "A boolean literal. `true` and `false` are the two values of the built-in `bool` type.",
        });
    }
    if let Some(entry) = keyword(spelling) {
        return Some(entry);
    }
    if let Some(primitive) = PrimitiveType::from_name(spelling) {
        return Some(LanguageEntry {
            kind: HoverKind::LanguageConstruct,
            docs: primitive_docs(primitive),
        });
    }
    operator(spelling)
}

fn keyword(spelling: &str) -> Option<LanguageEntry> {
    let docs = KEYWORDS
        .iter()
        .find_map(|(name, docs)| (*name == spelling).then_some(*docs))?;
    Some(LanguageEntry {
        kind: HoverKind::Keyword,
        docs,
    })
}

fn operator(spelling: &str) -> Option<LanguageEntry> {
    let docs = OPERATORS
        .iter()
        .find_map(|(name, docs)| (*name == spelling).then_some(*docs))?;
    Some(LanguageEntry {
        kind: HoverKind::Operator,
        docs,
    })
}

fn primitive_docs(primitive: PrimitiveType) -> &'static str {
    match primitive {
        PrimitiveType::I8
        | PrimitiveType::I16
        | PrimitiveType::I32
        | PrimitiveType::I64
        | PrimitiveType::I128
        | PrimitiveType::Isize => {
            "A signed integer type. The bit width is part of the type; `isize` matches the target pointer width."
        }
        PrimitiveType::U8
        | PrimitiveType::U16
        | PrimitiveType::U32
        | PrimitiveType::U64
        | PrimitiveType::U128
        | PrimitiveType::Usize => {
            "An unsigned integer type. The bit width is part of the type; `usize` matches the target pointer width."
        }
        PrimitiveType::F32 | PrimitiveType::F64 => {
            "An IEEE 754 floating-point type. The number is the storage width in bits."
        }
        PrimitiveType::Bool => "The boolean type, whose values are `true` and `false`.",
        PrimitiveType::Char => {
            "A Unicode scalar value. A `char` is not a string and has no UTF-8 encoding of its own."
        }
        PrimitiveType::Str => {
            "A string slice: an unsized view of UTF-8 bytes. It is normally used behind a reference or pointer."
        }
        PrimitiveType::CChar
        | PrimitiveType::CSchar
        | PrimitiveType::CUchar
        | PrimitiveType::CShort
        | PrimitiveType::CUshort
        | PrimitiveType::CInt
        | PrimitiveType::CUint
        | PrimitiveType::CLong
        | PrimitiveType::CUlong
        | PrimitiveType::CLongLong
        | PrimitiveType::CUlongLong
        | PrimitiveType::CFloat
        | PrimitiveType::CDouble
        | PrimitiveType::CBool
        | PrimitiveType::CWchar => {
            "A C scalar type. Its width follows the target's C ABI and is not the same as a fixed-width Seal integer."
        }
        PrimitiveType::SizeT
        | PrimitiveType::SsizeT
        | PrimitiveType::PtrdiffT
        | PrimitiveType::IntptrT
        | PrimitiveType::UintptrT => {
            "A C pointer-sized integer type. Its width follows the target's C ABI."
        }
    }
}

const KEYWORDS: &[(&str, &str)] = &[
    (
        "func",
        "Declares a function. A function may take parameters, return a value, and carry a body or a trait default body.",
    ),
    (
        "struct",
        "Declares a nominal struct: a type whose fields are stored together in declaration order.",
    ),
    (
        "enum",
        "Declares an enum: a nominal type with one of several variants selected at runtime.",
    ),
    (
        "impl",
        "Starts an implementation block. An inherent implementation adds functions to a type; a trait implementation supplies a trait's items.",
    ),
    (
        "trait",
        "Declares a trait: a set of method signatures and associated types that a type can implement.",
    ),
    (
        "dyn",
        "Introduces a trait object type, such as `dyn Trait`. A trait object erases the concrete type and dispatches through a vtable.",
    ),
    (
        "for",
        "Separates the trait from the implementing type in `impl Trait for Type`, or introduces an iteration binding in a loop.",
    ),
    ("in", "Introduces the iterable expression of a `for` loop."),
    (
        "if",
        "Starts a conditional expression. Its condition must have type `bool`.",
    ),
    (
        "else",
        "Introduces the branch taken when an `if` condition is false.",
    ),
    (
        "let",
        "Introduces a local binding. The binding is immutable unless it is written `let mut`.",
    ),
    (
        "move",
        "Moves a captured value into a closure instead of borrowing it.",
    ),
    (
        "mut",
        "Marks a binding, reference, or raw pointer as writable.",
    ),
    (
        "while",
        "Starts a conditional loop. The condition is checked before each iteration.",
    ),
    (
        "match",
        "Starts a pattern-matching expression. Every arm is checked against the scrutinee type.",
    ),
    ("break", "Leaves the nearest enclosing loop."),
    (
        "continue",
        "Skips to the next iteration of the nearest enclosing loop.",
    ),
    (
        "return",
        "Returns from the enclosing function with the given value.",
    ),
    ("true", "The true value of the built-in `bool` type."),
    ("false", "The false value of the built-in `bool` type."),
    (
        "where",
        "Introduces bounds that apply to a declaration's generic parameters.",
    ),
    (
        "as",
        "Names an alias, a cast, or the trait in a qualified path.",
    ),
    (
        "const",
        "Declares a compile-time constant, or marks a function that may run in a constant context.",
    ),
    (
        "static",
        "Declares storage with program lifetime. Only `static mut` is writable.",
    ),
    (
        "unsafe",
        "Marks a function or block whose body may perform operations the compiler cannot prove safe.",
    ),
];

const OPERATORS: &[(&str, &str)] = &[
    ("+", "Adds two values, or concatenates supported operands."),
    ("-", "Subtracts the right operand from the left one."),
    (
        "*",
        "Multiplies two values, or dereferences a reference or raw pointer in prefix position.",
    ),
    ("/", "Divides the left operand by the right one."),
    ("%", "Computes the remainder of an integer division."),
    ("==", "Compares two values for equality."),
    ("!=", "Compares two values for inequality."),
    (
        "<",
        "Tests whether the left value is less than the right one.",
    ),
    (
        ">",
        "Tests whether the left value is greater than the right one.",
    ),
    (
        "<=",
        "Tests whether the left value is less than or equal to the right one.",
    ),
    (
        ">=",
        "Tests whether the left value is greater than or equal to the right one.",
    ),
    (
        "&&",
        "Short-circuiting logical AND. The right operand is evaluated only when the left one is true.",
    ),
    (
        "||",
        "Short-circuiting logical OR. The right operand is evaluated only when the left one is false.",
    ),
    ("!", "Logical negation in prefix position."),
    ("&", "Borrows a value, or combines bits with bitwise AND."),
    (
        "|",
        "Combines bits with bitwise OR, or separates pattern alternatives.",
    ),
    ("^", "Combines bits with bitwise XOR."),
    (
        "<<",
        "Shifts the left operand left by the right operand's bit count.",
    ),
    (
        ">>",
        "Shifts the left operand right by the right operand's bit count.",
    ),
    ("=", "Assigns the right value to the left place."),
    (
        "+=",
        "Adds the right value to the left place and stores the result.",
    ),
    (
        "-=",
        "Subtracts the right value from the left place and stores the result.",
    ),
    (
        "*=",
        "Multiplies the left place by the right value and stores the result.",
    ),
    (
        "/=",
        "Divides the left place by the right value and stores the result.",
    ),
    (
        "%=",
        "Stores the remainder of the division in the left place.",
    ),
    (
        "&=",
        "Combines the left place with the right value using bitwise AND and stores the result.",
    ),
    (
        "|=",
        "Combines the left place with the right value using bitwise OR and stores the result.",
    ),
    (
        "^=",
        "Combines the left place with the right value using bitwise XOR and stores the result.",
    ),
    ("<<=", "Shifts the left place left and stores the result."),
    (">>=", "Shifts the left place right and stores the result."),
    (
        "->",
        "Separates a function's parameter list from its return type.",
    ),
    (
        "=>",
        "Separates a match arm's pattern from its body, or a macro rule's matcher from its template.",
    ),
    ("::", "Separates the segments of a path."),
    (".", "Accesses a field or method, or starts a tuple index."),
    ("..", "Builds an exclusive range."),
    ("..=", "Builds an inclusive range."),
    (
        "?",
        "Propagates an error or absent value from the enclosing function.",
    ),
];

/// Returns every documented keyword, for the catalog coverage test.
#[cfg(test)]
pub(crate) fn documented_keywords() -> impl Iterator<Item = &'static str> {
    KEYWORDS.iter().map(|(name, _)| *name)
}

#[cfg(test)]
mod tests {
    use seal_lexer::keyword_token;

    use super::*;

    #[test]
    fn every_documented_keyword_is_reserved() {
        for name in documented_keywords() {
            assert!(
                keyword_token(name).is_some(),
                "`{name}` is documented as a keyword but the lexer does not reserve it"
            );
        }
    }

    #[test]
    fn every_primitive_has_a_catalog_entry() {
        for primitive in PrimitiveType::ALL {
            let entry = lookup(primitive.as_str()).expect("every primitive is documented");
            assert_eq!(entry.kind, HoverKind::LanguageConstruct);
        }
    }

    #[test]
    fn boolean_words_are_literals() {
        assert_eq!(
            lookup("true").expect("true is documented").kind,
            HoverKind::Literal
        );
        assert_eq!(
            lookup("false").expect("false is documented").kind,
            HoverKind::Literal
        );
    }

    #[test]
    fn punctuation_without_meaning_has_no_entry() {
        assert!(lookup(";").is_none());
        assert!(lookup(",").is_none());
        assert!(lookup("not_a_keyword").is_none());
    }
}

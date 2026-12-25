//! The stable diagnostic-code registry.
//!
//! Codes are a public interface: tooling filters on them, and users search for
//! them. Once assigned, a code never changes meaning and is never reused, even
//! if the diagnostic is retired.
//!
//! Ranges are allocated per compiler phase:
//!
//! | Range | Phase |
//! |-------|-------|
//! | `E0xxx` | source loading / lexer |
//! | `E1xxx` | parser |
//! | `E2xxx` | name resolution |
//! | `E3xxx` | type checking |
//! | `E4xxx` | const evaluation / patterns |
//! | `E5xxx` | MIR / ownership |
//! | `E6xxx` | code generation / linking |
//! | `E7xxx` | monomorphization |
//! | `E9xxx` | compiler internals |
//!
//! Warnings are identified by lint name, not by code.

#![warn(missing_docs)]

use seal_diagnostics::DiagCode;

/// A documented diagnostic code.
#[derive(Clone, Copy, Debug)]
pub struct ErrorCode {
    code: &'static str,
    title: &'static str,
    explanation: &'static str,
}

impl ErrorCode {
    /// Returns the stable code text.
    #[inline]
    pub const fn code(self) -> &'static str {
        self.code
    }

    /// Returns the one-line title.
    #[inline]
    pub const fn title(self) -> &'static str {
        self.title
    }

    /// Returns the long-form explanation.
    #[inline]
    pub const fn explanation(self) -> &'static str {
        self.explanation
    }

    /// Returns the code as a diagnostic code.
    ///
    /// The registry is the source of truth for code format; a malformed entry is
    /// caught by the registry's own tests before it can reach this method.
    #[inline]
    pub fn diag_code(self) -> DiagCode {
        DiagCode::new(self.code)
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code)
    }
}

/// The source file is not valid UTF-8.
pub const E0001: ErrorCode = ErrorCode {
    code: "E0001",
    title: "source file is not valid UTF-8",
    explanation: "\
Seal source files must be encoded as UTF-8. Unlike some languages, Seal does not
guess an encoding from the locale: a file with invalid UTF-8 is rejected, because
byte offsets in diagnostics and debug information would otherwise be ambiguous.

This error reports the first byte offset that is not part of a valid UTF-8
sequence. Convert the file to UTF-8 (most editors do this by default) and rebuild.",
};

/// The source file exceeds the compiler's size limit.
pub const E0002: ErrorCode = ErrorCode {
    code: "E0002",
    title: "source file is too large",
    explanation: "\
Source positions are 32-bit, so a single file cannot exceed the position space.
The limit is far above any source file a human writes; exceeding it usually
indicates that the wrong file was passed to the compiler (for example, a data or
binary file).

Split the input or verify the path passed to `sealc`.",
};

/// The source file could not be read.
pub const E0003: ErrorCode = ErrorCode {
    code: "E0003",
    title: "could not read source file",
    explanation: "\
The compiler could not read the path given on the command line. The attached note
contains the operating-system error: the file may not exist, may be a directory,
or may lack read permission.

Check the path and the file permissions, then rebuild.",
};

/// A character that cannot start any token.
pub const E0004: ErrorCode = ErrorCode {
    code: "E0004",
    title: "invalid character",
    explanation: "\
The lexer found a code point that cannot start a token. Common causes are a
stray punctuation character from another language, non-ASCII whitespace (such as
a no-break space pasted from a document), or an invisible format character.

Seal accepts only ASCII space, tab, line feed, and carriage-return/line-feed as
whitespace. Replace the character with its ASCII equivalent, or remove it. A
bidirectional control character is reported separately as E0012.",
};

/// An escape sequence is malformed.
pub const E0005: ErrorCode = ErrorCode {
    code: "E0005",
    title: "invalid escape sequence",
    explanation: "\
Escape sequences inside string and character literals must be well formed. Seal
supports `\\0`, `\\t`, `\\n`, `\\r`, `\\\"`, `\\'`, `\\\\`, `\\xNN` with exactly two
hexadecimal digits and a value up to 0x7F, and `\\u{...}` with one to six hex
digits naming a Unicode scalar value.

A backslash followed by a newline continues a string literal and skips the
following whitespace; it is not allowed in character literals. Unknown escapes,
missing braces, surrogates, and out-of-range code points are all reported here.",
};

/// A string literal is not terminated.
pub const E0006: ErrorCode = ErrorCode {
    code: "E0006",
    title: "unterminated string literal",
    explanation: "\
A string literal starts with a double quote and must end on the same line, unless
the newline is escaped with a trailing backslash. The parser reached a line break
or the end of the file before the closing quote.

Add the closing `\"`. A line break inside a string must be written as `\\n`, or
escaped with a backslash at the end of the line to continue the literal.",
};

/// A numeric literal is malformed.
pub const E0007: ErrorCode = ErrorCode {
    code: "E0007",
    title: "malformed numeric literal",
    explanation: "\
Numeric literals must follow one of the supported shapes: decimal digits, `0b`
binary, `0o` octal, or `0x` hexadecimal, optionally followed by a decimal part
and an exponent for decimal floats. Base prefixes are lowercase.

Separators (`_`) may appear only between two digits, never at the start, at the
end, next to a decimal point, next to an exponent marker, or next to a suffix.
A prefixed literal cannot have a decimal point, and an exponent needs at least
one digit after an optional sign.",
};

/// A numeric suffix is not a known type suffix.
pub const E0008: ErrorCode = ErrorCode {
    code: "E0008",
    title: "invalid numeric suffix",
    explanation: "\
A numeric literal may end with the name of a fixed-width numeric type: `i8`,
`i16`, `i32`, `i64`, `i128`, `isize`, `u8`, `u16`, `u32`, `u64`, `u128`, `usize`,
`f32`, or `f64`. Integer literals accept integer suffixes, and float literals
accept `f32` or `f64`. Anything else attached to the digits is a syntax error,
not a separate identifier.

Remove the suffix or spell one of the supported type names.",
};

/// A numeric literal does not fit its type.
pub const E0009: ErrorCode = ErrorCode {
    code: "E0009",
    title: "numeric literal out of range",
    explanation: "\
Every integer literal must fit in 128 bits, the widest integer Seal supports,
and every float literal must be finite in `f64` (or in `f32` when the literal has
an `f32` suffix).

Use a smaller value, split the computation into several literals, or choose a
wider type. Values that overflow a narrower suffix such as `u8` are diagnosed
later, when the literal's type is known.",
};

/// A character literal is malformed.
pub const E0010: ErrorCode = ErrorCode {
    code: "E0010",
    title: "malformed character literal",
    explanation: "\
A character literal contains exactly one Unicode scalar value between single
quotes, for example `'a'`, `'é'`, or `'\\u{1F980}'`. It cannot be empty, cannot
contain more than one scalar value, and must be closed before the end of the
line.

For text with more than one character use a string literal (`\"ab\"`). A
grapheme that looks like one character may still be several scalar values, such
as a letter followed by a combining accent.",
};

/// A block comment is not terminated.
pub const E0011: ErrorCode = ErrorCode {
    code: "E0011",
    title: "unterminated block comment",
    explanation: "\
Block comments start with `/*` and end with `*/`, and they nest. The opening
comment of the report is the one still looking for its closing delimiter when
the end of the file was reached.

Add the missing `*/`. Nested comments are useful for commenting out code that
already contains block comments; every opener needs its own closer.",
};

/// A bidirectional control character appears in the source.
pub const E0012: ErrorCode = ErrorCode {
    code: "E0012",
    title: "bidirectional control character",
    explanation: "\
The source contains one of the Unicode bidirectional formatting characters
(U+202A to U+202E and U+2066 to U+2069). They reorder how text is displayed
without changing the bytes the compiler reads, which lets code display one way
and behave another (CVE-2021-42574, Trojan Source).

Seal rejects these characters everywhere, including comments and string
literals. If a string must contain one at runtime, write it with a Unicode escape
such as `\\u{202E}` instead of embedding the character.",
};

/// A literal contains a raw control character.
pub const E0013: ErrorCode = ErrorCode {
    code: "E0013",
    title: "invalid character in literal",
    explanation: "\
String and character literals cannot contain raw control characters such as NUL,
vertical tab, or DEL. They are invisible in most editors, hide what the literal
actually contains, and are easy to introduce by pasting data.

Write the character with an escape sequence instead: `\\0` for NUL, `\\t` for
tab, `\\n` for a newline, or `\\u{...}` for an arbitrary code point. A tab is
allowed literally inside a string, but `\\t` is clearer.",
};

/// The parser expected a top-level item.
pub const E1001: ErrorCode = ErrorCode {
    code: "E1001",
    title: "expected an item",
    explanation: "\
A source file is a sequence of items, and the only item Seal currently defines is
a function declaration. The parser found a token that cannot start one.

Start the declaration with `func`, or remove the stray text. Items are not nested:
functions are declared at the top level of the file, never inside another function.",
};

/// The parser expected a particular token.
pub const E1002: ErrorCode = ErrorCode {
    code: "E1002",
    title: "expected a token",
    explanation: "\
The grammar required a specific token at this point, such as a `;`, `)`, `}`, or
`->`, but the parser found something else. The message names the expected token
and the token that was found.

Check the surrounding delimiters. Because Seal statements are terminated by `;`,
a missing semicolon is the most common cause of this error.",
};

/// The parser expected an expression.
pub const E1003: ErrorCode = ErrorCode {
    code: "E1003",
    title: "expected an expression",
    explanation: "\
An expression was required but the parser found a token that cannot start one.
Expressions are literals, names, parenthesized expressions, calls, and unary or
binary operations on those.

A common cause is a missing operand, as in `let x = ;`, or an operator from
another language. Add an operand or remove the operator.",
};

/// The parser expected a type.
pub const E1004: ErrorCode = ErrorCode {
    code: "E1004",
    title: "expected a type",
    explanation: "\
A type annotation needs a type name after the `:` or `->`. Seal currently has the
integer types, `f32`, `f64`, `bool`, `char`, `str`, and pointer types written
`*T`.

Write one of those names, or a pointer to one. Names that are not built-in types
are reported here too, because user-defined types do not exist yet.",
};

/// The parser expected an identifier.
pub const E1005: ErrorCode = ErrorCode {
    code: "E1005",
    title: "expected an identifier",
    explanation: "\
This position needs a name: a function name, a parameter name, or a binding name.
The parser found a keyword, a literal, or punctuation instead.

A keyword is reserved by the language and cannot name anything, so a program
that used one as an identifier must rename it. Identifiers start with a letter
or `_` and continue with letters, digits, and underscores; Unicode identifiers
are accepted.",
};

/// An assignment or update has a target that cannot be assigned.
pub const E1006: ErrorCode = ErrorCode {
    code: "E1006",
    title: "invalid assignment target",
    explanation: "\
The left side of an assignment, or the operand of `++`/`--`, must be a place: a
variable name (possibly parenthesized). Literals, calls, and arithmetic results
are values, not places, so they cannot be assigned to.

Assign to a `let` binding instead, or remove the operation.",
};

/// A `let` binding has neither a type nor an initializer.
pub const E1007: ErrorCode = ErrorCode {
    code: "E1007",
    title: "let binding needs a type or an initializer",
    explanation: "\
`let x;` leaves the compiler with no way to know the binding's type. A binding
must either have a type annotation (`let x: i32;`) or an initializer
(`let x = 1;`), or both.

Add one of them. The initializer can still be assigned later, so a type-only
binding is useful when the first assignment is conditional.",
};

/// Recursive syntax exceeds the parser's nesting limit.
pub const E1008: ErrorCode = ErrorCode {
    code: "E1008",
    title: "code is nested too deeply",
    explanation: "\
The parser protects the process stack with a nesting limit for expressions and
types. Valid programs stay far below it; hitting the limit usually means deeply
nested parentheses, unary operators, or pointer types, such as generated code.

Simplify the expression or split it into several `let` bindings. The limit exists
so malformed or hostile input reports an error instead of crashing the compiler.",
};

/// An array length is not a supported constant expression.
pub const E1009: ErrorCode = ErrorCode {
    code: "E1009",
    title: "invalid array length",
    explanation: "\
A fixed-size array is written `[T; N]`, where `N` is the number of elements.
The grammar accepts a non-negative integer literal, a const generic parameter
in scope, or a braced constant expression `{ ... }`; the expression may use
arithmetic, casts, const functions, and associated constants. A negative
literal at the top level, a non-constant expression, or malformed syntax is
rejected before lowering. A computed length that is negative, overflows, or
exceeds `u32::MAX` is reported as `E3158` instead.

Write a literal such as `[i32; 4]` or `[0u8; 16]`, a const parameter such as
`[u8; N]` inside a declaration with `const N: usize`, or a braced expression
such as `[u8; { N + 1 }]`. The literal may be unsuffixed or suffixed `usize`.",
};

/// A variant field list is malformed.
pub const E1010: ErrorCode = ErrorCode {
    code: "E1010",
    title: "invalid variant field list",
    explanation: "\
A variant declares either positional fields (`Some(i32)`), named fields
(`Circle { radius: i32 }`), or no fields at all (`Empty`). The three forms cannot
be mixed: positional fields have no names, so a braced list after them would
have nothing to bind, and a positional list without a type has no field.

Write one form. An empty positional list is a unit variant: write `Empty` rather
than `Empty()`. A positional field is written as its type alone; names belong in
the braced form.",
};

/// A pattern is malformed.
pub const E1011: ErrorCode = ErrorCode {
    code: "E1011",
    title: "invalid pattern",
    explanation: "\
A match arm starts with a pattern. Seal patterns are `_`, a binding name, a
scalar literal (`0`, `-1`, `'x'`, `true`), a qualified enum variant such as
`Option::Some(value)`, or alternatives joined by `|`.\n\nA string cannot be a pattern because comparing text needs a runtime operation
that Seal does not define. An enum variant must always be written with its enum
name, as in `Mode::On`; a bare variant name is a binding.\n\nFix the pattern syntax, or use `_` when the arm ignores the value.",
};

/// A `const` or `static` declaration is incomplete.
pub const E1012: ErrorCode = ErrorCode {
    code: "E1012",
    title: "incomplete const or static declaration",
    explanation: "\
A `const` or `static` declaration always states its type and its initializer: the
type is the contract every use relies on, and the initializer is the value the
compiler evaluates. There is no inference from a later assignment, and the value
is never left uninitialized.

Write both, as in `const LIMIT: usize = 1024;` or `static FLAG: bool = false;`.",
};

/// A mutable static is written in an invalid form.
pub const E1013: ErrorCode = ErrorCode {
    code: "E1013",
    title: "invalid mutable static form",
    explanation: "\
`mut` is a modifier of `static`, not a separate item keyword. Seal has no
`const mut`, no `mut static`, and no second `mut`; only `static mut NAME: T =
value;` declares mutable global storage.

Write `static mut` for mutable storage and plain `static` for read-only storage.
A block-scope declaration follows the same spelling.",
};

/// A const or static declaration appears in an unsupported position.
pub const E1014: ErrorCode = ErrorCode {
    code: "E1014",
    title: "declaration is not allowed here",
    explanation: "\
A `const` or `static` item appears at file scope, and may also be a declaration
statement inside a block. `const func` is a file-scope item only, and no
const/static declaration may appear inside an expression, a parameter list, or
a trait implementation body.

Move the declaration to file scope, or use a block-scope `const`/`static`
statement where a local value is intended.",
};

/// An `extern` declaration names a native union.
pub const E1015: ErrorCode = ErrorCode {
    code: "E1015",
    title: "`extern union` is not a native union",
    explanation: "\
`union Name { ... }` declares a Seal union. A union under `extern` would claim
two incompatible things at once: an untagged Seal aggregate whose active field
the compiler tracks, and a C union whose active member only the C side knows.
The external ABI surface therefore rejects the spelling instead of guessing.\n\nWrite `union Name { ... }` for a Seal union. A C union crosses the boundary
through a pointer or an opaque external type, not as a native declaration.",
};

/// A trait implementation declares a constant method.
pub const E1016: ErrorCode = ErrorCode {
    code: "E1016",
    title: "a trait implementation cannot declare a `const func`",
    explanation: "\
A `const func` is a function that constant evaluation may call: its body obeys
the constant-context rules and the compiler may run it while evaluating a
`const` or `static`. An inherent method may opt into that contract because it
belongs to the type. A trait method does not: the trait declares only a
callable signature, its implementations may provide either a constant or a
runtime body, and a caller through the trait sees only the trait's contract.
Accepting `const` in an implementation would promise constant evaluation to
callers that the trait never offered it to.\n\nRemove `const` from the implementation. If a compile-time constructor is
needed, declare it as an inherent `const func` on the type and call it through
the type's name.",
};

/// An attribute is malformed.
pub const E1017: ErrorCode = ErrorCode {
    code: "E1017",
    title: "invalid attribute syntax",
    explanation: "\
An attribute starts with `@`, a name, and an optional parenthesized argument
list. The argument list accepts comma-separated string, integer, and boolean
literals or paths; named arguments use `name: value`. Nesting, arbitrary
expressions, and negative or floating literals are not part of the attribute
grammar.\n\nWrite a complete attribute such as `@test`, `@deprecated(since: \"0.2.0\")`, or
`@cfg(feature(\"std\"))`, and close the argument list before the declaration
begins. `@cfg` uses the configuration grammar; the other attributes use the
ordinary argument list. A malformed attribute is reported instead of being
silently ignored.",
};

/// `$` appears outside a macro rule.
pub const E1018: ErrorCode = ErrorCode {
    code: "E1018",
    title: "`$` is only allowed inside a macro rule",
    explanation: "\
`$` introduces a capture or a repetition in the matcher and template of a
declarative macro. It is not an operator, a name prefix, or an interpolation
syntax for ordinary code: outside a `macro` rule the compiler cannot know what
should be substituted, so accepting it would require a second meaning for the
same spelling.\n\nRemove the `$`, or move the construct into a `macro` item and write
`$name:kind` in its matcher. A literal dollar sign in a string is written inside
the quotes.",
};

/// `#` appears outside a macro template.
pub const E1019: ErrorCode = ErrorCode {
    code: "E1019",
    title: "`#` is only allowed inside a macro template",
    explanation: "\
`#` escapes one name from the caller in a macro template: `#name` resolves in the
caller's scope instead of the macro's definition site. Outside a template there
is no expansion, no caller, and no hygienic name to escape, so the spelling has
no meaning. It is not a comment marker in Seal.\n\nRemove the `#`, or use it inside the template of a `macro` item. Comments use
`//` and `/* ... */`.",
};

/// A backtick identifier template is malformed.
pub const E1020: ErrorCode = ErrorCode {
    code: "E1020",
    title: "invalid identifier template",
    explanation: "\
An identifier template is written between backticks and builds one name from
fixed text and `$ident` holes, for example `get_$field`. The template must close
with a backtick on the same line, and it may only appear where the expansion
engine expects a name.\n\nClose the template before the line ends, and use it inside a macro template.
Outside a template, write the name directly.",
};

/// A parameter pattern appears in a declaration with no body.
pub const E1021: ErrorCode = ErrorCode {
    code: "E1021",
    title: "parameter pattern requires a function body",
    explanation: "\
A parameter pattern destructures the supplied argument into local bindings. A
declaration without a body, such as a trait method signature ending in `;` or a
host operation declaration, has no body where those bindings could be used, so
only a single parameter name or `_` is accepted there.\n\nUse a single parameter name in the declaration and destructure it inside each
body, or add a default body to the declaration.",
};

/// `let ... else` has no initializer expression.
pub const E1022: ErrorCode = ErrorCode {
    code: "E1022",
    title: "`let ... else` requires an initializer",
    explanation: "\
The `else` block of a `let` binding handles the values for which the pattern
does not match, so the binding must have a value to test. Writing `else`
immediately after the pattern or type annotation leaves the pattern with
nothing to match against.\n\nWrite `let pattern = value else { ... };`, or remove the `else` block and add a
later assignment for a binding without an initializer.",
};

/// A closure parameter has an unparenthesized top-level or-pattern.
pub const E1023: ErrorCode = ErrorCode {
    code: "E1023",
    title: "parenthesize an or-pattern in a closure parameter",
    explanation: "\
A closure parameter list uses `|` to close the list, so a top-level `|`
alternative inside a parameter pattern cannot be told apart from the closing
delimiter. Parentheses make the pattern boundary explicit and keep the closure
parameter list unambiguous.\n\nWrite `|(A | B)|` (or another parenthesized form) instead of `|A | B|`.",
};

/// A definition is declared twice in the same scope.
pub const E2001: ErrorCode = ErrorCode {
    code: "E2001",
    title: "duplicate definition",
    explanation: "\
Names must be unique within their scope. Two functions with the same name, or two
parameters with the same name, make every reference ambiguous.

A `let` binding is different: `let x = 1; let x = 2;` is allowed and shadows the
first binding from the second declaration onwards. Shadowing is intentional,
while redeclaring a function or a parameter is not. Rename one of the
definitions.",
};

/// A name does not resolve in the current scope.
pub const E2002: ErrorCode = ErrorCode {
    code: "E2002",
    title: "cannot find name in this scope",
    explanation: "\
Every name used as a value must be declared before it is used, except functions,
which may be declared later in the file. A `let` binding is only visible after
its own declaration, and only inside the block that declares it; an `if` or
`while` body cannot leak names to the code after it.

Declare the name with `let`, define a function with `func`, or move the use into
the scope where the name exists. A binding is not visible in its own initializer,
so `let x = x;` reads an outer `x` and fails when there is none.",
};

/// A `break` appears outside any loop.
pub const E2003: ErrorCode = ErrorCode {
    code: "E2003",
    title: "break outside of a loop",
    explanation: "\
`break` exits the innermost `while` loop whose body contains it. A `break` at the
top level of a function body has no loop to exit, so the compiler rejects it.

Move the statement inside a `while` body, or remove it if the loop was deleted.
`break` inside an `if` that is itself inside a loop is fine: the enclosing loop
is still the target.",
};

/// A `continue` appears outside any loop.
pub const E2004: ErrorCode = ErrorCode {
    code: "E2004",
    title: "continue outside of a loop",
    explanation: "\
`continue` starts the next iteration of the innermost `while` loop whose body
contains it. A `continue` at the top level of a function body has no loop to
continue, so the compiler rejects it.

Move the statement inside a `while` body, or remove it. `continue` inside an `if`
that is itself inside a loop targets the enclosing loop and is accepted.",
};

/// Two nominal types share one name.
pub const E2005: ErrorCode = ErrorCode {
    code: "E2005",
    title: "type is defined twice",
    explanation: "\
Struct names live in the type namespace and must be unique in a program. Two
structs with the same name would make every written type ambiguous.

Rename one of the declarations. A struct and a function may share a name,
because they live in different namespaces.",
};

/// A struct declares the same field name twice.
pub const E2006: ErrorCode = ErrorCode {
    code: "E2006",
    title: "field is declared twice",
    explanation: "\
Each field name identifies exactly one field inside a struct. Declaring the name
twice would make field access and struct literals depend on declaration order.

Rename or remove one of the fields.",
};

/// A field access or literal names a field the struct does not have.
pub const E2007: ErrorCode = ErrorCode {
    code: "E2007",
    title: "no such field",
    explanation: "\
Field access and struct literals name fields of a known struct type. A name that
the struct does not declare cannot refer to storage.

Check the spelling against the struct declaration. Fields are resolved by name,
so a misspelled field is rejected even when another field has a similar type.",
};

/// A struct literal mentions one field more than once.
pub const E2008: ErrorCode = ErrorCode {
    code: "E2008",
    title: "field is specified twice",
    explanation: "\
A struct literal builds one value per field. Specifying a field twice would make
the result depend on which initializer wins, so the compiler rejects it.

Write each field exactly once.",
};

/// A struct literal omits a field.
pub const E2009: ErrorCode = ErrorCode {
    code: "E2009",
    title: "missing field in struct literal",
    explanation: "\
A struct value must initialize every field, because safe code never observes
uninitialized storage. Seal has no default values and no `..base` update syntax,
so each field appears in the literal.

Add the missing initializer.",
};

/// A type name is used where a value is required.
pub const E2010: ErrorCode = ErrorCode {
    code: "E2010",
    title: "type name used as a value",
    explanation: "\
A struct name introduces a type, not a value: it has no size and cannot be
stored. Constructing a value requires a struct literal such as `Point { x: 1 }`.

Use the name in a type position, or write a literal in a value position.",
};

/// A value name is used where a type is required.
pub const E2011: ErrorCode = ErrorCode {
    code: "E2011",
    title: "expected a type, found a value",
    explanation: "\
Type positions accept primitive types, references, and struct names. A function
or binding is a value and does not name a type, so it cannot appear in an
annotation, parameter, field, or return type.

Replace the name with a type, such as `i32` or `*Point`.",
};

/// A field is accessed on a value that is not a place.
pub const E2012: ErrorCode = ErrorCode {
    code: "E2012",
    title: "field access requires a place",
    explanation: "\
Fields live inside storage: a binding, a parameter, a dereference, or another
field. A computed value such as a struct literal or a call result has no storage
to project, and Seal does not create hidden temporaries for field access.

Store the value in a `let` binding and access the field through that binding.",
};

/// An index expression is applied to a value with no storage.
pub const E2013: ErrorCode = ErrorCode {
    code: "E2013",
    title: "indexing requires a place",
    explanation: "\
An array index selects storage inside an array: a binding, a parameter, a
dereference, a field, or another index. A computed value such as an array
literal or a call result has no storage to project, and Seal does not create
hidden temporaries for indexing.

Store the array in a `let` binding and index that binding.",
};

/// The built-in `len` received the wrong number of arguments.
pub const E2014: ErrorCode = ErrorCode {
    code: "E2014",
    title: "wrong number of arguments to `len`",
    explanation: "\
`len` is a built-in operator that reads the length stored in a slice reference.
It takes exactly one argument, the `*[T]` or `*mut [T]` value whose length is
needed; it has no second form and no optional arguments.

Pass one slice reference, as in `len(values)`, or remove the extra arguments.
A user function named `len` shadows the built-in and is called normally.",
};

/// An `impl` block names a type that cannot receive inherent methods.
pub const E2015: ErrorCode = ErrorCode {
    code: "E2015",
    title: "invalid impl target",
    explanation: "\
An implementation attaches methods to one nominal struct declared in the same
module. The name after `impl` must be that struct, not a primitive, a reference,
a function, or an undeclared name. The `impl Trait for Type` form names the
trait first and the struct after `for`; the struct is the target validated here.\n\nDeclare the struct with `struct`, then write `impl StructName { ... }` or
`impl TraitName for StructName { ... }`.",
};

/// A method receiver has an invalid declaration.
pub const E2016: ErrorCode = ErrorCode {
    code: "E2016",
    title: "invalid method receiver",
    explanation: "\
A method is an impl function whose first parameter is named `self`. The receiver
is written either with a shorthand (`self`, `*self`, `*mut self`, optionally
with a region as in `*'a self`) or with its type (`self: Point`, `self: *Point`,
`self: *mut Point`). The type must be the type named by the impl block. `self`
cannot appear in any other position.\n\nWrite the receiver as the first parameter, or remove `self` to make the
function associated.",
};

/// One impl block declares the same function name twice.
pub const E2017: ErrorCode = ErrorCode {
    code: "E2017",
    title: "associated function is defined twice",
    explanation: "\
Methods and associated functions share one namespace per type. Two functions
with the same name in an impl block, or across several impl blocks for the same
type, are ambiguous: a call could not choose one.\n\nRename one of the functions, or remove it.",
};

/// A qualified path names a function the type does not define.
pub const E2018: ErrorCode = ErrorCode {
    code: "E2018",
    title: "no such associated function",
    explanation: "\
A qualified path such as `Point::new` or `i32::zero` names an associated
function declared in an impl block for the qualifier type, either inherent or as
part of a trait implementation. A primitive qualifier selects the impl for its
canonical type, so `c_int::zero` and `i32::zero` reach the same function. The
name must be one of those functions, and it must not take a `self` receiver.\n\nCheck the name and the impl blocks, or call an instance method on a value.",
};

/// A qualified path names an instance method and omits its receiver.
pub const E2019: ErrorCode = ErrorCode {
    code: "E2019",
    title: "method called as an associated function",
    explanation: "\
The function named by this qualified path is an instance method, because its
first parameter is `self`. It needs a receiver value and is called with `.`, as
in `point.sum()`. The qualifier may be a nominal type or a primitive scalar; a
primitive method is still called on a value, as in `number.show()`.\n\nCall the method on a value, or make the function associated by removing its
`self` parameter.",
};

/// An `impl Trait for Type` block names a trait that is not declared.
pub const E2020: ErrorCode = ErrorCode {
    code: "E2020",
    title: "cannot find the trait for this impl",
    explanation: "\
An impl block with the `Trait for Type` form names a trait declared in the same
file. The name after `impl` must be that trait, not a struct, a function, or an
undeclared name.\n\nDeclare the trait with `trait`, then write `impl Trait for Type { ... }`. An
inherent impl omits the trait and keeps only the type: `impl Type { ... }`.",
};

/// One trait is implemented twice for the same type.
pub const E2021: ErrorCode = ErrorCode {
    code: "E2021",
    title: "trait is implemented twice for one type",
    explanation: "\
A type has exactly one implementation of each trait. Two `impl Trait for Type`
blocks would define the trait's methods twice, and a call would have no way to
choose between them.\n\nRemove one of the impl blocks, or merge their functions into a single block.",
};

/// An impl block omits a method the trait declares.
pub const E2022: ErrorCode = ErrorCode {
    code: "E2022",
    title: "trait method is not implemented",
    explanation: "\
A trait method may declare a default body. An impl may omit only those methods
and inherits the body; a method without a default must be supplied, with the
name and the signature the trait declares.\n\nAdd the missing function to the impl block, give the trait method a default
body, or remove the method from the trait declaration.",
};

/// An impl block defines a function the trait does not declare.
pub const E2023: ErrorCode = ErrorCode {
    code: "E2023",
    title: "function is not declared by the trait",
    explanation: "\
An `impl Trait for Type` block implements exactly the methods of that trait. A
function the trait does not declare does not belong to the trait implementation:
other code would never reach it through the trait.\n\nMove the function into an inherent `impl Type` block, or declare it in the trait
first.",
};

/// An impl function does not match the trait signature.
pub const E2024: ErrorCode = ErrorCode {
    code: "E2024",
    title: "trait method does not match its declaration",
    explanation: "\
An implementation must reproduce every method signature exactly: the same
receiver kind, the same parameter types in the same order, the same return type,
and the same `unsafe` marker. Seal has no overloading and no implicit
conversions between method parameter types, so a mismatch would make the trait's
guarantee untrue for one implementor. An implementation cannot silently make a
safe trait method unsafe, nor call an unsafe method through a safe signature.\n\nIn the trait, write the implementing type as `Self`; in the impl, write the
concrete struct name. Adjust the receiver, parameters, return type, and `unsafe`
marker to match the declaration.",
};

/// `Self` appears where only a trait declaration was expected.
pub const E2025: ErrorCode = ErrorCode {
    code: "E2025",
    title: "`Self` used outside a trait or impl",
    explanation: "\
`Self` names the implementing type of a trait or impl. It has no meaning in a
free function, struct field, or unrelated declaration, where no implementing
type exists.\n\nWrite the concrete type instead, or move the declaration into an
trait or impl: `Point::new()` or `self: *Point`.",
};

/// One trait declaration lists the same method name twice.
pub const E2026: ErrorCode = ErrorCode {
    code: "E2026",
    title: "trait method is declared twice",
    explanation: "\
A trait is a set of method names, and each name identifies exactly one signature.
Declaring a name twice would make the trait's requirement depend on declaration
order and would ask implementors for two functions with one name.\n\nRename one of the methods, or remove the duplicate declaration.",
};

/// A trait name is used as a value or as a type.
pub const E2027: ErrorCode = ErrorCode {
    code: "E2027",
    title: "trait name used as a value or type",
    explanation: "\
A trait declares method signatures: it is not a value, and it is not a type a
value can have. Trait calls resolve statically to the implementation of the
receiver's concrete type, so there is no trait object to store or pass.\n\nName a struct in type position and call a trait method on a value of that
struct. Associated functions declared by a trait are called as `Type::name()`.",
};

/// A call names a method declared by more than one implemented trait.
pub const E2028: ErrorCode = ErrorCode {
    code: "E2028",
    title: "ambiguous trait method",
    explanation: "\
A type may implement several traits, and two of them may declare a method with
the same name. A call through the value's type then has no single target, and
Seal has no syntax for naming the trait, so the call is rejected instead of
picking one by declaration order.\n\nRename one of the trait methods, or remove one of the impl blocks. An inherent
method with the same name takes precedence over every trait method and is not
ambiguous.",
};

/// An enum declares the same variant name twice.
pub const E2029: ErrorCode = ErrorCode {
    code: "E2029",
    title: "enum variant is declared twice",
    explanation: "\
A variant name identifies exactly one variant inside an enum. Declaring the name
twice would make construction, layout order, and pattern matching depend on
declaration order, so the compiler rejects it.\n\nRename or remove one of the variants. Different enums may reuse a variant name,
and a variant name is independent of the field names it carries.",
};

/// A variant name collides with an associated function of the same enum.
pub const E2030: ErrorCode = ErrorCode {
    code: "E2030",
    title: "variant name conflicts with an associated function",
    explanation: "\
`Type::name` resolves through one namespace: it either names an enum variant or
an associated function. Allowing both would make `Type::name` ambiguous and the
result depend on lookup order, so the compiler rejects the collision.\n\nRename the variant or the function.",
};

/// A variant literal starts with a struct name.
pub const E2031: ErrorCode = ErrorCode {
    code: "E2031",
    title: "variant literal names a struct",
    explanation: "\
`Type::Variant { ... }` constructs an enum value: the name before `::` must be an
enum and the name after it one of its variants. A struct has no variants, so the
literal cannot name a value.\n\nConstruct the struct with a plain literal such as `Point { x: 1 }`, or check
that the type before `::` is the enum you meant.",
};

/// A variant literal names a variant the enum does not declare.
pub const E2032: ErrorCode = ErrorCode {
    code: "E2032",
    title: "no such enum variant",
    explanation: "\
A variant literal names a variant of the enum written before `::`. The enum does
not declare that name, so there is no discriminant or field list to use.\n\nCheck the spelling against the enum declaration. Variants are resolved by name,
not by position.",
};

/// A unit variant is constructed with fields.
pub const E2033: ErrorCode = ErrorCode {
    code: "E2033",
    title: "unit variant cannot have fields",
    explanation: "\
A unit variant carries no data: its value is just the discriminant. Writing
`{ ... }` after it would silently discard the initializers and the expressions
that produce them, so the compiler rejects it.\n\nRemove the braces, or declare fields on the variant if it needs to carry data.",
};

/// A variant with fields is written without an initializer list.
pub const E2034: ErrorCode = ErrorCode {
    code: "E2034",
    title: "variant fields are missing",
    explanation: "\
A variant that declares fields must be constructed with its field list: a braced
initializer list for named fields (`Shape::Circle { radius: 1 }`) or
parenthesized arguments for positional fields (`Option::Some(1)`). The bare path
would leave the fields uninitialized, and safe Seal code never observes
uninitialized storage.\n\nAdd the matching field list, or use the variant that carries no fields.",
};

/// A struct literal names an enum.
pub const E2035: ErrorCode = ErrorCode {
    code: "E2035",
    title: "struct literal names an enum",
    explanation: "\
`Name { field: value }` builds a struct. An enum value always carries a
discriminant, so it is built one variant at a time; a literal naming the enum
itself has no variant to store and is rejected.\n\nWrite `Name::Variant { ... }` for named fields, `Name::Variant(...)` for
positional fields, or `Name::Variant` for a unit variant.",
};

/// A positional variant is constructed with named fields.
pub const E2036: ErrorCode = ErrorCode {
    code: "E2036",
    title: "positional variant uses named fields",
    explanation: "\
A variant declared with positional fields, such as `Option::Some(i32)`, takes
positional arguments at construction. Writing `{ ... }` would bind them by name
that the declaration does not have, so the compiler rejects the expression.\n\nWrite the values between parentheses, as in `Option::Some(1)`.",
};

/// A named variant is constructed with positional arguments.
pub const E2037: ErrorCode = ErrorCode {
    code: "E2037",
    title: "named variant uses positional arguments",
    explanation: "\
A variant declared with named fields, such as `Shape::Circle { radius: i32 }`,
takes a braced initializer list. Parenthesized arguments would have no field
names to bind them to, so the compiler rejects the expression.\n\nWrite the initializer list, as in `Shape::Circle { radius: 1 }`.",
};

/// A positional variant receives the wrong number of arguments.
pub const E2038: ErrorCode = ErrorCode {
    code: "E2038",
    title: "wrong number of variant fields",
    explanation: "\
A positional variant is a constructor whose arity is fixed by its declaration.
Every field must receive exactly one argument, in declaration order, because
there are no names to supply them by.\n\nSupply one value per declared field. The diagnostic names the expected and the
actual count.",
};

/// A unit variant is called with parentheses.
pub const E2039: ErrorCode = ErrorCode {
    code: "E2039",
    title: "unit variant is written without parentheses",
    explanation: "\
A unit variant carries no payload, so it is a value rather than a constructor.
Writing `Variant()` would suggest a callable that takes no arguments and would
give the same value two spellings.\n\nWrite the variant without parentheses, as in `Mode::On`.",
};

/// A binding name appears twice in one pattern.
pub const E2040: ErrorCode = ErrorCode {
    code: "E2040",
    title: "binding name appears twice in one pattern",
    explanation: "\
A pattern introduces each binding name at most once. `Some(value, value)` would
ask one name to refer to two fields, so the compiler cannot tell which value a
later use means. A duplicate is rejected even when both fields have the same
type.\n\nRename one binding, or replace it with `_` if the field is not used.",
};

/// Or-pattern alternatives bind different names, types, or modes.
pub const E2041: ErrorCode = ErrorCode {
    code: "E2041",
    title: "or-pattern alternatives bind different values",
    explanation: "\
Every alternative of an or-pattern must bind the same set of names with the same
types and resolved binding modes, because the arm body runs after whichever
alternative matched and has one set of names available. `Some(x) | None` is
rejected because `None` has no `x` to supply, and alternatives that bind `x` by
value on one side and by reference on the other have no single type for `x`.\n\nUse `_` in alternatives that do not need a binding, or bind the same names with
the same types and binding modifiers on every side.",
};

/// A variant pattern uses the wrong field form.
pub const E2042: ErrorCode = ErrorCode {
    code: "E2042",
    title: "variant pattern uses the wrong field form",
    explanation: "\
A variant pattern mirrors the variant declaration. A unit variant is written
bare (`Mode::Off`), a positional variant with parentheses
(`Option::Some(value)`), and a named variant with braces
(`Shape::Circle { radius }`).\n\nWriting fields on a unit variant, or the wrong delimiter for the declared form,
is rejected instead of silently ignoring a field pattern.",
};

/// A variant pattern has the wrong number of fields.
pub const E2043: ErrorCode = ErrorCode {
    code: "E2043",
    title: "wrong number of fields in variant pattern",
    explanation: "\
Every field of a positional variant must be matched by exactly one pattern.
Omitting a field would leave part of the value unaccounted for, and supplying
extra patterns would have nothing to match.\n\nWrite one pattern per declared field, in declaration order, and use `_` for a
field the arm ignores. A named variant pattern must name every field unless it
ends with `..`, which ignores the remaining fields.",
};

/// A named variant pattern names an unknown field.
pub const E2044: ErrorCode = ErrorCode {
    code: "E2044",
    title: "no such field in variant pattern",
    explanation: "\
A named pattern must use the field names the variant declares. A name that the
declaration does not contain cannot match anything and is usually a typo.\n\nCheck the field spelling against the variant declaration.",
};

/// A guard moves or mutably borrows a pattern binding.
pub const E2045: ErrorCode = ErrorCode {
    code: "E2045",
    title: "guard cannot move or mutably borrow a pattern binding",
    explanation: "\
A guard runs after a pattern matches but before the arm commits. If the guard
fails, matching continues with the next arm, so the scrutinee must remain
untouched. A guard may read fields, copy `Copy` values, shared-borrow bindings,
and call methods that borrow the binding, but it cannot move a binding, write
through it, take an exclusive borrow, or consume it by value.\n\nMove the check or mutation into the arm body, or change the guard to read or
share-borrow the binding instead.",
};

/// A struct pattern names a field the struct does not declare.
///
/// A struct pattern mirrors the declaration: every field it names must exist.
/// A misspelled field is rejected instead of silently ignored.
pub const E2046: ErrorCode = ErrorCode {
    code: "E2046",
    title: "no such field in struct pattern",
    explanation: "\
A struct pattern names fields of a known struct type. A name the struct does
not declare cannot select storage and is usually a typo.\n\nCheck the spelling against the struct declaration, or use `_` for a field the
arm ignores.",
};

/// A struct pattern names the same field twice.
pub const E2047: ErrorCode = ErrorCode {
    code: "E2047",
    title: "field is matched twice in a struct pattern",
    explanation: "\
A struct pattern selects each field exactly once. Matching a field twice would
make the arm depend on which pattern wins, so the compiler rejects it.\n\nRemove one of the patterns.",
};

/// A struct pattern omits a declared field.
pub const E2048: ErrorCode = ErrorCode {
    code: "E2048",
    title: "missing field in struct pattern",
    explanation: "\
A struct pattern matches a whole struct value, so it must account for every
field. Write the field pattern, use `_` to ignore the field without binding it,
or end the pattern with `..` to ignore every field it did not name.\n\nThis rule matches struct literals: a `let` binding cannot read a field, only a
pattern decides what a field does.",
};

/// An array pattern does not match the array length.
pub const E2049: ErrorCode = ErrorCode {
    code: "E2049",
    title: "array pattern has the wrong length",
    explanation: "\
A fixed-size array has a length that is part of its type, so an array pattern
must write exactly one pattern per element. A pattern with a different number of
elements cannot match any value of the array.\n\nWrite one pattern per element, using `_` for the elements the arm ignores.",
};

/// A range pattern is empty.
pub const E2050: ErrorCode = ErrorCode {
    code: "E2050",
    title: "empty range pattern",
    explanation: "\
A range pattern matches the values between its endpoints. When the start is
greater than the end (or equal, for an exclusive `..` range), no value can match,
so the arm is dead code.\n\nSwap the endpoints, or remove the arm.",
};

/// A generic parameter is declared twice in one scope.
pub const E2051: ErrorCode = ErrorCode {
    code: "E2051",
    title: "duplicate generic parameter",
    explanation: "\
A generic parameter name must be unique in the scope where it is visible. A
method's parameters are flattened after its impl's parameters, so a method may
not redeclare an impl parameter with the same name.\n\nRename one of the parameters, or remove the duplicate declaration.",
};

/// A generic argument list has the wrong number of arguments.
pub const E2052: ErrorCode = ErrorCode {
    code: "E2052",
    title: "wrong number of generic arguments",
    explanation: "\
A generic declaration fixes how many type arguments every use must supply. The
diagnostic points at the argument list, not at the declaration.\n\nSupply exactly one argument per declared parameter, or remove the argument list
when the declaration is not generic.",
};

/// Generic arguments were written on a non-generic declaration.
pub const E2053: ErrorCode = ErrorCode {
    code: "E2053",
    title: "generic arguments on a non-generic declaration",
    explanation: "\
Only declarations with type parameters accept type arguments. Writing `::<T>`
on a function, method, type, or literal that declares no parameters has no
meaning.\n\nRemove the type arguments, or add the parameters to the declaration.",
};

/// A generic argument is not a known type parameter.
pub const E2054: ErrorCode = ErrorCode {
    code: "E2054",
    title: "unknown type parameter",
    explanation: "\
A bound or type argument referred to a name that is not a declared type
parameter and not a known type. Type parameters are only visible in the item
that declares them and in its nested methods.\n\nDeclare the parameter, or use a concrete type instead.",
};

/// A type parameter is used outside the scope that declares it.
pub const E2055: ErrorCode = ErrorCode {
    code: "E2055",
    title: "type parameter used outside its scope",
    explanation: "\
A type parameter belongs to one declaration. A parameter declared by a struct,
enum, trait, impl, function, or method is visible only inside that declaration
and, for an impl or trait, its methods.\n\nUse a parameter declared by the current item, or pass the type through a\ngeneric argument.",
};

/// An impl block has an invalid target type.
pub const E2056: ErrorCode = ErrorCode {
    code: "E2056",
    title: "invalid impl target",
    explanation: "\
An impl block must target a type that can receive methods. Inherent impls may
target a struct, enum, or union declared in this file. Trait impls may also
target a sized primitive, array, tuple, or reference.\n\nUse a valid target type, or declare the type with `struct`, `enum`, or `union`.",
};

/// A bound or impl names an invalid trait path.
pub const E2057: ErrorCode = ErrorCode {
    code: "E2057",
    title: "invalid trait path",
    explanation: "\
A trait path must name a trait declared in this file. A struct or enum in a
bound position is not a trait, and a trait with missing or extra type arguments
cannot be used as a bound.\n\nName the trait, and supply exactly its declared type arguments.",
};

/// Two impls overlap or a trait is implemented twice.
pub const E2058: ErrorCode = ErrorCode {
    code: "E2058",
    title: "overlapping implementations",
    explanation: "\
Each trait implementation must be distinct. Two impl blocks that provide the
same trait for the same self type overlap, so a call could have more than one
candidate.\n\nRemove one implementation, or change its self type or trait arguments.",
};

/// `Self` appears where no self type exists.
pub const E2059: ErrorCode = ErrorCode {
    code: "E2059",
    title: "`Self` outside a trait or impl",
    explanation: "\
`Self` names the implementing type of a trait or impl. It has no meaning in a
free function or in a declaration that is not inside a trait or impl.\n\nWrite the concrete type instead, or move the declaration into an impl.",
};

/// A bound target is not a trait.
pub const E2060: ErrorCode = ErrorCode {
    code: "E2060",
    title: "bound target is not a trait",
    explanation: "\
A bound states that a type implements a trait. A struct, enum, primitive, or
other non-trait name cannot appear in bound position.\n\nDeclare the requirement as a trait, then implement it for the type.",
};

/// A generic parameter shadows an incompatible namespace.
pub const E2061: ErrorCode = ErrorCode {
    code: "E2061",
    title: "generic parameter shadows a built-in type",
    explanation: "\
A generic parameter lives in the type namespace. A parameter cannot reuse the
spelling of a built-in type such as `i32`, `bool`, or `str`, because every use
of that spelling would resolve to the built-in type instead of the parameter.\n\nRename the parameter.",
};

/// A where-clause predicate targets something other than a type parameter.
pub const E2062: ErrorCode = ErrorCode {
    code: "E2062",
    title: "where-clause target is not a type parameter",
    explanation: "\
The generic phase records where-clause bounds on type parameters. A predicate
whose target is a concrete type cannot be stored in the parameter environment
and is rejected here until the trait solver can prove it.\n\nMove the bound to a type parameter, or remove the predicate.",
};

/// An associated function is declared by several impls and cannot be chosen.
pub const E2063: ErrorCode = ErrorCode {
    code: "E2063",
    title: "ambiguous associated function",
    explanation: "\
Several inherent impl blocks for one generic type declare an associated
function with this name. The blocks apply to different instances, so the call
needs type arguments to select one; without them there is no single target.
\n\nWrite the type arguments on the aggregate, as in `Type::<i32>::function()`, or
remove one of the declarations.",
};

/// A trait's supertrait relation contains a cycle.
pub const E2064: ErrorCode = ErrorCode {
    code: "E2064",
    title: "cyclic supertrait relation",
    explanation: "\
A trait may require its implementors to implement other traits. When the
requirement graph contains a cycle, proving one bound would require proving the
same bound again, so no implementation could ever satisfy it.\n\nRemove one of the supertrait requirements that closes the cycle.",
};

/// A trait cannot be used as a trait object.
pub const E2065: ErrorCode = ErrorCode {
    code: "E2065",
    title: "trait is not dyn-compatible",
    explanation: "\
A `dyn Trait` type needs a finite vtable, so every method must be callable
without knowing the concrete type. A trait is dyn-compatible only when all of
its supertraits are dyn-compatible and every method can be dispatched. A method
is dispatchable when it takes `*Self` or `*mut Self`, has no type parameters of
its own, does not mention `Self` outside the receiver, and is not an associated
function. A supertrait argument may not mention `Self` either.\n\nA trait that is not dyn-compatible can still be used for static dispatch. To
form a trait object, change the offending methods to pointer receivers, remove
method type parameters and `Self` from parameter and return types, make every
supertrait dyn-compatible, and remove associated functions from the
dispatchable surface.",
};

/// A user trait redeclares a compiler-provided trait.
pub const E2066: ErrorCode = ErrorCode {
    code: "E2066",
    title: "reserved compiler-provided trait name",
    explanation: "\
`Iterator`, `IntoIterator`, `Index`, `IndexMut`, `Deref`, `DerefMut`, `Try`,
`FromResidual`, `EntryReturn`, `Drop`, `Copy`, and `CoerceUnsized` are provided
by the compiler so that operators, propagation, entry conversion, destruction,
implicit copies, and owning pointer conversions have the same meaning in every
file. Declaring a trait with one of those names would replace or conflict with
that contract.\n\nImplement the existing compiler-provided trait for your type instead of declaring
a new trait with the same name. If the behavior is unrelated, choose a different
trait name.",
};

/// A protocol implementation targets a compiler-owned sequence type.
pub const E2067: ErrorCode = ErrorCode {
    code: "E2067",
    title: "protocol implementation targets a built-in sequence",
    explanation: "\
`for` loops and `[]` already define iteration and indexing for arrays and
slices, including references to them. A protocol implementation for one of
those targets would have no effect and could make the operator's behavior
depend on an implementation that the compiler deliberately ignores.\n\nWrap the sequence in a struct or enum and implement the protocol for the
wrapper. The built-in behavior remains available through the wrapped value.",
};

/// A value name is declared twice in the same scope.
pub const E2068: ErrorCode = ErrorCode {
    code: "E2068",
    title: "duplicate value name",
    explanation: "\
Functions, `const` names, `static` names, parameters, and bindings share one
value namespace. Declaring two of them with the same name in one scope makes
every use ambiguous, so the compiler reports the second declaration instead of
letting declaration order decide.

A block-scope declaration may shadow a name from an outer scope; only a
duplicate inside the same scope is rejected. Rename one of the two definitions.",
};

/// A module declaration is malformed, late, or duplicated.
pub const E2069: ErrorCode = ErrorCode {
    code: "E2069",
    title: "invalid module declaration",
    explanation: "\
A file names the module it contributes to with at most one `module path;`
declaration, and that declaration must come before every import and item. The
path is one or more identifiers separated by `::`; an empty path has no module
to name.\n\nMove the declaration to the top of the file, remove duplicates, and write a
non-empty path such as `module geometry::shapes;`.\n\nA qualified name in an expression or type that cannot be resolved against the
module graph is reported as `E2070` instead.",
};

/// The name `root` is used where a module name is required.
pub const E2075: ErrorCode = ErrorCode {
    code: "E2075",
    title: "reserved module name",
    explanation: "\
`root` is the absolute root of the current package in an import path. It is not
a legal module name or a legal later segment, because allowing it would make
`root::root` ambiguous with the package root.\n\nChoose a different module name, or use `root` only as the first segment of a
`use` path.",
};

/// An import uses a glob.
pub const E2076: ErrorCode = ErrorCode {
    code: "E2076",
    title: "glob imports are supported (retired diagnostic)",
    explanation: "\
A glob import brings every visible name of a module or enum into scope:
`use a::b::*;` or `use a::Enum::*;`. This code described an earlier restriction
and is retired; the current parser and resolver never emit it.

If a glob is ambiguous at a use site, name the intended target explicitly or
import it with an alias.",
};

/// A path names a module that does not exist.
pub const E2070: ErrorCode = ErrorCode {
    code: "E2070",
    title: "unknown module",
    explanation: "\
A multi-segment path starts at the package root (`root`), at a top-level module
of the current package, or at a dependency alias. Every following segment must
name a submodule; the last one may name an item.\n\nCheck the spelling, declare the module with `module ...;`, or import the name
that the path needs.",
};

/// A module is not reachable across a package boundary.
pub const E2071: ErrorCode = ErrorCode {
    code: "E2071",
    title: "module is private",
    explanation: "\
A module of another package is reachable only when the package exposes it in\n`[package.api]`. Exposure also requires every ancestor of the module to be\nexposed, so an exposed leaf never hides the path that reaches it.\n\nExpose the module in the dependency manifest, or keep the path inside its\npackage.",
};

/// An item is not visible from the referencing module.
pub const E2072: ErrorCode = ErrorCode {
    code: "E2072",
    title: "item is not visible here",
    explanation: "\
A `private` item is visible in its module and in that module's descendants. An\n`internal` item is visible anywhere in its package. A `public` item is visible\nfrom another package only when its module is part of the package API.\n\nMake the item `internal` or `public`, move the use into a module that can see\nit, or expose the module that declares it.",
};

/// An import does not resolve.
pub const E2073: ErrorCode = ErrorCode {
    code: "E2073",
    title: "unresolved import",
    explanation: "\
An import names an absolute path: `root`, a top-level module, or a dependency\nalias, followed by module segments. The last segment must name a module or an\nitem that the importing module may see.\n\nCheck the spelling, declare the missing item, or import a name that exists.",
};

/// A name denotes both a module and an item.
pub const E2074: ErrorCode = ErrorCode {
    code: "E2074",
    title: "ambiguous path",
    explanation: "\
Modules and items have separate namespaces, so one name may denote both a\nmodule and a struct, function, or trait. A path segment that could mean\neither is rejected because the two meanings lead to different resolutions.\n\nRename one of the declarations, or qualify the path so the intended namespace\nis explicit.",
};

/// An import name collides with another declaration.
pub const E2077: ErrorCode = ErrorCode {
    code: "E2077",
    title: "import name collision",
    explanation: "\
An import introduces one local name. That name cannot repeat another import,\na top-level item, a submodule, or a dependency alias in the same file.\n\nImport the name with `as` under a distinct alias, or rename the conflicting\ndeclaration.",
};

/// Two imports bind the same local name.
pub const E2078: ErrorCode = ErrorCode {
    code: "E2078",
    title: "duplicate import",
    explanation: "\
A file may bind a local name only once. A second import with the same local\nname makes every use ambiguous, even when both imports reach the same item.\n\nRemove one import, or alias one of them with `as`.",
};

/// A modifier is not legal on this construct.
pub const E2079: ErrorCode = ErrorCode {
    code: "E2079",
    title: "modifier is not valid here",
    explanation: "\
Visibility describes who may name a declaration, so it only applies to items
and fields that have a name in a namespace. Imports are private to their file,
an implementation is reached through its type, and a trait method inherits the
trait's visibility. `cfg` selects an item or import; it does not select a field
or variant. `@test` is an attribute, so a misplaced test is reported by the
attribute target check instead.\n\nRemove the modifier, or move it to the declaration that owns the behavior.",
};

/// A public item is declared in a module the package does not expose.
pub const E2080: ErrorCode = ErrorCode {
    code: "E2080",
    title: "public item outside the public API",
    explanation: "\
`public` promises that an item is reachable from another package. That promise\nhas no effect when its module is not exposed: the item would be documented as\npublic while every outside path to it is rejected.\n\nExpose the module in `[package.api]`, or change the item to `internal`.",
};

/// The public API names a module that does not exist.
pub const E2081: ErrorCode = ErrorCode {
    code: "E2081",
    title: "unknown module in the public API",
    explanation: "\
`[package.api]` lists module paths that the package exposes. Every path must\nname a module declared by the package, and exposing a module implicitly\nexposes its ancestors.\n\nDeclare the module, or remove the path from the API.",
};

/// An impl is declared outside the package that owns its type or trait.
pub const E2082: ErrorCode = ErrorCode {
    code: "E2082",
    title: "orphan implementation",
    explanation: "\
An implementation may be written only in the package that declares the type or\nthe trait. This rule keeps a type's behavior independent of which packages are\nlinked and prevents two packages from providing conflicting implementations.\n\nA compiler-owned type such as `i32` or `str` has no declaring package. Its\ninherent implementations belong to the standard library, so they are accepted\nonly in a package the plan marks as such, which is why user code cannot give a\nprimitive a method that shadows the language's own.\n\nMove the implementation into the crate that declares the type or the trait, or\nwrap the foreign type in a local newtype.",
};

/// Two fragments of one module declare the same item.
pub const E2083: ErrorCode = ErrorCode {
    code: "E2083",
    title: "duplicate item across module fragments",
    explanation: "\
Several files may contribute items to one module. Their items share one\nnamespace, so two fragments cannot declare the same name: every use would be\nambiguous.\n\nRename one of the definitions, or move it to a different module.",
};

/// A target's entry path does not name a callable function.
pub const E2087: ErrorCode = ErrorCode {
    code: "E2087",
    title: "invalid target entry point",
    explanation: "\
A `bin`, `example`, or `generator` target names the function that starts the\nprogram with `entry = \"module::function\"`. The path must resolve to exactly\none function with no parameters that returns `i32`, `()`, or a type implementing\n`EntryReturn`.\n\nCheck that the module is declared in one of the target's sources and that the\nfunction is declared at the module's top level.",
};

/// A public re-export is declared in a module the package does not expose.
pub const E2088: ErrorCode = ErrorCode {
    code: "E2088",
    title: "public re-export outside the public API",
    explanation: "\
`public use` promises that another package can reach the target through this\nmodule. That promise has no effect when the declaring module is not exposed.\n\nExpose the module in `[package.api]`, or use `internal use`.",
};

/// Re-exports form a cycle with no concrete target.
pub const E2089: ErrorCode = ErrorCode {
    code: "E2089",
    title: "re-export cycle",
    explanation: "\
A re-export is an alias, so following its path must eventually reach a declared\nitem or module. If the path only reaches other re-exports that point back to\nthe same name, there is no target to expose.\n\nRemove one edge of the cycle, or re-export the declaration directly.",
};

/// Two re-exports declare the same name in one module.
pub const E2090: ErrorCode = ErrorCode {
    code: "E2090",
    title: "duplicate re-export",
    explanation: "\
A module may expose one binding for a name. Two `public use` or `internal use`\ndeclarations with the same name make every path through the module ambiguous.\n\nRename one re-export with `as`.",
};

/// A re-export path does not name an item or module that can be aliased.
pub const E2091: ErrorCode = ErrorCode {
    code: "E2091",
    title: "invalid re-export target",
    explanation: "\
A re-export names a module, an item of a module, or one variant of an enum. A\npath segment before the final name must be a module or an enum; a struct,\ntrait, constant, or function cannot prefix another segment. Globs and `self`\nare also not re-exportable names.\n\nRe-export the enum itself and name its variant through that type, or place the\nvariant in the final segment after its enum.",
};

/// A re-export exposes a target with less visibility than the alias.
pub const E2092: ErrorCode = ErrorCode {
    code: "E2092",
    title: "re-export exposes a non-public target",
    explanation: "\
A public re-export cannot make a private or internal item or enum public. An\ninternal re-export cannot expose a private target inside the package. A\nvariant inherits the visibility of its enum, so re-exporting a variant of a\nnon-public enum has the same restriction. Visibility can only stay equal or\nbecome narrower, not wider.\n\nMake the target public, or reduce the re-export visibility.",
};

/// A re-export reaches a module that its package does not expose.
pub const E2093: ErrorCode = ErrorCode {
    code: "E2093",
    title: "re-export reaches a private module",
    explanation: "\
A re-export is another path to its target. The target module must be exposed\nwhen the alias is public, and a module from another package must already be\npart of that package's API. A variant target uses the module that declares\nits enum for this check.\n\nExpose the target module, or re-export an item from an exposed module.",
};

/// A re-export name collides with another declaration in the module.
pub const E2094: ErrorCode = ErrorCode {
    code: "E2094",
    title: "re-export name collision",
    explanation: "\
Re-exports live in their module's namespace. A re-export cannot share a name\nwith an item or submodule of that module.\n\nRename the re-export with `as`, or remove the conflicting declaration.",
};

/// Two type aliases or a type alias and another type form a cycle.
pub const E2095: ErrorCode = ErrorCode {
    code: "E2095",
    title: "recursive type alias",
    explanation: "\
A type alias is transparent: using it expands to its target. If expanding the
target reaches the same alias again, the expansion would never terminate, so
the alias has no type to name.\n\nRecursive data types use a struct or enum\nwith a pointer or reference field. Remove the alias cycle, or replace one
edge with a nominal type.",
};

/// A type alias parameter carries a bound that cannot be enforced.
pub const E2096: ErrorCode = ErrorCode {
    code: "E2096",
    title: "bounds on a type alias parameter",
    explanation: "\
A type alias is erased during type checking and has no operations of its own,
so a bound on one of its parameters would be a promise the compiler cannot
enforce at an alias use. Seal rejects the bound instead of silently ignoring
it.\n\nRemove the bound and state it on the generic struct, enum, function, or\ntrait that actually uses the type, or use a concrete alias target.",
};

/// A type alias was used where a struct or enum path is required.
pub const E2097: ErrorCode = ErrorCode {
    code: "E2097",
    title: "type alias target is not nominal",
    explanation: "\
A constructor, variant path, associated-function path, or pattern names a
struct or enum so the compiler can look up fields, variants, or methods. A type
alias is transparent, and its target may be a primitive, tuple, reference, or
another non-nominal type. Such a target has no members to select.\n\nUse the underlying struct or enum name, or use the alias only in a type
position.",
};

/// A generic parameter relaxes `Sized` more than once.
pub const E2098: ErrorCode = ErrorCode {
    code: "E2098",
    title: "`?Sized` is written more than once",
    explanation: "\
A parameter has one final sizedness state. Writing `?Sized` twice, whether in the
inline bound list or across a `where` predicate, adds no information and usually
indicates that a bound was pasted twice.\n\nKeep one `?Sized` bound. An explicit `Sized` or `Copy` bound may be combined with
it; the stronger requirement wins.",
};

/// A sizedness bound is written in an invalid position or form.
pub const E2099: ErrorCode = ErrorCode {
    code: "E2099",
    title: "invalid use of the `Sized` bound",
    explanation: "\
`Sized` is a compiler-owned structural bound. It is written as a bare bound on a
generic type parameter, or as `?Sized` to relax the implicit requirement. It has
no methods, no type arguments, and no trait declaration.\n\n`?Sized` is only legal on a generic type parameter, not on a concrete type in a
`where` predicate, a trait supertrait, or `Self`. The `?` must be followed
immediately by `Sized`; `?Copy`, a bare `?`, and `Sized<T>` are rejected. Move
the relaxation to a parameter declaration such as `<T: ?Sized>`.",
};

/// A package prelude names a module that does not exist.
pub const E2100: ErrorCode = ErrorCode {
    code: "E2100",
    title: "missing prelude module",
    explanation: "\
A package prelude is a module path inside a package named by the plan. The path\nmust name a declared module, or a public module re-export, in that package.\n\nDeclare the prelude module, expose its re-export, or remove the prelude from the\npackage plan so the package compiles without one.",
};

/// A prelude exports a module instead of an item.
pub const E2101: ErrorCode = ErrorCode {
    code: "E2101",
    title: "module in prelude",
    explanation: "\
A prelude makes item names available without qualification. A module export\nwould make a module name implicit, which would blur the explicit module paths\nthe language requires.\n\nRe-export the item itself, or keep the module behind its explicit name.",
};

/// Two prelude exports bind the same name in one namespace.
pub const E2102: ErrorCode = ErrorCode {
    code: "E2102",
    title: "prelude name collision",
    explanation: "\
A prelude contributes one binding per name and namespace. Two exports with the\nsame name would make every unqualified use ambiguous.\n\nRename one export with `as`, or remove the duplicate from the prelude module.",
};

/// Package preludes form a cycle.
pub const E2103: ErrorCode = ErrorCode {
    code: "E2103",
    title: "prelude cycle",
    explanation: "\
Prelude packages form a directed graph through their selected prelude sources.\nA cycle would make a package depend on its own prelude before it can be\nresolved. A package may use its own module as its prelude; a cycle between\ndifferent packages is rejected.\n\nPoint one prelude at a package outside the cycle.",
};

/// A glob target does not expose members.
pub const E2104: ErrorCode = ErrorCode {
    code: "E2104",
    title: "glob target has no members",
    explanation: "\
A glob imports the names a module or enum exposes. A struct, union, trait,
function, constant, or type alias exposes no such set, so a glob over it would
silently import nothing.\n\nName the members explicitly, or take the glob of a module or enum.",
};

/// A glob import provides more than one candidate for a used name.
pub const E2105: ErrorCode = ErrorCode {
    code: "E2105",
    title: "ambiguous glob import",
    explanation: "\
Two glob imports can both provide the same local name. The ambiguity is reported
only where the name is used, because importing two modules is not itself an
error: the file may never use the name they share. The diagnostic lists every
glob that contributes a different canonical target.\n\nImport the intended name explicitly, or alias one of the globs' names.",
};

/// A variant constructor is used without the required call.
pub const E2106: ErrorCode = ErrorCode {
    code: "E2106",
    title: "variant constructor used as a value",
    explanation: "\
A variant with fields constructs an enum value only when its fields are applied:
`Some(1)` for positional fields or `Circle { radius: 1 }` for named fields. The
bare variant name would be a constructor function, and Seal does not expose
variant constructors as first-class function values.\n\nApply the fields, or keep the variant behind a function that constructs it.",
};

/// A glob re-export is not supported.
pub const E2107: ErrorCode = ErrorCode {
    code: "E2107",
    title: "glob re-export is not supported",
    explanation: "\
A public or internal re-export publishes exactly the names it writes. A glob
would publish a set that changes whenever the target module changes, so the
public surface would depend on unrelated declarations.\n\nRe-export each name explicitly, or publish the module itself.",
};

/// A variant import path does not name an enum.
pub const E2108: ErrorCode = ErrorCode {
    code: "E2108",
    title: "variant import names a non-enum",
    explanation: "\
A variant import ends with `Enum::Variant`. The segment before the variant must
name an enum: a struct, union, trait, or value has no variants to import. The
compiler rejects the path instead of treating the variant name as a module item.\n\nName the enum that declares the variant, or import its fields through a struct
path.",
};

/// A bare variant carries explicit type arguments.
pub const E2109: ErrorCode = ErrorCode {
    code: "E2109",
    title: "type arguments on a bare variant",
    explanation: "\
A variant constructor is not a generic function: the type arguments belong to
the enum, not to the variant name. An unqualified path cannot spell the enum's
arguments, so `Some::<i32>(1)` has no coherent meaning.\n\nAnnotate the binding or the call result, or use the qualified form
`Option::<i32>::Some(1)`, where the argument list belongs to the enum.",
};

/// A union declares no fields.
pub const E2110: ErrorCode = ErrorCode {
    code: "E2110",
    title: "a union declares no fields",
    explanation: "\
A union stores exactly one of its fields at a time, so its layout is the layout
of the largest field. With no fields there is nothing to store and no layout to
compute, and every constructor would be rejected.\n\nDeclare at least one named field inside the braces. A field with no data is
still a field: give it a unit or zero-sized type instead of leaving the body
empty.",
};

/// A union literal initializes zero or several fields.
pub const E2111: ErrorCode = ErrorCode {
    code: "E2111",
    title: "a union literal must initialize exactly one field",
    explanation: "\
All fields of a union start at the same offset, so initializing two fields would
write the same bytes twice and leave no single active field. Initializing none
would leave the union uninitialized while the literal claims to produce a value.\n\nName exactly one field in the literal. To change the active field afterwards,
assign the literal again or write the field inside an `unsafe` block.",
};

/// A union field type can run a destructor.
pub const E2112: ErrorCode = ErrorCode {
    code: "E2112",
    title: "a union field cannot have a destructor",
    explanation: "\
A union has no tag, so the compiler cannot know which field is active and cannot
decide which destructor to run when the union goes out of scope. Running them all
would destroy bytes that were never written; running none would leak.\n\nUse a dropless field type, or constrain the type parameter with `Copy`, which
proves the field needs no destructor for every argument. A union may declare its
own `Drop` implementation and handle the active field itself.",
};

/// A field is moved out of a union that implements `Drop`.
pub const E2114: ErrorCode = ErrorCode {    code: "E2114",
    title: "a field cannot be moved out of a union with a destructor",
    explanation: "\
Moving a field out of a union leaves the union with no active field. A union
that implements `Drop` still needs a value to hand to its destructor, and the
destructor expects to see the field that was there. The compiler rejects the
move even inside `unsafe`, because `unsafe` grants access to inactive bytes, not
permission to break the destructor's contract.\n\nMove or copy the whole union instead, or read the field through a reference
without taking ownership.",
};

/// A union pattern does not name exactly one field.
pub const E2115: ErrorCode = ErrorCode {
    code: "E2115",
    title: "a union pattern must name exactly one field",
    explanation: "\
A union pattern names the field whose bytes the match reads. Naming no field
would leave the pattern unable to say what it matches, and naming two fields
would claim both are active, which a union cannot guarantee. The positional form
and `..` are rejected for the same reason: a union has no field order to count
and no tag to dispatch on.\n\nWrite `Name { field: pattern }` with exactly one named field.",
};

/// A compiler-dropless wrapper declares a destructor.
///
/// The standard library's `core::mem::ManuallyDrop<T>` is the one type the
/// compiler marks as never dropped. Its value is the caller's to destroy, so
/// the compiler suppresses every drop path for it. A destructor written for the
/// wrapper would therefore never run, and silently ignoring it would contradict
/// the source. The implementation is rejected instead.
pub const E2116: ErrorCode = ErrorCode {
    code: "E2116",
    title: "a dropless wrapper cannot implement `Drop`",
    explanation: "\
`core::mem::ManuallyDrop<T>` stores a `T` whose destructor the compiler never
runs; the caller decides when and whether that value is destroyed. A `Drop`
implementation on the wrapper would describe a destructor that can never run, so
the compiler rejects it rather than silently ignoring the body.\n\nRemove the `Drop` implementation. To destroy the stored value, take it out with
`ManuallyDrop::into_inner` and let it drop, or call the value's own destructor
through an unsafe operation.",
};

/// A type has more than one `Try` implementation.
pub const E2117: ErrorCode = ErrorCode {
    code: "E2117",
    title: "a type has more than one `Try` implementation",
    explanation: "\
`?` asks a carrier for exactly one propagation behavior. If a type implements
`Try` more than once, the compiler cannot choose an output or a residual from
the surrounding context, and two uses of `?` on the same type could mean
different things.\n\nKeep one `Try` implementation for the type. If the type needs a second
propagation behavior, give it a distinct wrapper type with its own `Try`
implementation.",
};

/// A user declaration reuses the compiler-provided `ControlFlow` name.
pub const E2118: ErrorCode = ErrorCode {
    code: "E2118",
    title: "`ControlFlow` is a built-in type",
    explanation: "\
`ControlFlow` is installed by the compiler as the result type of `Try::branch`.
A source declaration with the same name would replace or shadow the enum that
`?` relies on, and the meaning of the name would depend on declaration order.\n\nRename the declaration. The compiler-provided `ControlFlow` remains available
in every file and can be used as a return type without an import.",
};

/// An attribute name is not registered by the compiler.
pub const E2119: ErrorCode = ErrorCode {
    code: "E2119",
    title: "unknown attribute",
    explanation: "\
Declaration attributes are compiler-owned. A name that the compiler does not
recognize would otherwise be silently ignored, so `@unknown` is an error even
when it looks like a known annotation from another language. Only the names in
the compiler's attribute table are accepted.\n\nRemove the attribute or use a registered spelling such as `@test`, `@bench`,
`@cfg(...)`, or `@deprecated(...)`. User-defined and qualified attribute names
are not part of the current language.",
};

/// An attribute is attached to a declaration that cannot accept it.
pub const E2120: ErrorCode = ErrorCode {
    code: "E2120",
    title: "attribute is not allowed on this declaration",
    explanation: "\
An attribute describes a particular kind of declaration. `@test` and `@bench`
mark a free function as a harness entry point; `@cfg` selects a declaration at
build time; `@deprecated` attaches migration metadata. Attaching one to a target
that cannot carry it has no meaning, so the attribute is rejected instead of
changing the declaration's kind or being dropped.\n\nMove the attribute to an allowed target, or remove it from this declaration.",
};

/// An attribute's argument list does not match its contract.
pub const E2121: ErrorCode = ErrorCode {
    code: "E2121",
    title: "invalid attribute arguments",
    explanation: "\
Each attribute declares the argument shape it accepts. `@test` and `@bench` are
word attributes and take no arguments; `@cfg` takes one configuration condition;
`@deprecated` takes the named entries `since`, `note`, and `replacement`. Named
arguments must use a declared key, every value must match the declared kind, and
`since` must be a semantic version.\n\nRemove the parentheses for a word attribute, and consult the attribute's
registered arguments before adding a value.",
};

/// An attribute is written more than once on one declaration.
pub const E2122: ErrorCode = ErrorCode {
    code: "E2122",
    title: "duplicate attribute",
    explanation: "\
An attribute may appear at most once on a declaration unless its registration
explicitly combines repeated values. Two `@test` attributes, or `@test` next to
the legacy `test` word, describe the same entry point twice and make the source
ambiguous. The same rule applies to `@bench`, `@cfg(...)`, and
`@deprecated(...)`.\n\nKeep one spelling. The attribute is canonical; the legacy `test func`,
`bench func`, `cfg(...)`, and `deprecated(...)` forms remain compatibility
aliases for existing code.",
};

/// An attribute conflicts with another attribute or modifier.
pub const E2123: ErrorCode = ErrorCode {
    code: "E2123",
    title: "conflicting attributes or modifiers",
    explanation: "\
Some attributes select a build configuration. `@test` selects the test harness,
while `@bench` or `bench func` selects the benchmark harness; one function
cannot be both. The compiler rejects the combination instead of choosing one by
declaration order.\n\nKeep one harness kind and remove the conflicting attribute or modifier. A
legacy spelling of the same attribute, such as `@bench` next to `bench func`, is
a duplicate (`E2122`) rather than a conflict.",
};

/// A binding modifier combination is invalid.
pub const E2125: ErrorCode = ErrorCode {
    code: "E2125",
    title: "invalid binding modifier combination",
    explanation: "\
A pattern binding accepts `mut` to make its local mutable, `ref` to bind a
shared reference, or `ref mut` to bind an exclusive reference. Other orders or
repetitions such as `mut ref`, duplicate `mut`, or modifiers applied to `_` or
to an explicit `field: pattern` have no meaning, and the compiler rejects them
instead of choosing one interpretation.\n\nWrite `mut name`, `ref name`, or `ref mut name` on a binding name. Move modifiers
of a named field into the field pattern.",
};

/// A reference pattern does not match a reference value.
pub const E2126: ErrorCode = ErrorCode {
    code: "E2126",
    title: "reference pattern needs a reference value",
    explanation: "\
A `&pattern` or `&mut pattern` matches a reference value and peels exactly one
reference layer before checking the inner pattern. Applying it to a value that
is not a reference has no layer to peel, so the pattern can never denote the
pointee the inner pattern expects.\n\nMatch a reference value, or remove the `&` and match the value itself with the
inner pattern.",
};

/// A pattern requires exclusive access to a shared or immutable place.
pub const E2127: ErrorCode = ErrorCode {
    code: "E2127",
    title: "pattern requires exclusive access",
    explanation: "\
A `ref mut` binding and a `&mut` reference pattern need exclusive access at
every layer: `ref mut` needs a mutable place or an exclusive reference chain,
and `&mut` matches only an exclusive reference reached through exclusive access.
A shared `*T` layer, a non-mutable local, or an immutable item cannot provide
that access, so accepting the pattern would allow mutation through shared
storage.\n\nUse `ref` or `&` for shared access, borrow a mutable local or `*mut T`
reference, or declare the binding mutable.",
};

/// An `@` binding and its subpattern both move overlapping values.
pub const E2124: ErrorCode = ErrorCode {
    code: "E2124",
    title: "overlapping by-value bindings in an `@` pattern",
    explanation: "\
An `@` binding owns the value matched by its subpattern. When the outer binding
and a binding inside the subpattern both take a non-`Copy` value by value, the
subpattern moves part of the value the outer binding owns, leaving the outer
binding partially moved before the arm body runs.\n\nBind the outer name by reference, or leave the subpatterns that move values
unbound. A `Copy` subpattern binding does not move and remains valid.",
};

/// `Self` cannot construct or match a value because it has no concrete aggregate.
pub const E2128: ErrorCode = ErrorCode {
    code: "E2128",
    title: "`Self` does not name a concrete aggregate",
    explanation: "\
A struct literal, enum variant construction, or pattern that starts with `Self`
needs to know the fields or variants of the implementing type. `Self` is a
struct, enum, or union only inside an `impl` whose self type names one; a trait
default body has no concrete self type, and an impl for a reference, tuple,
array, slice, primitive, raw pointer, trait object, or function pointer has no
fields or variants to construct or match.\n\nConstruct the value in an `impl` for a concrete struct, enum, or union, or
write the concrete type instead of `Self`.",
};

/// A macro definition is malformed.
pub const E2200: ErrorCode = ErrorCode {
    code: "E2200",
    title: "malformed macro definition",
    explanation: "\
A macro declaration is `macro name -> kind { rule; rule; ... }`. Each rule is one
delimited matcher group, `=>`, and a template in the declared output grammar. A
missing arrow, a missing matcher group, a template that is not valid for the
declared kind, or a declaration with no rule at all leaves the compiler with
nothing well-defined to match or emit.\n\nCheck the arrow between the matcher group and the template, keep at least one
rule, and end `expr`, `ty`, and `pat` templates with `;`.",
};

/// A macro or capture kind is unknown.
pub const E2201: ErrorCode = ErrorCode {
    code: "E2201",
    title: "unknown macro kind",
    explanation: "\
A macro declares the position its result occupies, and a capture declares the
fragment it matches. Both sets are fixed: a macro produces `expr`, `ty`, `pat`,
`stmt`, or `item`, and a capture is one of `expr`, `ty`, `pat`, `path`, `ident`,
`literal`, `block`, `item`, `stmt`, `attr`, `vis`, or `tt`.\n\nUse one of the listed spellings. The kind controls which parser reads the
capture and which position accepts the call, so an invented kind has no meaning.",
};

/// A capture has no boundary in the matcher.
pub const E2202: ErrorCode = ErrorCode {
    code: "E2202",
    title: "capture has no boundary",
    explanation: "\
A capture such as `$value:expr` consumes input up to the next literal token or
group in the matcher. Two multi-token captures written next to each other, or a
multi-token capture directly before a repetition whose body starts with a
capture, leave the engine no place to stop: it cannot know how many tokens
belong to the first capture.\n\nSeparate the captures with a literal token, or make the first capture
single-token (`ident`, `literal`, `tt`, `item`, `stmt`) so its extent is known.",
};

/// A repetition is malformed.
pub const E2203: ErrorCode = ErrorCode {
    code: "E2203",
    title: "invalid repetition",
    explanation: "\
A repetition is `$( ... )` followed by `*`, `+`, or `?`, with at most one
separator token: `$( $item:expr ),*`. `?` repeats zero or one element and cannot
take a separator. A separator is exactly one non-delimiter token; `*`, `+`, and
`?` are operators, not separators. A repeated body with more than one node needs
a separator so that the element boundary is known.\n\nWrite `$( ... )` followed by one operator, and use a single token such as `,`
as the separator.",
};

/// A capture name is bound twice in one rule.
pub const E2204: ErrorCode = ErrorCode {
    code: "E2204",
    title: "duplicate capture",
    explanation: "\
A capture name identifies one matched fragment. Writing `$value:expr` twice in
the same rule would make every `$value` in the template ambiguous, and a nested
repetition would flatten two different values into one binding.\n\nRename one of the captures; `$value`, `$other`, and so on name different
fragments.",
};

/// A repetition or capture depth is invalid.
pub const E2205: ErrorCode = ErrorCode {
    code: "E2205",
    title: "invalid repetition depth",
    explanation: "\
A capture matched inside a repetition belongs to that repetition: `$($item:expr),*`
binds one value per repetition. Using it outside the repetition, using a value
matched at a shallow depth as if it were repeated at a deeper one, or nesting
repetitions more than sixteen deep leaves the expansion with no count to iterate
over.\n\nUse the capture inside a repetition at the same depth it was matched at, or
bind it once outside every repetition; repeat shallower captures inside a deeper
repetition to repeat the same value.",
};

/// A macro template is not valid syntax for its kind.
pub const E2206: ErrorCode = ErrorCode {
    code: "E2206",
    title: "macro template does not parse",
    explanation: "\
A template is parsed in the output grammar the macro declares. An `expr` macro
must emit one expression, a `ty` macro one type, a `pat` macro one pattern, and
`stmt` and `item` macros a statement or item list. A template that does not form
that grammar would only fail later, at the call site, with a diagnostic that
points inside generated code.\n\nFix the template shape, or change the declared kind if the macro produces a
different position.",
};

/// A template hole appears where its kind cannot.
pub const E2207: ErrorCode = ErrorCode {
    code: "E2207",
    title: "hole in an invalid position",
    explanation: "\
Every template hole names a capture, and that capture's kind must be legal where
the hole appears: an `expr` hole cannot stand where a type is expected, and a
`vis` hole cannot be used as an expression. The compiler checks positions at the
definition so a call cannot fail for a reason that was visible without it.\n\nMove the hole to a position that accepts its kind, or capture the fragment with
the kind the position expects.",
};

/// A template names a capture the rule does not bind.
pub const E2208: ErrorCode = ErrorCode {
    code: "E2208",
    title: "unknown capture",
    explanation: "\
A template may only use captures that its own matcher binds. A name that appears
only in the template, or in another rule, has no matched tokens to splice.\n\nAdd `$name:kind` to the matcher of this rule, or correct the spelling in the
template.",
};

/// An identifier template produces an invalid name.
pub const E2209: ErrorCode = ErrorCode {
    code: "E2209",
    title: "invalid identifier template",
    explanation: "\
An identifier template builds one identifier from fixed text and `ident` holes.
The result must be a non-empty Seal identifier that is not a keyword, and every
hole must be an `ident` capture: fixed punctuation, a leading digit, or a
`literal` capture cannot form a name.\n\nAdjust the fixed text, or capture the part with `$name:ident`.",
};

/// Two rules normalize to the same matcher.
pub const E2210: ErrorCode = ErrorCode {
    code: "E2210",
    title: "duplicate macro rule",
    explanation: "\
Rules are tried in order and the first match wins, so two rules with the same
matcher make the second unreachable: every call that reaches it would already
have been accepted by the first. Capture names do not make rules different, so
`($a:expr) => 1; ($b:expr) => 2;` declares the same matcher twice.\n\nRemove the duplicate, or change one matcher so the rules accept different input.",
};

/// No rule of a macro matched the call.
pub const E2220: ErrorCode = ErrorCode {
    code: "E2220",
    title: "unknown macro",
    explanation: "\
A macro call resolves in the macro namespace: `macro name -> kind { ... }`
declares it, and `use` imports it like any other item. A call whose path names no
macro in scope is an error even when a function, type, or module with the same
spelling exists, because those live in other namespaces and never substitute for
a macro.\n\nDeclare the macro, import it, or qualify the path. A call that cannot
resolve because a generated macro has not appeared yet is deferred until the item
expansion reaches a fixed point; only a path that stays unresolved is reported.",
};

/// A macro call is used in a position its output kind cannot fill.
pub const E2221: ErrorCode = ErrorCode {
    code: "E2221",
    title: "macro used in the wrong position",
    explanation: "\
A definition declares what its expansion produces: `expr`, `ty`, `pat`, `stmt`,
or `item`. A call is legal only where that construct is legal, so an `expr`
macro cannot appear as a type and a `stmt` macro cannot appear as a value.\n\nUse the macro where its kind belongs, or change the definition's kind when the
macro really produces a different construct.",
};

/// No rule of a macro matched the call's argument tokens.
pub const E2222: ErrorCode = ErrorCode {
    code: "E2222",
    title: "no macro rule matched",
    explanation: "\
The call's argument tokens must match one rule's matcher exactly, including
delimiters and trailing tokens. When no rule matches, the diagnostic reports the
rules that made the most progress and the token where each stopped, because a
generic \"did not match\" would hide which literal or capture shape is wrong. For
example, `($a:expr, $b:expr) => ...` rejects `add(1)`, because the comma and the
second expression are missing.\n\nCompare the argument against the matcher: a missing comma, an extra token, or a
fragment that does not parse as the declared capture kind is the usual cause.",
};

/// A `tt` splice produces tokens that do not parse.
pub const E2223: ErrorCode = ErrorCode {
    code: "E2223",
    title: "`tt` splice does not parse",
    explanation: "\
`tt` is the only unchecked splice: it inserts captured tokens verbatim. The
compiler cannot check a `tt` hole's position at the definition, so it reparses
the emitted tokens in the macro's output grammar. When that reparse fails, the
diagnostic points at the hole that supplied the offending tokens.\n\nCheck that the caller passes tokens that form the expected construct, or capture
them with a typed kind so the error appears at the call instead.",
};

/// Expansion exceeded the nesting limit.
pub const E2224: ErrorCode = ErrorCode {
    code: "E2224",
    title: "macro expansion is nested too deeply",
    explanation: "\
Macro calls may expand other macros, but the compiler bounds the nesting so a
recursive macro cannot exhaust the process stack. The limit is 128 nested
expansions per top-level call. A macro that recurses on a shrinking token list
reaches its base case long before the limit; `count!($($token)* x)` grows the
argument on every call and reaches it instead.\n\nSimplify the macro, or add a rule for the smallest input so recursion stops.",
};

/// Expansion exceeded a budget.
pub const E2225: ErrorCode = ErrorCode {
    code: "E2225",
    title: "macro expansion exceeded its budget",
    explanation: "\
Expansion is bounded by the number of emitted tokens and the number of matcher
steps, so a macro cannot make the compiler do unbounded work. The budget is
shared by nested calls of one top-level expansion and is far larger than any
reasonable rule needs. A rule that duplicates its input, such as
`grow!($($token)* $($token)*)`, doubles the emitted tokens on every call.\n\nReduce the amount of generated code, or replace a pattern that backtracks
exponentially with one that consumes tokens deterministically.",
};

/// Macro expansion is cyclic.
pub const E2226: ErrorCode = ErrorCode {
    code: "E2226",
    title: "macro expansion is cyclic",
    explanation: "\
An item macro that generates a call to itself with the same arguments, directly
or through other macros, expands forever. The compiler detects a repeated macro
and argument pair on the expansion stack and reports the chain. It also bounds
the number of generation rounds. For example, `first!()` expanding to `second!()`
which expands back to `first!()` with the same arguments never reaches a base
case.\n\nAdd a rule that consumes part of the input, or generate a different macro whose
call has different arguments.",
};

/// Repetitions used by one template repetition have different counts.
pub const E2228: ErrorCode = ErrorCode {
    code: "E2228",
    title: "repetition lengths differ",
    explanation: "\
A template repetition `$( ... )*` repeats once per element of the captures it
uses. When it uses two captures matched by different repetitions, both counts
must be equal at that depth, because the compiler cannot decide which one wins
without inventing an order.\n\nBind the two captures in the same repetition, or emit them in separate
repetitions.",
};

/// A macro body cannot see a definition-site item.
pub const E2240: ErrorCode = ErrorCode {
    code: "E2240",
    title: "macro body cannot see a definition-site item",
    explanation: "\
Names written in a macro body resolve at the macro's definition site, not at the
call site. A path in the body therefore sees the definition module, its file's
imports, and its package's prelude. A name that exists only in the caller's
module or only as a private item of another package is not visible, and the
compiler reports that instead of silently resolving to the caller's item.\n\nImport the item beside the macro definition, or pass the caller's item through a
capture and write `#name` to use it in the caller's scope.",
};

/// `#` is used on something that is not a name.
pub const E2241: ErrorCode = ErrorCode {
    code: "E2241",
    title: "`#` must be followed by a name",
    explanation: "\
`#name` is the caller escape inside a macro template: it resolves `name` in the
caller's scope. Only an identifier or `self` can follow, because the escape
needs a name to resolve; `#` before a keyword, `_`, a literal, or punctuation has
no referent.\n\nWrite `#name` with an identifier, or `#self` for the caller's receiver.",
};

/// A generated public name is not writable by the call site.
///
/// Names a template introduces carry the definition's expansion context, so
/// code outside the macro cannot spell them. An item that code outside the
/// macro must reach therefore needs a caller-visible name: a capture written
/// with `#name`, or an identifier template written in backticks. A `public` or
/// `internal` declaration with a hygienic name is unreachable from its own
/// module, which is almost never what the macro meant.
///
/// Write the name as `#name` (caller spelling) or as a backtick template, or
/// make the declaration private to the expansion.
pub const E2242: ErrorCode = ErrorCode {
    code: "E2242",
    title: "a generated public name is not caller-visible",
    explanation: "\
`#name` is the caller escape inside a macro template: it resolves `name` in the
caller's scope. A name written literally in a template belongs to the macro's
own expansion and is invisible to the code around the call.\n\nAn item that code outside the macro must reach therefore needs a caller-visible
name: a capture written with `#name`, or an identifier template written in
backticks. A `public` or `internal` declaration with a hygienic name is
unreachable from its own module, which is almost never what the macro meant.\n\nWrite the name as `#name` or as a backtick template, or make the declaration
private to the expansion.",
};

/// A macro generated a `module` declaration.
///
/// The module tree, module identifiers, and the per-file import tables are built
/// from source before any call expands. A module produced by a call would have
/// no identifier and would silently change the meaning of every path that names
/// it, so the compiler rejects it instead of half-supporting it.
///
/// Declare the module in source and generate its items from the call, or
/// generate items whose names come from captures.
pub const E2243: ErrorCode = ErrorCode {
    code: "E2243",
    title: "a macro cannot generate a module",
    explanation: "\
The module tree is built from source before any item call expands. A module
produced by a call would have no module identifier, and every path that names it
would resolve against a tree that does not contain it, so a call cannot spell
`module child;` in its template.\n\nDeclare the module in source and let the call generate its items, or generate
the items in the invoking module.",
};

// E2113 remains reserved. The variant and glob codes are registered with their
// explanations before the phase that emits each one, so the catalogue and
// allocation order stay stable across the phased implementation.

/// A module is used where a value is required.
pub const E2086: ErrorCode = ErrorCode {
    code: "E2086",
    title: "module used as a value",
    explanation: "\
A module names a namespace, not storage. It cannot be passed, stored, assigned,
or otherwise used as a value.\n\nName an item inside the module, such as a function or constant.",
};

/// A `cfg(...)` condition has an unknown key or value shape.
pub const E2084: ErrorCode = ErrorCode {
    code: "E2084",
    title: "invalid configuration condition",
    explanation: "\
A `cfg(...)` condition is built from `feature(\"name\")`, `env(\"NAME\")`,
`target.os`, `target.arch`, `target.env`, `target.pointer_width`,
`debug_assertions`, `test`, and `bench`. Each key has a fixed shape, and a
comparison needs a string, boolean, or integer literal on its right.\n\nA misspelled key or a bare string is rejected instead of silently evaluating to
false: `cfg(\"linux\")` is not a target test, and `cfg(target.os = \"linux\")` is
missing one `=`. Write the intended key and comparison exactly.",
};

/// A `cfg` condition is attached to a field or variant.
pub const E2085: ErrorCode = ErrorCode {
    code: "E2085",
    title: "`cfg` is not valid on a field or variant",
    explanation: "\
`cfg` selects whole items and imports before name resolution. A field or enum
variant is part of its owner's layout, and removing it conditionally would make
the struct or enum shape depend on the build configuration; pattern matches,
constructors, and ABI would then disagree across targets.\n\nPlace `cfg` on the struct, enum, or item that uses the field or variant, or
declare separate types for the configurations.",
};

/// A public function signature mentions a type that is not public.
pub const E3100: ErrorCode = ErrorCode {
    code: "E3100",
    title: "public function exposes a private type",
    explanation: "\
A caller outside the package can name a public function, but it cannot name a\ntype that is private or internal to the package. A signature that mentions such\na type cannot be used, so the function cannot really be public.\n\nMake the type public and expose its module, or change the function to\n`internal`.",
};

/// A public constant or static mentions a type that is not public.
pub const E3101: ErrorCode = ErrorCode {
    code: "E3101",
    title: "public value exposes a private type",
    explanation: "\
A public constant or static is part of the package API, so its declared type\nmust also be part of the API. A caller cannot use the value without naming its\ntype.\n\nMake the type public and expose its module, or change the value to `internal`.",
};

/// A public trait method mentions a type that is not public.
pub const E3102: ErrorCode = ErrorCode {
    code: "E3102",
    title: "public trait method exposes a private type",
    explanation: "\
A public trait is implemented and called from other packages. Every parameter\nand return type of its methods must therefore be public as well, including the\ntypes of default methods.\n\nMake the type public and expose its module, or change the method and trait to\n`internal`.",
};

/// A public bound mentions a trait that is not public.
pub const E3103: ErrorCode = ErrorCode {
    code: "E3103",
    title: "public bound exposes a private trait",
    explanation: "\
A bound is part of a declaration's interface. A caller outside the package\ncannot satisfy or name a bound whose trait is private or internal, so the\ndeclaration cannot be used as public.\n\nMake the trait public and expose its module, or change the declaration to\n`internal`.",
};

/// A public struct field mentions a type that is not public.
pub const E3104: ErrorCode = ErrorCode {
    code: "E3104",
    title: "public field exposes a private type",
    explanation: "\
A public field can be read and written from another package, which requires\nthe field's type to be nameable there. A private field type would make the\nfield unusable while documenting it as public.\n\nMake the field type public and expose its module, make the field private, or\nchange the struct to `internal`.",
};

/// A public enum variant mentions a type that is not public.
pub const E3105: ErrorCode = ErrorCode {
    code: "E3105",
    title: "public variant exposes a private type",
    explanation: "\
A variant of a public enum can be constructed and matched from another\npackage, so every type it carries must be public too. Otherwise the variant\ncould be named but never built.\n\nMake the carried type public and expose its module, or change the enum to\n`internal`.",
};

/// An `owned_view` call is invalid.
pub const E3106: ErrorCode = ErrorCode {
    code: "E3106",
    title: "invalid owned view",
    explanation: "\
`owned_view(owner, source)` converts a raw pointer into a safe reference and
attaches the reference's loan to `owner`. It requires an initialized owner place
that is not reached through a raw pointer, and a raw source pointer whose
pointee has a stable representation: a sized type, `[T]`, `str`, `dyn Trait`, or
a type parameter. A dependent instance is resolved during monomorphization; an
opaque or C-signature instance is `E3108`. The source's raw pointer kind selects
the result: `*raw P` becomes `*P`, and `*raw mut P` becomes `*mut P`.\n\nThe same diagnostic rejects `&*pointer` and `&mut *pointer` when `pointer` is a
fat raw pointer. Those expressions have no owner to borrow, so a container method
must call `owned_view` with its owning place instead.\n\nPass the storage owner, not the pointer field, and make sure the owner is a
local, a static, or a checked reference dereference. A dereference of a temporary
reference is valid too: the compiler promotes that reference to the enclosing
block, so `*identity(&buffer)` remains a checked owner. A raw dereference is not
a checked owner and is always rejected.",
};

/// A public type alias exposes a type that is not public.
pub const E3107: ErrorCode = ErrorCode {
    code: "E3107",
    title: "public type alias exposes a private type",
    explanation: "\
A public alias is part of the package API, so another package can name it. The
alias is transparent, which means every use also needs the target type to be
nameable outside the package. A target that is private or internal therefore
makes the alias unusable despite its public spelling.\n\nMake the target public and expose its module, change the alias to `internal`,
or alias a public type instead.",
};

/// An operation needs pointer metadata that the pointee does not fix yet.
pub const E3108: ErrorCode = ErrorCode {
    code: "E3108",
    title: "pointer metadata depends on a pointee with no known layout",
    explanation: "\
A pointer to a relaxed parameter may be thin for `i32`, fat with a length for
`str` or `[T]`, or fat with a vtable for `dyn Trait`. The operation requested
here needs to know which metadata the pointer carries, but the generic body is
checked before the concrete argument is known.\n\nAn opaque or C-signature pointee has no Seal layout at all, so a safe reference
to it cannot be formed and its concrete instantiation keeps the same
restriction.\n\nConstrain the parameter with `T: Sized` when the operation only makes sense for
thin pointers, specialize the concrete pointee, or move the operation to a
concrete wrapper. Copying, passing, and returning the pointer itself remain
allowed.",
};

/// A `raw_view` call is invalid.
pub const E3109: ErrorCode = ErrorCode {
    code: "E3109",
    title: "invalid raw view",
    explanation: "\
`raw_view(pointer)` copies a raw pointer's representation into a safe reference
without attaching an owner loan. It requires a raw source pointer and a pointee
whose representation this surface can copy: a sized type, `str`, `[T]`, or
`dyn Trait`. A type parameter is accepted and resolved per instance. Opaque
types, C function signatures, `Never`, and unresolved inference are rejected.
The source kind selects the result: `*raw P` becomes `*P`, and `*raw mut P`
becomes `*mut P`.\n\nThe call is safe only under the caller's unsafe contract: the pointer must be
non-null, aligned, initialized, valid for the accessed bytes, and kept alive for
every use of the view. A slice or string length and a trait-object vtable must
be valid too. The compiler does not insert runtime checks.\n\nCast the address to a raw pointer before creating the view, and use a supported
pointee: a sized type, `str`, `[T]`, `dyn Trait`, or a concrete type argument.
Use `owned_view` instead when a container owns the allocation and must keep it
borrowed.",
};

/// A union field is read without proving it is the active field.
pub const E3110: ErrorCode = ErrorCode {
    code: "E3110",
    title: "union field access is not proven active",
    explanation: "\
A union holds exactly one field at a time, and reading another field reinterprets
its bytes. The compiler tracks the active field through literals and assignments
and accepts a read, borrow, or move of that field without further ceremony. Any
other access needs the programmer to assert that the read is intended.\n\nProve the active field by constructing the union with that field, or wrap the
access in `unsafe { ... }`. An `unsafe` block grants access to inactive and
unknown fields, but never to a union that is uninitialized or moved; that is a
use of an uninitialized value and stays an error.",
};

/// A propagated carrier has no `Try` implementation.
pub const E3111: ErrorCode = ErrorCode {
    code: "E3111",
    title: "carrier has no `Try` implementation",
    explanation: "\
The postfix `?` operator asks a carrier whether it continues with a value or
breaks with a residual. That behavior is supplied by `Try<Output, Residual>`;
without an implementation or a visible bound, the compiler cannot select the
branch call or know the output and residual types.\n\nImplement `Try<Output, Residual>` for the carrier, with `branch` returning
`ControlFlow<Residual, Output>`, or add a `Try` bound when the carrier is a type
parameter. The output and residual are never chosen from surrounding context.",
};

/// A propagated residual has no conversion into the destination.
pub const E3112: ErrorCode = ErrorCode {
    code: "E3112",
    title: "residual cannot convert into the destination",
    explanation: "\
A `?` returns early from the innermost function or closure. The value carried by
the failure path is a residual, and the destination must implement
`FromResidual<Residual>` so that the residual can become the destination value.\n\nImplement `FromResidual<Residual>` for the destination, or convert the carrier
explicitly with `map_err`, `ok_or`, or `ok` before applying `?`. A conversion is
never applied implicitly. Propagation in `main`, tests, and benchmarks has no
supported destination carrier and needs a fallible helper instead.",
};

/// A `?` appears in a constant context.
pub const E3113: ErrorCode = ErrorCode {
    code: "E3113",
    title: "`?` is not allowed in a constant context",
    explanation: "\
`?` propagates by returning early from the enclosing function or closure. A
constant initializer and a `const func` body have no runtime return path, and the
protocol calls are checked as ordinary runtime calls.\n\nMove the fallible work into a non-constant function, or handle the carrier
explicitly inside the constant expression. There is no const-evaluation fallback
for propagation.",
};

/// A closure's return type is unknown at a `?`.
pub const E3114: ErrorCode = ErrorCode {
    code: "E3114",
    title: "cannot infer the closure result for `?`",
    explanation: "\
The destination of `?` is the return type of the innermost closure. A closure
return type that is still an inference variable cannot select
`FromResidual<Residual>`, and inventing one would make the closure's signature
depend on the propagation itself.\n\nAnnotate the closure result, or use the closure where a function pointer or
`Fn` signature fixes the result type. The checker does not defer the conversion
to a later inference pass.",
};

/// More than one protocol candidate matches a `?`.
pub const E3115: ErrorCode = ErrorCode {
    code: "E3115",
    title: "`?` is ambiguous for the selected type",
    explanation: "\
Propagation selects one `Try` implementation for the carrier and one
`FromResidual` implementation for the destination. More than one matching
candidate leaves the output, residual, or conversion undecided, so no call can
be recorded.\n\nRemove the overlapping bound or implementation, or make the carrier concrete
enough that only one candidate applies. A carrier has exactly one `Try`
behavior, and a destination selects its conversion by the exact residual type.",
};

/// The result of a `?` still contains inference variables.
pub const E3116: ErrorCode = ErrorCode {
    code: "E3116",
    title: "cannot infer the result of `?`",
    explanation: "\
A `?` needs a concrete output type and residual type to record its branch call,
and a concrete destination to select the residual conversion. If any of them is
still an inference variable after the protocol is selected, later phases would
have to guess an instantiation.\n\nAdd a type annotation for the carrier, output, residual, or destination, or use
a protocol implementation whose type arguments are fixed. The checker does not
default an unresolved result.",
};

/// An `offset_of` field path is invalid.
pub const E3117: ErrorCode = ErrorCode {
    code: "E3117",
    title: "invalid `offset_of` field path",
    explanation: "\
`offset_of::<T>(field.path)` takes a field path, not a value expression: a
field name followed by named or tuple field selections, as in `x`,
`inner.value`, or `pair.0`. The path must name a field of a struct or union, or
an element of a tuple. Array indices are not supported, and an enum has no
fields outside a variant.\n\nWrite a field path that starts with a field name and uses `.` to select nested
named or tuple fields.",
};

/// A value layout query has no pointer or no runtime layout.
pub const E3118: ErrorCode = ErrorCode {
    code: "E3118",
    title: "invalid value layout query",
    explanation: "\
`size_of_val` and `align_of_val` read the layout of a value through a
reference or raw pointer. A bare value has no metadata word, so the compiler
cannot recover a runtime slice length, string length, or trait-object vtable.
Opaque types and C function signatures are also excluded: C owns their storage
and provides no size or alignment.\n\nPass a pointer, as in `size_of_val(&value)`, `size_of_val(slice)`, or
`size_of_val(object)`. Use `size_of::<T>()` when the type is known and sized.",
};

/// A default generic parameter is invalid.
pub const E3119: ErrorCode = ErrorCode {
    code: "E3119",
    title: "invalid default generic parameter",
    explanation: "\
A default generic parameter is written as a type default `T = Type` after the
parameter's bounds, or as a const default `const N: usize = 4` after the
parameter's scalar type. Defaults are allowed only on struct, enum, union,
trait, and type alias declarations. They must be trailing:
once any type or const parameter has a default, every later parameter must
also declare one. A default may mention only parameters declared before it,
plus `Self` in a trait
declaration. A const default must be a constant expression of the parameter's
scalar type.\n\nDefault expansion must terminate. A chain such as `struct A<T = B> { value: T }
struct B<U = A> { value: U }` is a cycle and is rejected with the declarations
in the path. A trait object cannot use a default that mentions `Self`, because
the object has no concrete self type; write that argument explicitly.\n\nRemove the default, give every later parameter a default, use an earlier
parameter, write the argument explicitly, or break the cycle.",
};

/// A default type argument does not satisfy the parameter's bounds.
pub const E3120: ErrorCode = ErrorCode {
    code: "E3120",
    title: "default type argument violates a bound",
    explanation: "\
A default type argument is checked when the declaration is lowered, with the
declared bounds of the owner as assumptions. The default must satisfy the
parameter's implicit `Sized` requirement unless the parameter is `?Sized`, every
explicit `Sized` or `Copy` bound, and every trait bound. A `?Sized` parameter
accepts unsized defaults such as `str`, `[T]`, and `dyn Trait`.\n\nChoose a default that satisfies the bounds, relax the parameter with `?Sized`,
or add the missing trait implementation. A default that mentions a trait's
`Self` defers only its `Sized` obligation, because the concrete self type is
not known at the declaration; its other bounds are still checked here.",
};

/// A public generic default exposes a non-public type.
pub const E3121: ErrorCode = ErrorCode {
    code: "E3121",
    title: "public generic default exposes a private type",
    explanation: "\
A default type argument is part of the declaration's public surface: a consumer
that omits the argument must be able to name the default type. A default that
names a private or internal type therefore makes the public declaration
unusable outside the package.\n\nMake the default type public and expose its module, use a public type as the
default, or reduce the declaration's visibility.",
};

/// An offset query selects a dynamically sized tail.
pub const E3122: ErrorCode = ErrorCode {
    code: "E3122",
    title: "cannot take the offset of an unsized tail",
    explanation: "\
A custom dynamically sized struct stores its prefix fields at fixed offsets and
its trailing field after a metadata-dependent amount of padding. The runtime
tail offset depends on the concrete value's metadata, so it is not a constant
that `offset_of` can return.\n\nSelect a prefix field instead. To reach the tail at run time, use the pointer's
data and metadata with a layout query such as `size_of_val`.",
};

/// An associated-type declaration or definition is written in an invalid form.
pub const E3123: ErrorCode = ErrorCode {
    code: "E3123",
    title: "invalid associated type declaration",
    explanation: "\
An associated type has exactly two forms. A trait declares it without a
definition, as `type Name;`, and may bound it, as `type Name: ?Sized;`. An
implementation supplies it with a definition, as `type Name = Type;`, and cannot
repeat the trait's bounds.

Write the declaration in the trait and the definition in the implementation.
Generic associated types are reserved for a later language item, so a parameter
list on the name is rejected; write the plain `type Name;` form. An associated
type also belongs to a trait, so a `type` item in an inherent impl is rejected.
An associated constant has no parameter list either: `const NAME<T>: Type;` is
rejected; write `const NAME: Type;`.",
};

/// An associated type is declared, defined, or bound twice.
pub const E3124: ErrorCode = ErrorCode {
    code: "E3124",
    title: "associated type specified twice",
    explanation: "\
Every associated type has exactly one definition per implementation. A trait
declares the name once, and an implementation supplies it once, either with a
`type Name = Type;` item or with a `Name = Type` binding in the impl header. A
second declaration in the trait, a second definition in the impl, and using both
spellings for one name are all rejected.

Keep one definition: remove the duplicate declaration, or choose the header
binding or the body definition, not both.",
};

/// An associated type name is unknown in this position.
pub const E3125: ErrorCode = ErrorCode {
    code: "E3125",
    title: "unknown associated type",
    explanation: "\
A definition or a binding must name an associated type declared by the trait it
implements. The trait's own declarations are the only valid names: a name
declared by a supertrait belongs to that supertrait, and an implementation
cannot define it through the sub-trait.

Check the spelling against the trait declaration, define the missing name in the
trait, or implement the supertrait that declares it.",
};

/// An implementation omits a required associated type.
pub const E3126: ErrorCode = ErrorCode {
    code: "E3126",
    title: "missing associated type",
    explanation: "\
An associated type is part of the trait's contract: the compiler cannot choose
the type an implementation should use. Every implementation therefore supplies
exactly one definition for each associated type its trait declares, through a
`type Name = Type;` item in the impl body or a `Name = Type` binding in the impl
header.

Add the missing definition to this implementation.",
};

/// An associated-type binding appears where only a type argument is allowed.
pub const E3127: ErrorCode = ErrorCode {
    code: "E3127",
    title: "associated type binding is not allowed here",
    explanation: "\
A `Name = Type` binding constrains an associated type of a trait, so it is legal
only in a trait path: a generic bound, a `where` predicate, a supertrait, an
implementation header, and a `dyn` type. A type path names a type and its type
arguments, an expression turbofish supplies generic arguments, a `use`
declaration names items, and an impl self type is a plain type, so none of them
accept a binding.

Remove the binding, or move the constraint to a bound such as `T: Trait<Name =
Type>`. A bound written with `:` belongs on the associated type declaration in
the trait.",
};

/// An associated-type definition violates a declared bound.
pub const E3128: ErrorCode = ErrorCode {
    code: "E3128",
    title: "associated type does not satisfy its bounds",
    explanation: "\
The trait's declaration states what every definition must satisfy: `Sized`
unless relaxed with `?Sized`, `Copy` when declared, and any trait bounds. The
implementation's definition is checked against those bounds with the
implementation's own generic environment.

Choose a definition that satisfies every declared bound, or relax the bound in
the trait declaration.",
};

/// A projection cannot be resolved.
pub const E3129: ErrorCode = ErrorCode {
    code: "E3129",
    title: "cannot resolve the associated type",
    explanation: "\
`T::Name` and `Self::Name` are shorthands: they name the associated type
`Name` of the one trait visible at that position. The qualified form
`<T as Trait>::Name` always works and states which trait is meant.

When the base names a concrete type, the trait must be implemented for it
somewhere in the package. When several visible traits declare a type with that
name, write the qualified form to choose one. A definition that refers to itself,
directly or through another associated type, is also reported here because it has
no type.",
};

/// A trait object does not determine an associated type.
pub const E3130: ErrorCode = ErrorCode {
    code: "E3130",
    title: "trait object must specify its associated types",
    explanation: "\
A trait object erases the concrete type, so the only way to know what an
associated type is behind `dyn Trait` is to write it on the object. Every
associated type of the principal trait therefore needs a `Name = Type` binding
in the `dyn` type.

Write the binding, as in `*dyn Trait<Name = u8>`. An associated type of a
supertrait must be determined by the principal trait's declaration, such as
`trait Sub: Trait<Name = u8>`, or by the object's own binding set.",
};

/// An implementation disagrees with a required associated-type binding.
pub const E3131: ErrorCode = ErrorCode {
    code: "E3131",
    title: "associated type binding does not match the implementation",
    explanation: "\
A `Name = Type` binding is a promise about the implementation: the type the
implementation chooses for `Name` must be exactly `Type`. The compiler proves
this when a goal with a binding is checked and when a value is coerced to a trait
object with bindings.

Change the binding to the type the implementation chooses, or change the
implementation's definition. Two objects that bind the same trait differently are
different types, so `dyn Trait<Name = u8>` and `dyn Trait<Name = i32>` are not
interchangeable.",
};

/// A dereference chain repeats a type or exceeds its bound.
pub const E3132: ErrorCode = ErrorCode {
    code: "E3132",
    title: "dereference chain does not terminate",
    explanation: "\
Autoderef follows `Deref::Target` from one type to the next. A target that
reaches a type already on the chain would repeat forever, and a chain longer
than sixteen steps is rejected before lookup can grow without bound. Both
cases mean the search cannot name a final type.\n\nMake the target strictly smaller, break the cycle at the intended step with an
explicit dereference, or implement the operation on one of the types on the
chain.",
};

/// An exclusive dereference is required but `DerefMut` is not implemented.
pub const E3133: ErrorCode = ErrorCode {
    code: "E3133",
    title: "exclusive dereference needs `DerefMut`",
    explanation: "\
`Deref` only lends shared access to its target. Writing, taking an exclusive
reference, or calling a method with an exclusive receiver needs `DerefMut`,
whose `deref_mut` method returns `*mut Target`.\n\nImplement `DerefMut` for the value type together with its `Deref`
implementation, or use a shared read through `Deref`.",
};

/// A non-`Copy` value would be moved out of a dereference.
pub const E3134: ErrorCode = ErrorCode {
    code: "E3134",
    title: "cannot move out of a dereference",
    explanation: "\
Dereferencing a value produces a place reached through the reference returned
by `Deref::deref` or `DerefMut::deref_mut`. That place belongs to the value
that owns the target, so reading a non-`Copy` value out of it would leave the
owner's storage uninitialized.\n\nCopy a `Copy` value, borrow the target instead, or use an owner operation such
as `Box::into_inner` to move the owned value out.",
};

/// A `CoerceUnsized` implementation has an invalid shape.
pub const E3135: ErrorCode = ErrorCode {
    code: "E3135",
    title: "invalid `CoerceUnsized` implementation",
    explanation: "\
`CoerceUnsized<Target>` opts a sized struct into an owning pointer conversion.
The implementation is valid only when `Self` and `Target` instantiate the same
struct, both are sized, exactly one field differs, every sibling field has the
same type, and the changed field is either a pointer pair of one kind or another
wrapper with its own valid `CoerceUnsized` implementation.\n\nThe single changed field is what makes the representation conversion
deterministic: the compiler can convert that field and copy every other field
exactly once. Change an allocator, state, or second pointer field and ownership
becomes ambiguous, so the implementation is rejected.",
};

/// An owning unsizing plan repeats a wrapper or exceeds its bound.
pub const E3136: ErrorCode = ErrorCode {
    code: "E3136",
    title: "owning unsizing path does not terminate",
    explanation: "\
An owning unsizing plan follows the one changed field from the source wrapper to
the pointer that supplies the metadata. A pair of wrapper instantiations that
repeats on that path would recurse forever, and a path longer than sixteen
levels is rejected before the search can grow without bound.\n\nBreak the cycle in the changed field, or use a shallower wrapper. A valid plan
ends at an array viewed as a slice or a concrete value viewed as a trait object.",
};

/// Owning unsizing is requested in a constant context.
pub const E3137: ErrorCode = ErrorCode {
    code: "E3137",
    title: "owning unsizing is not allowed in a constant context",
    explanation: "\
An owning unsizing conversion changes a struct by rebuilding its pointer field,
possibly from a thin pointer into a fat pointer. Constant evaluation has no
runtime metadata construction for this operation, so a `const` initializer and a
`const func` reject it at the coercion site.\n\nConstruct the wrapper at run time, or keep the pointer as the unchanged thin
form in the constant. The restriction is part of the language contract, not an
unimplemented corner: a constant never observes a partially converted owner.",
};

/// A required associated constant has no definition in this implementation.
pub const E3138: ErrorCode = ErrorCode {
    code: "E3138",
    title: "a required associated constant is not defined",
    explanation: "\
A trait declares `const NAME: Type;` without a value to require one definition
per implementation. An implementation that defines neither the constant nor a
default in the trait leaves the value unknown, so a read of `Type::NAME` would
have nothing to produce.\n\nDefine the constant in the implementation with `const NAME: Type = value;`, or
write a default in the trait so implementations may inherit it.",
};

/// An implementation defines an associated constant the trait does not declare.
pub const E3139: ErrorCode = ErrorCode {
    code: "E3139",
    title: "this associated constant is not declared by the trait",
    explanation: "\
An implementation of a trait may only define the constants that trait declares.
An extra `const NAME: Type = value;` item would have no declaration to agree
with, so its type and its default could never be checked against the contract
and no `Type::NAME` read would select it.\n\nRemove the item, or declare `const NAME: Type;` in the trait first.",
};

/// An associated constant's type does not match its declaration.
pub const E3140: ErrorCode = ErrorCode {
    code: "E3140",
    title: "associated constant type does not match its declaration",
    explanation: "\
The trait declares a constant with one type, and every implementation must
repeat exactly that type after substituting `Self` and the trait's arguments.
The comparison is the ordinary type equality used everywhere else: no implicit
coercion applies, so `const MAX: i32` and `const MAX: i64` disagree.\n\nWrite the declared type in the implementation, or change the declaration in the
trait.",
};

/// An associated constant name is declared more than once.
pub const E3141: ErrorCode = ErrorCode {
    code: "E3141",
    title: "associated constant name is declared more than once",
    explanation: "\
Methods and associated constants share the value namespace of their owner. Two
constants with one name, or a constant and a method with one name, would make
`Owner::NAME` ambiguous, so only one member may own the name.\n\nRename one of the members. An associated type may share the spelling, because a
type and a value are different namespaces.",
};

/// An associated constant declaration is invalid for its owner.
pub const E3142: ErrorCode = ErrorCode {
    code: "E3142",
    title: "invalid associated constant declaration",
    explanation: "\
The form of an associated constant depends on where it is written. A trait may
declare `const NAME: Type;` (required) or `const NAME: Type = value;` (default).
An implementation, inherent or not, must define the value with
`const NAME: Type = value;`.\n\nSupply the missing value, or move the declaration into a trait.",
};

/// An associated constant is read through a trait object.
pub const E3143: ErrorCode = ErrorCode {
    code: "E3143",
    title: "an associated constant cannot be read through a trait object",
    explanation: "\
`dyn Trait` erases the concrete type, and an associated constant is a value of
that type rather than a call target: a vtable slot could not carry it, and no
single value exists for the erased `Self`.\n\nRead the constant through a concrete type or a type parameter bounded by the
trait, where the implementation is known at compile time.",
};

/// A written region does not name a declared region parameter.
pub const E3144: ErrorCode = ErrorCode {
    code: "E3144",
    title: "region name is not declared",
    explanation: "\
A region written in a type must be declared by the item that writes it: a
parameter of the function, the method's `Self`, an enclosing impl or trait, or
the reserved name `'static`.\n\nDeclare the region in the item's parameter list, or use `'_` when the region
should be inferred.",
};

/// `'_` on a result with several input regions.
pub const E3145: ErrorCode = ErrorCode {
    code: "E3145",
    title: "`'_` on the result of a function with several input regions",
    explanation: "\
`'_` asks the compiler to infer the region, and there is nothing to infer it
from when a function has more than one input region: the result could borrow
from any of them, and the intent is ambiguous.\n\nName the region the result borrows from, such as `-> *'a T`, or leave the region
out and keep today's rule that the result may borrow from any input.",
};

/// A declared region parameter appears in no type.
pub const E3146: ErrorCode = ErrorCode {
    code: "E3146",
    title: "region parameter is unused",
    explanation: "\
A region parameter is a promise about the loans a caller passes. A parameter
that appears in no parameter or result type promises nothing and cannot be
inferred at a call, so the signature says less than the author intended.\n\nUse the region in a reference or an aggregate type, or remove it from the list.",
};

/// Two region parameters share one name.
pub const E3147: ErrorCode = ErrorCode {
    code: "E3147",
    title: "duplicate region parameter",
    explanation: "\
Two region parameters with the same name in one declaration would be two
different promises that read as one. Region names must be distinct in an item's
scope, exactly like type parameter names.\n\nRename one of the parameters.",
};

/// A region is written where no reference exists.
pub const E3148: ErrorCode = ErrorCode {
    code: "E3148",
    title: "region written where no reference exists",
    explanation: "\
A region describes the loans a reference or an aggregate's fields carry. A raw
pointer, a scalar, or an opaque type has no region, and writing one there says
nothing about any loan.\n\nRemove the region, or use a reference when the value should carry a loan.",
};

/// `'static` is declared as a parameter.
pub const E3149: ErrorCode = ErrorCode {
    code: "E3149",
    title: "`'static` cannot be a region parameter",
    explanation: "\
`'static` is the set of loans into program-lifetime storage. It is not a name a
declaration can bind: a caller cannot pass a shorter region for it, and every
use already has a meaning.\n\nUse `'static` directly in the type, and remove it from the parameter list.",
};

/// An outlives predicate is malformed or names a type.
pub const E3150: ErrorCode = ErrorCode {
    code: "E3150",
    title: "malformed outlives bound",
    explanation: "\
An outlives bound relates two regions: `'longer: 'shorter` promises that every
loan of the longer region is also a loan of the shorter one. Writing a type or a
lifetime where a region is required does not express that promise.\n\nWrite `'a: 'b` with two declared regions, or remove the predicate.",
};

/// A function-pointer type names a region from an enclosing scope.
///
/// A pointer type is universal over the regions it names: each call chooses
/// them. A region that resolves to the declaration around the type would tie the
/// pointer to one caller's loan, which the type cannot promise.
pub const E3151: ErrorCode = ErrorCode {
    code: "E3151",
    title: "function-pointer type captures an outer region",
    explanation: "\
A function-pointer type is universal over the regions it names, so every call \nchooses them. The pointer names a region from the declaration around it, which \nwould tie the type to one caller's loan.\n\nDeclare the region in the pointer's binder, as in `for<'a> func(*'a T) -> *'a T`,\nor take it as a parameter of the call.",
};

/// A region argument list does not match the declaration.
pub const E3152: ErrorCode = ErrorCode {
    code: "E3152",
    title: "wrong number of region arguments",
    explanation: "\
A type that declares region parameters takes exactly one region argument for
each of them, written before the type arguments: `Held<'a>` for
`struct Held<'a>`. A declaration with no region parameter takes none.\n\nSupply one region per declared parameter, or remove the extra arguments.",
};

/// A trait implementation does not implement one of the trait's supertraits.
pub const E3153: ErrorCode = ErrorCode {
    code: "E3153",
    title: "trait implementation misses a supertrait",
    explanation: "\
A trait can require another trait as a supertrait. Implementing the subtrait
promises every supertrait for the same type, so a proof of the subtrait implies
the supertrait too. An implementation without the supertrait would make that
promise untrue.\n\nImplement the supertrait for the type, or remove the subtrait implementation.",
};

/// A const parameter type is not a concrete scalar.
pub const E3154: ErrorCode = ErrorCode {
    code: "E3154",
    title: "unsupported const parameter type",
    explanation: "\
A const generic parameter stores a value known at compile time, so its type
must be a concrete scalar: an integer type, `usize`, `bool`, or `char`.
Floating-point types, pointers, references, aggregates, and generic types have
no scalar constant representation in the type system.\n\nUse a supported scalar type, or take the value as a normal parameter.",
};

/// A const argument does not have the expected scalar type.
pub const E3155: ErrorCode = ErrorCode {
    code: "E3155",
    title: "const argument type mismatch",
    explanation: "\
A const generic argument must have the scalar type declared for the parameter,
and an array length must have type `usize`. A literal, a const parameter, or an
evaluated expression whose type differs is rejected instead of being coerced.
\nWrite a value of the expected scalar type, or change the parameter's declared
type.",
};

/// A const generic argument is missing or unresolved.
pub const E3156: ErrorCode = ErrorCode {
    code: "E3156",
    title: "missing or unresolved const argument",
    explanation: "\
A declaration with a const generic parameter needs a value for that parameter
at every use site unless the parameter has a default. An inferred argument `_`
must also be determined by the context before checking ends.\n\nSupply a concrete value or a const parameter name, give the parameter a
default, or make the surrounding type provide the inferred value.",
};

/// A generic argument has the wrong kind for its parameter.
pub const E3157: ErrorCode = ErrorCode {
    code: "E3157",
    title: "generic argument kind mismatch",
    explanation: "\
Generic parameters are ordered and each one is either a type parameter or a
const parameter. A type argument cannot fill a const parameter, and a const
argument cannot fill a type parameter.\n\nWrite an argument of the kind the parameter declares, in declaration order.",
};

/// An evaluated array length is outside the supported range.
pub const E3158: ErrorCode = ErrorCode {
    code: "E3158",
    title: "array length out of range",
    explanation: "\
An array length must be a non-negative integer no larger than `u32::MAX` and
must fit the target address space once multiplied by the element size.
Negative evaluated lengths and lengths above the limit are rejected before
layout and code generation.\n\nWrite a length in the supported range.",
};

/// A type-level const needs a concrete value or a parameter determined by its
/// implementation header.
pub const E3159: ErrorCode = ErrorCode {
    code: "E3159",
    title: "type-level const needs a concrete value",
    explanation: "\
A type-level constant expression is evaluated when the type is formed. Some
positions must know the value before generic arguments are substituted: an
implementation header, a layout query, and an item that cannot depend on an
unresolved parameter all need a concrete scalar. An expression that still
depends on a generic parameter cannot satisfy that requirement. An
implementation const parameter also needs to occur in the self type or the
trait arguments, because only the header selects the implementation.\n\nUse a literal, a constant that does not depend on a parameter, name the
parameter in the implementation header, or move the expression into a generic
body where it is evaluated per instance.",
};

/// A const expression is not allowed in a position that requires a concrete
/// signature.
pub const E3160: ErrorCode = ErrorCode {
    code: "E3160",
    title: "const expression is not allowed here",
    explanation: "\
An implementation header selects an implementation before generic bodies are
checked. A constant expression written in the header would have to be evaluated
before the declaration it belongs to exists, so generic const expressions are
not allowed there.\n\nWrite a concrete constant or parameter in the header and use the expression
inside the body or a type argument.",
};

/// A `let` binding pattern is refutable.
pub const E3161: ErrorCode = ErrorCode {
    code: "E3161",
    title: "refutable pattern in `let` binding",
    explanation: "\
A `let` binding without `else` must accept every value of the initializer type.
A pattern that can fail, such as an enum variant, a literal, or a struct pattern
with a refutable field, would silently leave the bindings unset for the values
it does not match.\n\nWrite an irrefutable pattern, or use `let pattern = value else { ... };`
with an `else` block that handles the values the pattern does not match.",
};

/// A function parameter pattern is refutable.
pub const E3162: ErrorCode = ErrorCode {
    code: "E3162",
    title: "refutable pattern in parameter",
    explanation: "\
A function parameter pattern must accept every value of its declared type. A
pattern that can fail would leave the parameter bindings unset for some
arguments.\n\nUse an irrefutable pattern such as a name, `_`, or a struct/tuple pattern
whose fields are all irrefutable, or accept the whole value as a parameter and
match it inside the body with `match` or `if let`.",
};

/// A closure parameter pattern is refutable.
pub const E3163: ErrorCode = ErrorCode {
    code: "E3163",
    title: "refutable pattern in closure parameter",
    explanation: "\
A closure parameter pattern must accept every value of its parameter type. A
pattern that can fail would leave the closure parameter bindings unset for some
calls.\n\nUse an irrefutable pattern in the closure parameter list, or accept the whole
value and match it inside the closure body.",
};

/// The `else` block of a `let` binding can complete normally.
pub const E3164: ErrorCode = ErrorCode {
    code: "E3164",
    title: "the `else` block of a `let` binding must diverge",
    explanation: "\
When a `let ... else` pattern does not match, the `else` block handles that
failure and must take control away so the bindings are never used without a
value. A block that can fall through would continue after the `let` with no
bindings initialized.\n\nEnd the `else` block with `return`, `break`, or `continue`, call
`panic(...)`, or call a function that returns `never`.",
};

/// A `let` without an initializer uses a pattern that is not one binding.
pub const E3165: ErrorCode = ErrorCode {
    code: "E3165",
    title: "`let` without an initializer must bind one name",
    explanation: "\
A `let` without `= value` declares one storage location whose value is
initialized later by assignment. A structural pattern or `_` cannot be left
uninitialized field by field, because there is no value to destructure and no
single binding to assign.\n\nAdd an initializer such as `let pattern = value;`, or write one binding such as
`let x: Type;` and assign to it later.",
};

/// Expression types do not match.
pub const E3001: ErrorCode = ErrorCode {
    code: "E3001",
    title: "mismatched types",
    explanation: "\
Seal has two implicit pointer conversions: a thin pointer to a sized concrete
value may become a trait-object pointer of the same reference kind, and a
pointer to a sized struct may become a pointer to the same struct with a
compatible unsized tail. Apart from those, the type an expression has must be
exactly the type its context requires. This applies to initializers,
assignments, arguments, returns, conditions, and the two branches of an `if`.

A literal takes the type its context requires when that type is compatible, so
`let x: i64 = 1;` is accepted, while `let x: i64 = 1i32;` is not: the suffix
pins the literal to `i32`. Choose the same type on both sides, add a suffix, or
change the declaration. The diagnostic names the expected and the found type.",
};

/// An operator cannot be applied to the operand's type.
pub const E3002: ErrorCode = ErrorCode {
    code: "E3002",
    title: "invalid operands for operator",
    explanation: "\
Each operator accepts a fixed family of types. Arithmetic operators accept
integers and floats of one type; `&`, `|`, `^`, `~`, `<<`, and `>>` accept
integers; `&&`, `||`, and `!` accept `bool`; ordering comparisons accept two
equal numeric or `char` values. `==` and `!=` also accept `bool`, `()`, arrays,
tuples, structs, and enums whose fields are themselves comparable, plus `*str`
and `*[T]`, which compare contents. Thin references and trait objects have no
equality: a reference would compare addresses, and a trait object erases its
concrete type.

Operands are never converted, so mixed-width arithmetic such as `1i32 + 1i64` is
an error even though both sides are integers. Make both operands the same type.
Negating an unsigned integer is also rejected, because the result would not fit
the operand's type.",
};

/// An `if` or `while` condition is not `bool`.
pub const E3003: ErrorCode = ErrorCode {
    code: "E3003",
    title: "condition must be `bool`",
    explanation: "\
The condition of an `if` or `while` decides control flow, so it must have type
`bool`. Seal does not use truthiness: integers, floats, characters, and
references are not conditions on their own.

Write a comparison such as `value != 0`, or bind the condition to a `bool` and
use that binding.",
};

/// A binding that is not mutable is assigned to.
pub const E3004: ErrorCode = ErrorCode {
    code: "E3004",
    title: "assignment to immutable binding",
    explanation: "\
Bindings are immutable unless declared with `let mut` (decision D8 of the memory
model). Assignment, compound assignment, `++`, and `--` all change the place, so
they require a mutable binding. Parameters are immutable too; a function that
needs to change an argument must bind it again with `let mut`.

A binding declared without an initializer is the one exception: assigning to it
for the first time initializes it (decision D9), and only later writes require
`let mut`. Declare the binding with `let mut`, or remove the write.",
};

/// An assignment target is not a local place.
pub const E3005: ErrorCode = ErrorCode {
    code: "E3005",
    title: "invalid assignment target",
    explanation: "\
An assignment target must be a local place: a `let` binding or a parameter,
possibly written in parentheses. Functions are items, not storage, so assigning
to a function name is rejected even though the name resolves.

Assign to a local binding instead, or remove the assignment.",
};

/// The callee of a call is not a function.
pub const E3006: ErrorCode = ErrorCode {
    code: "E3006",
    title: "expression is not callable",
    explanation: "\
Only function items can be called. Seal has no first-class function type yet, so
a local binding never holds a function and cannot be used as a callee. Calling a
literal, an arithmetic result, or a local binding is therefore an error.

Name the function directly, for example `compute(1)`, or remove the call.",
};

/// A function item is used where a value is required.
pub const E3007: ErrorCode = ErrorCode {
    code: "E3007",
    title: "function item used as a value",
    explanation: "\
This diagnostic is retired: a function name is a value of its own `func(...)`
type and may be stored, passed, returned, and called through the pointer.

The code stays registered because diagnostic codes are never reused. A function
that still cannot become a value reports the reason with `E3099`.",
};

/// A call supplies the wrong number of arguments.
pub const E3008: ErrorCode = ErrorCode {
    code: "E3008",
    title: "wrong number of arguments",
    explanation: "\
A call must supply exactly one argument for each parameter the function
declares. Seal has no default parameters, variadic parameters, or overloading,
so the count is fixed by the declaration.

Remove extra arguments or supply the missing ones. The diagnostic names both
counts, which makes an off-by-one easy to spot.",
};

/// A literal does not fit the type selected for it.
pub const E3009: ErrorCode = ErrorCode {
    code: "E3009",
    title: "literal out of range",
    explanation: "\
Integer literals take their type from a suffix or from the surrounding context,
and the value must fit that type. For example, `300u8` and `let x: i8 = 200;`
are rejected because the value is outside the type's range.

The range of `isize` and `usize` follows the target's pointer width, so the same
literal can be accepted for a 64-bit target and rejected for a 32-bit one. A
negative signed literal is allowed to name the type's minimum, as in `-128i8`.

Choose a wider type or a smaller value. Floating literals assigned to `f32` must
also remain finite when rounded to `f32`.",
};

/// A value with an unknown size is stored directly.
pub const E3010: ErrorCode = ErrorCode {
    code: "E3010",
    title: "value has an unsized type",
    explanation: "\
Locals, parameters, and return values are stored directly, so their type must
have a size known at compile time (decision D10 of the memory model). `str`,
slices, `dyn Trait`, and a struct with a trailing unsized field are unsized: a
string or slice carries a runtime length, a trait object has no known concrete
layout, and a custom DST has a metadata-dependent tail, so each can only appear
behind a reference.

Use `*str` for string data, `*[T]`/`*mut [T]` for a borrowed sequence,
`*dyn Trait`/`*mut dyn Trait` for dynamic dispatch, and `*S<[T]>` or `*S<T>` for
a custom DST. String literals already have type `*str`, and a range such as
`&values[..]` produces a slice reference, so both can be stored in a binding
without an annotation. A trait-object pointer is created by coercing a pointer
to a concrete implementation, and a custom DST pointer is created by coercing a
pointer to the sized struct with the same prefix and a concrete tail.",
};

/// A local is read before it is definitely initialized.
pub const E3011: ErrorCode = ErrorCode {
    code: "E3011",
    title: "use of possibly-uninitialized binding",
    explanation: "\
A `let` declaration without an initializer creates storage but does not put a
value in it (decision D9 of the memory model). Reading the binding before every
path assigns a value would observe undefined contents, so the compiler rejects
it.

Assign a value on every path before the read. An `if` initializes a binding only
when both branches assign it, or when the branch that does not assign it never
reaches the code after the `if`. Assignments inside a `while` body do not count
after the loop, because the body may run zero times.",
};

/// A dereference is applied to a value that is not a reference.
pub const E3012: ErrorCode = ErrorCode {
    code: "E3012",
    title: "cannot dereference this type",
    explanation: "\
The `*` prefix reads the value a reference or raw pointer points to, or the
`Target` of a type implementing `Deref`. A type without a `Deref`
implementation has no canonical dereference target, so the operand does not
name storage.

Write `*reference` for a checked reference, dereference a raw pointer inside
`unsafe`, or implement `Deref` for the operand type. For an exclusive read or
write, the type and the binding must also support `DerefMut`.",
};

/// A borrow is applied to an expression that is not a place.
pub const E3013: ErrorCode = ErrorCode {
    code: "E3013",
    title: "cannot borrow this expression",
    explanation: "\
`&` borrows a place: a binding, a parameter, or a dereference of a reference.
Borrowing a computed value such as `a + b` or a literal would name storage that
no binding owns, and Seal does not create hidden temporaries for borrows.

Store the value in a `let` binding and borrow that binding instead.",
};

/// An assignment writes through a shared reference.
pub const E3014: ErrorCode = ErrorCode {
    code: "E3014",
    title: "cannot write through a shared reference",
    explanation: "\
`*T` is a shared, read-only reference (decision D4 of the memory model), so
assigning through it is rejected. Only a `*mut T` reference permits writes.

Write through a `*mut T` reference, or write to the borrowed place directly by
name.",
};

/// A field is accessed on a type that has no fields.
pub const E3015: ErrorCode = ErrorCode {
    code: "E3015",
    title: "cannot access a field on this type",
    explanation: "\
Only struct values have named fields. Accessing `.x` on a scalar, a reference,
or a type with no such field cannot name storage. Seal has no automatic
dereference: a reference must be dereferenced explicitly before a field is
accessed.

Write `(*reference).field` for a reference, and check the field name against the
struct declaration.",
};

/// A struct contains itself by value.
pub const E3016: ErrorCode = ErrorCode {
    code: "E3016",
    title: "recursive type has infinite size",
    explanation: "\
A struct stored by value contains its fields inline, so a struct that contains
itself by value would need infinite storage. Recursion is allowed through a
reference, because the reference has a fixed size and the value lives elsewhere.

Store the recursive field behind a reference such as `*Node`, or break the cycle
by removing one of the fields.",
};

/// A borrow asks for exclusive access to a read-only place.
pub const E3017: ErrorCode = ErrorCode {
    code: "E3017",
    title: "cannot borrow as mutable",
    explanation: "\
`&mut place` promises exclusive access: the borrower may write the place, and no
other loan of it may overlap. A binding that is not declared `mut` does not
permit writes, and a place behind a shared reference (`*T`) is read-only
(decision D4), so neither can be borrowed exclusively.

Declare the binding with `let mut`, or borrow through a `*mut T` reference so the
place itself permits writes.",
};

/// A value is moved out of a referenced place.
pub const E3018: ErrorCode = ErrorCode {
    code: "E3018",
    title: "cannot move out of a reference",
    explanation: "\
Reading `*reference` by value moves the pointee when its type is not `Copy`, but
the pointee belongs to whoever created the reference: moving it would leave that
storage uninitialized behind the owner's back. Only `Copy` values may be read
through a reference by value.

Borrow the pointee instead, as in `&*reference`, or copy the fields you need into
    a new value. This rule is about reading a pointee by value. A pattern that
    matches through a reference does not move its fields or elements: a `Copy`
    value binds by value, and a non-`Copy` one binds as `*T` or `*mut T`.",
};

/// An empty array literal has no element type to infer.
pub const E3019: ErrorCode = ErrorCode {
    code: "E3019",
    title: "cannot infer array element type",
    explanation: "\
An empty array literal `[]` contains no value that could determine its element
type. Unlike a non-empty literal, there is no first element whose type the rest
of the array can follow.

Give the binding, parameter, or return position a type annotation such as
`[i32; 0]`, or write at least one element.",
};

/// A repeated array literal would copy a non-`Copy` value.
pub const E3020: ErrorCode = ErrorCode {
    code: "E3020",
    title: "cannot repeat a non-`Copy` value",
    explanation: "\
`[value; N]` builds an array by copying `value` into every element. A type that
is not `Copy` owns its contents and cannot be duplicated bitwise, so repeating
it would create several owners of the same storage.

Use an explicit literal when each element can be constructed separately. A
struct or enum is `Copy` only with an explicit implementation and only when every
field is `Copy`, while scalars, references, and arrays of `Copy` elements are.",
};

/// An index expression is applied to a type that is not an array.
pub const E3021: ErrorCode = ErrorCode {
    code: "E3021",
    title: "cannot index this type",
    explanation: "\
The `base[index]` syntax selects an element of a fixed-size array or a slice, or
calls a custom `Index<Key>`/`IndexMut<Key>` implementation and selects its
`Output`. A scalar, a struct without the protocol, and a string have no element
to select.

Use an array, slice, or a type with a matching protocol implementation. Built-in
arrays and slices use a `usize` index with a bounds check; a custom
implementation chooses its key type and defines `Output`. If the base is a reference,
indexing follows it before selecting the built-in or protocol path.",
};

/// A constant array index is outside the array bounds.
pub const E3022: ErrorCode = ErrorCode {
    code: "E3022",
    title: "array index is out of bounds",
    explanation: "\
An array of length `N` has valid indices `0..N`. When the index is a literal,
the compiler knows the value and rejects it before the program runs, instead of
leaving a guaranteed panic in the generated code.

The last valid index is `length - 1`. For an empty array, no index is valid.",
};

/// An array is too large for the target's address space.
pub const E3023: ErrorCode = ErrorCode {
    code: "E3023",
    title: "array is too large for the target",
    explanation: "\
The size of an array is the element size multiplied by its length. On a target
with 32-bit pointers, a type whose size exceeds `usize::MAX` cannot be stored in
memory or addressed by one pointer.

Use a smaller length or a smaller element type. The check runs against the
selected target, not the host.",
};

/// A slice operation is invalid for the value's type or mutability.
pub const E3024: ErrorCode = ErrorCode {
    code: "E3024",
    title: "invalid slice operation",
    explanation: "\
A slice is an unsized view over contiguous elements. It is created by borrowing
a range, such as `&values[start..end]`, and only a `*[T]` or `*mut [T]` can be
stored or passed. A bare range is unsized, only arrays and slice references can
be sliced, and a mutable slice requires a writable source.

Borrow the range, make sure the base is an array or slice, and use a `*mut`
source or a `mut` binding when the slice is mutable.",
};

/// The `len` built-in received a value that is not a slice reference.
pub const E3025: ErrorCode = ErrorCode {
    code: "E3025",
    title: "`len` requires a slice reference",
    explanation: "\
`len` reads the length word of a slice reference. Values of other types do not
carry a runtime length, so the compiler cannot answer without a slice.

Create a slice first, as in `len(&values[..])`, and pass that reference.",
};

/// A constant slice range has its start after its end.
pub const E3026: ErrorCode = ErrorCode {
    code: "E3026",
    title: "slice range is empty because start exceeds end",
    explanation: "\
A range selects elements from `start` up to, but not including, `end`. When both
bounds are literals and `start > end`, the range can never select anything, so
the compiler reports it instead of leaving a guaranteed runtime panic.

Write a range whose start is at most its end, or swap the bounds.",
};

/// A method name is not available for the receiver type.
pub const E3027: ErrorCode = ErrorCode {
    code: "E3027",
    title: "no such method",
    explanation: "\
A struct method comes from an `impl` block for that struct, a trait method from\nan implemented trait, and an intrinsic method from the compiler-owned scalar,\narray, or slice catalog. On a trait object, lookup covers the principal trait\nand every supertrait; a name none of them declares cannot be called.\n\nCheck the spelling, the impl block, and the traits in scope, or dereference the\nreceiver until it reaches the type that defines the method. The intrinsic\ncatalog documents every compiler-owned name. If a supertrait declares the name\nbut the principal trait does not, call it through a `*dyn` pointer whose\nprincipal trait is that supertrait.",
};

/// A method call supplies the wrong number of arguments.
pub const E3028: ErrorCode = ErrorCode {
    code: "E3028",
    title: "wrong number of method arguments",
    explanation: "\
Methods have fixed signatures. A call must supply one argument for each\nparameter after the receiver; there are no defaults or overloads. An associated\nfunction has no receiver, so all of its parameters are call arguments.\n\nPass exactly the number of arguments in the selected declaration or intrinsic\nsignature.",
};

/// A modifying method has a receiver that cannot be written.
pub const E3029: ErrorCode = ErrorCode {
    code: "E3029",
    title: "method receiver is not writable",
    explanation: "\
A method with an exclusive receiver, and an intrinsic such as `reverse`, `fill`,\nor `toggle`, modifies its receiver. It requires a mutable binding, or a place\nreached through a `*mut T` reference. A shared reference, an immutable binding,\nand a shared trait object (`*dyn Trait`) do not permit the write.\n\nDeclare the binding with `let mut`, call the method through a mutable reference,\nor use a `*mut dyn Trait` receiver when dispatching dynamically.",
};

/// `fill` is called on a sequence whose element type is not `Copy`.
pub const E3030: ErrorCode = ErrorCode {
    code: "E3030",
    title: "`fill` requires a `Copy` element",
    explanation: "\
`fill(value)` writes the same value into every element. Writing a non-`Copy`\nvalue into several elements would duplicate ownership, which Seal forbids.\n\nUse a `Copy` element type, or assign each element separately. `swap` and\n`reverse` move elements between positions and do not require `Copy`.",
};

/// A method receiver does not have the type or adjustment the method expects.
pub const E3031: ErrorCode = ErrorCode {
    code: "E3031",
    title: "method receiver has an incompatible type",
    explanation: "\
A user method declares exactly how it takes its receiver. `self: Point` takes
the value, `self: *Point` takes a shared reference, and `self: *mut Point` takes
an exclusive reference. The receiver expression must already have that type, or
be a `Point` place that Seal can borrow automatically for a reference receiver.
\nAn exclusive method also requires a writable place. A shared reference cannot
be passed to an exclusive receiver, and a reference receiver cannot consume a
value. Adjust the receiver or the method signature.",
};

/// A match expression does not cover every value.
pub const E3032: ErrorCode = ErrorCode {
    code: "E3032",
    title: "non-exhaustive match",
    explanation: "\
A match expression must handle every value its scrutinee type can have, because
Seal has no fallback that would panic or leave the result undefined. The
diagnostic lists a value that no arm covers.\n\nAdd an arm for the missing value, or finish with `_ => ...` to handle everything
not written explicitly. Guards do not make an arm exhaustive, because a guard
can fail.\n\nSeal checks usefulness rather than just counting arms: alternatives inside one
arm are considered together, and impossible combinations are ignored. A match
with zero arms is accepted only when the scrutinee type is uninhabited, such as
an empty enum or `never`; an inhabited type reports this error with a witness.\nCoverage uses the instantiated scrutinee type for generic fields, array lengths,
and slice elements. Integer domains use the exact width, including the full
`i128`/`u128` range and the target pointer width, and character domains exclude
the surrogate code points, so witnesses are always valid values of the type.
Nested or-patterns stay structured and have no fixed combination limit.",
};

/// A match arm can never be selected.
pub const E3033: ErrorCode = ErrorCode {
    code: "E3033",
    title: "unreachable match arm",
    explanation: "\
An arm is unreachable when every value it matches is already matched by an
earlier arm. Seal reports the arm instead of compiling code that can never run,
because an unreachable arm usually hides a mistake in the patterns or their
order.\n\nRemove the arm, or move it before the arm that covers it. An arm with a guard
is reachable while the guard can succeed, even when its pattern overlaps an
earlier one; the guard is what can still make it select.\n\n`_` after an exhaustive list of variants is the most common case: the previous
arms already cover every value.",
};

/// A place is assigned while a shared reference to it is live.
pub const E5001: ErrorCode = ErrorCode {
    code: "E5001",
    title: "cannot assign to a borrowed place",
    explanation: "\
A shared reference (`*T`) promises that the place it points to keeps its value
and stays alive for as long as the reference is used. Assigning to that place
while the reference is still live would break that promise, so the borrow
checker rejects it.

A borrow ends at its last use: once the reference and every copy of it are dead,
the place becomes writable again. Move the assignment after the last use, or end
the borrow by overwriting the reference first.",
};

/// A place is moved while a shared reference to it is live.
pub const E5002: ErrorCode = ErrorCode {
    code: "E5002",
    title: "cannot move out of a borrowed place",
    explanation: "\
Moving a value transfers ownership and leaves the place uninitialized. A live
shared reference (`*T`) to that place would then point at storage without a
value, so the borrow checker rejects the move.

Use the reference only after the place is initialized again, or finish using the
reference before moving the value.",
};

/// A local is read before every path initializes it.
pub const E5003: ErrorCode = ErrorCode {
    code: "E5003",
    title: "use of possibly-uninitialized place",
    explanation: "\
The borrow checker tracks initialization over the MIR control-flow graph. A
place is readable only when every path that reaches the read has assigned it a
value. This is the same guarantee the type checker gives at the source level,
re-checked on explicit MIR places after lowering.

Assign the place on every path before the read. A branch that diverges does not
need to initialize it, because it never reaches the read.",
};

/// A reference to function-local storage escapes through the return value.
pub const E5004: ErrorCode = ErrorCode {
    code: "E5004",
    title: "returned reference points to local storage",
    explanation: "\
A local lives only until its function returns, so a reference to it cannot be
handed to the caller. The borrow checker rejects returning `&local`, including a
reference loaded from a local that borrowed another local.

Returning a reference to a parameter is fine: the caller owns the referenced
data and keeps it alive. Borrowing through a reference, as in `&*parameter`,
points outside this frame and is accepted too. The loans the reference itself
carries are checked as well, so `&*identity(&local)` is rejected: the pointee
still belongs to this frame. An `owned_view` whose owner is a local is the same
error: the view carries the local's loan, so returning it would name storage that
dies with the frame. To return derived data, the caller must own the storage or
the value must be copied.",
};

/// A local is read after its value was moved out.
pub const E5005: ErrorCode = ErrorCode {
    code: "E5005",
    title: "use of moved value",
    explanation: "\
Moving a value out of a place leaves the place uninitialized: the new owner is
responsible for it, and the old place must not be read, borrowed, or moved
again. Copy types are duplicated instead of moved and are never affected.

Assign a new value to the place before using it again, or borrow the value
instead of moving it.",
};

/// A partially moved place is borrowed as a whole.
pub const E5006: ErrorCode = ErrorCode {
    code: "E5006",
    title: "cannot borrow a partially moved place",
    explanation: "\
Moving a field out of a struct leaves the remaining storage valid, but the whole
value is no longer intact. A shared reference to the whole place would promise
access to a value that is missing one of its fields.

Borrow only the fields that are still initialized, or reinitialize the moved
field before borrowing the whole place.",
};

/// A place is read while an exclusive reference to it is live.
pub const E5007: ErrorCode = ErrorCode {
    code: "E5007",
    title: "cannot read an exclusively borrowed place",
    explanation: "\
An exclusive reference (`*mut T`) promises that the borrower has sole access to
the pointee for as long as the reference is used (decision D6). Reading the place
directly while that loan is live would observe the value concurrently with the
borrower's writes, so the borrow checker rejects it.

A borrow ends at its last use: read the place after the reference is dead, or
read through the reference itself. The diagnostic labels that last use.",
};

/// Two loans of the same place conflict.
pub const E5008: ErrorCode = ErrorCode {
    code: "E5008",
    title: "conflicting borrow of a borrowed place",
    explanation: "\
Two loans overlap when one borrowed place is a prefix of the other. Shared loans
may overlap, and any number of them may be live at once, but an exclusive loan
(`*mut T`) forbids every other loan of the same place while it is live. Creating
a second exclusive loan, an exclusive loan beside a shared one, or writing or
moving the place while an exclusive loan is live all conflict.

End the live borrow before creating the new one. A borrow ends at its last use,
which the diagnostic labels, so moving the new borrow or access after that point
usually resolves the conflict.",
};

/// An exclusive argument conflicts with a live borrow of its pointee.
pub const E5009: ErrorCode = ErrorCode {
    code: "E5009",
    title: "cannot pass a borrowed place as an exclusive argument",
    explanation: "\
An exclusive argument — a `*mut T`, or an aggregate that carries one — gives the
callee sole access to its pointee for the whole call (decision D6). A live
borrow of that storage promises the caller the opposite, so the borrow checker
rejects the call.

A borrow ends at its last use, which the diagnostic labels. End the borrow
before the call, or pass a shared reference (`*T`) when the callee only reads.",
};

/// Two reference arguments of one call may name the same storage.
pub const E5010: ErrorCode = ErrorCode {
    code: "E5010",
    title: "reference arguments may alias",
    explanation: "\
A reference argument lets the callee access its pointee. When one of the
arguments is exclusive (`*mut T`, or an aggregate that carries one), the callee
may write through it, so it must not be able to reach the same storage through
another argument.

Reference arguments are compared by the storage they may name, not by syntax,
so copies and reborrows of one pointer are caught as well; two shared arguments
may still name the same place. Pass references to distinct places, or use a
shared reference when the callee does not write.",
};

/// A call may read an exclusively borrowed static.
pub const E5011: ErrorCode = ErrorCode {
    code: "E5011",
    title: "call may read an exclusively borrowed static",
    explanation: "\
An exclusive loan of a mutable static promises that no other access can reach
its storage while the loan is live. The called function may read that static,
directly or through another function, because Seal cannot see across the call.

End the exclusive borrow before the call, or pass the value the function needs
instead of letting it reach the global.",
};

/// A reference to a mutable static escapes its function.
pub const E5012: ErrorCode = ErrorCode {
    code: "E5012",
    title: "mutable static reference escapes",
    explanation: "\
A reference to a `static mut` is only valid while the function that created it
can reason about the borrow. Returning it, storing it in a longer-lived place, or
passing it to code that keeps it would let another function use the global after
the borrow checker stopped tracking it.

Use the reference only inside the function, and reborrow the static where it is
needed.",
};

/// A call may write a borrowed static.
pub const E5013: ErrorCode = ErrorCode {
    code: "E5013",
    title: "call may write a borrowed static",
    explanation: "\
The called function may write a mutable static, directly or transitively. A live
loan of that static in the caller would then observe storage changing through a
path the loan did not expect.

End the loan before the call, or restructure the code so the caller does not hold
a reference to the global across it.",
};

/// A field is moved out of a value whose type implements `Drop`.
pub const E5014: ErrorCode = ErrorCode {
    code: "E5014",
    title: "cannot move out of a type that implements `Drop`",
    explanation: "\
A value with a declared destructor is dropped as a whole: its destructor runs,
and then the glue drops the fields that are still there. Moving one field out
would leave the destructor looking at storage that no longer owns a value, and
the field would be dropped twice if the destructor still assumes it is present.

Borrow the field (`&value.field`), move the whole value, or drop it explicitly
with `drop(value)`.",
};

/// An array element is moved out through an index.
pub const E5015: ErrorCode = ErrorCode {
    code: "E5015",
    title: "cannot move an element out of an array",
    explanation: "\
An array owns a fixed sequence of values. Indexing selects one element, and
moving it out would leave a hole the array cannot describe: the array still
exists, but one of its positions holds no value.

Copy the element when its type is `Copy`, borrow it (`&values[i]`), or iterate
over the array by value with `for value in values`, which moves each element in
turn and drops the rest.",
};

/// A field is initialized on a value that needs a destructor.
pub const E5016: ErrorCode = ErrorCode {
    code: "E5016",
    title: "cannot initialize one field of a value that needs `Drop`",
    explanation: "\
A value that needs a destructor must be whole before it is dropped, because its
glue runs the destructor and then visits every field. Writing one field at a
time would produce a value the destructor can observe in a half-built state,
and a path that stops halfway would leave a partially drop-able value behind.

Build the whole value in one expression, such as `point = Point { x, y }`, or
store the fields in separate variables.",
};

/// The result borrows from a region the signature does not name.
pub const E5017: ErrorCode = ErrorCode {
    code: "E5017",
    title: "result borrows from a region the signature does not name",
    explanation: "\
A result with a written region promises that every loan it carries belongs to
the regions the result names. A value that borrows from somewhere else would
outlive what the caller is told to keep alive.\n\nReturn a value from a named region, or name the region the returned value borrows
from in the result type.",
};

/// The result borrows from a different named region.
pub const E5018: ErrorCode = ErrorCode {
    code: "E5018",
    title: "result borrows from a different named region",
    explanation: "\
The function's body returns a value that borrows from a region other than the
one its result type names. The signature and the body disagree, so a caller that
trusts the signature could use an owner the result still borrows from.\n\nReturn a value that borrows from the named region, name the region the body
actually uses, or relate the two with an outlives bound.",
};

/// A call does not satisfy an outlives bound.
pub const E5019: ErrorCode = ErrorCode {
    code: "E5019",
    title: "call does not satisfy an outlives bound",
    explanation: "\
An outlives bound `'longer: 'shorter` promises that the loans passed for the
longer region are also loans of the shorter one. The regions mapped from this
call's arguments do not satisfy that inclusion, so the result could carry a loan
the bound promised it would not.\n\nPass arguments whose regions satisfy the bound, or relax the bound on the
signature.",
};

/// A field is initialized with a different region.
pub const E5020: ErrorCode = ErrorCode {
    code: "E5020",
    title: "field initialized with a different region",
    explanation: "\
An aggregate's region parameters say which owner each field borrows from. The
operand written for a field carries a different region, so the value would
promise one owner while borrowing another.\n\nInitialize the field with a value from the declared region, or change the
aggregate's region parameter.",
};

/// `'static` is promised but a shorter loan is returned.
pub const E5021: ErrorCode = ErrorCode {
    code: "E5021",
    title: "`'static` promised, shorter loan returned",
    explanation: "\
The result type promises program lifetime, and the returned value borrows from
storage that dies with the frame. A caller would keep the value after the owner
is gone.\n\nReturn storage with program lifetime such as a string literal, or name the
shorter region in the result type.",
};

/// A trait method names a different region than its declaration.
///
/// The region parameter of a trait is part of the contract an implementation
/// must keep. An implementation that returns the value at another region
/// promises the caller something the trait never promised.
pub const E5022: ErrorCode = ErrorCode {
    code: "E5022",
    title: "trait method region does not match its declaration",
    explanation: "\
A trait's region parameter says which owner a method's result borrows from, and
an implementation must keep that promise. The implementation writes a different
region for the same position, so a caller that trusts the trait gets a value
with another owner.\n\nWrite the declared region in the implementation, or declare the trait's region
parameter that the method returns.",
};

/// The program has no usable entry point.
pub const E6001: ErrorCode = ErrorCode {
    code: "E6001",
    title: "invalid entry point",
    explanation: "\
A native executable needs an entry point: by default the free function `main`,
or the function a target selects with `entry`. The entry point takes no
parameters, and its return value becomes the process exit status. Three forms
are accepted:

- `()` exits with `0`.
- `i32` exits with the returned integer.
- A type with exactly one implementation of the compiler-provided
  `EntryReturn` protocol calls `into_exit_code(self: Self) -> i32` once, after
  the entry point returns, and exits with its result.

`Result<T, E>` implements `EntryReturn`: `Ok` exits with `0` and `Err` exits
with `1`. Neither payload is printed; the inactive payload is dropped, and a
program that needs a precise status calls `exit` explicitly.

Return `i32` or `()`, return a `Result<T, E>`, or implement `EntryReturn` for a
local type. Object and assembly output do not require an entry point.",
};

/// The requested target cannot be used for code generation.
pub const E6002: ErrorCode = ErrorCode {
    code: "E6002",
    title: "unsupported code generation target",
    explanation: "\
The target triple parsed correctly, but LLVM was built without the backend for
that architecture, or the triple does not name a target LLVM can lower.

Use a target supported by the LLVM installation, or rebuild LLVM with the
required target enabled. Cross-compiling an executable also needs a linker and
sysroot for that target; `sealc build --emit=obj` avoids the linker requirement.",
};

/// Writing or linking an artifact failed.
pub const E6003: ErrorCode = ErrorCode {
    code: "E6003",
    title: "failed to emit artifact",
    explanation: "\
The compiler produced valid machine code but could not write the requested file
or could not run the system linker. The linker error is included with the
diagnostic. Linking an executable also needs the embedded runtime to match the
target architecture and operating system; the bundled runtime is built for the
compiler host. Use `sealc build --runtime-archive <PATH>` to supply a runtime
built for the target, or `sealc build --emit=obj` to link the object separately.

Check that the output directory exists and is writable, that a C toolchain is
installed, and that the target's linker and sysroot are available. Nothing is
left behind: artifacts are written through a temporary file.",
};

/// A reachable static or constant cannot be emitted.
pub const E6004: ErrorCode = ErrorCode {
    code: "E6004",
    title: "cannot emit a global value",
    explanation: "\
Code generation emits every reachable static and constant allocation as an LLVM
global. A value whose layout is malformed, whose relocation targets a missing
symbol, or whose trait object has no vtable cannot be represented in the object
file.

The message names the item and the offending type. This is usually an internal
compiler error, unless the program uses a construct the target cannot represent.",
};

/// A native library or link search path is invalid.
pub const E6005: ErrorCode = ErrorCode {
    code: "E6005",
    title: "invalid link input",
    explanation: "\
            A native library name or a link search path cannot be handed to the linker as
            written. Library names may not be empty, contain whitespace or control
            characters, or contain a path separator; write the directory in `-L <DIR>` and
            the library in `-l <NAME>` instead. Every `-L` must name an existing directory.

            The check runs before any temporary file is written, so an invalid request
            leaves no artifact behind. Object and assembly output never link and therefore
            ignore libraries and search paths.",
};

/// Monomorphization exceeded its recursion depth.
pub const E7001: ErrorCode = ErrorCode {
    code: "E7001",
    title: "monomorphization recursion limit reached",
    explanation: "\
Monomorphization expands a generic function once per distinct set of type
arguments. A function that calls itself with a growing instantiation, such as
`f<T>` calling `f<[T; 1]>`, creates a new instance at every level and would
never finish. Seal stops at a fixed depth and reports the instance chain that
reached it.

Rewrite the recursion so every recursive call uses the same type arguments, or
move the growing part to a non-generic helper. The limit is high enough for any
ordinary program; hitting it usually means generated code.",
};

/// A trait implementation needed during monomorphization does not exist.
pub const E7002: ErrorCode = ErrorCode {
    code: "E7002",
    title: "missing trait implementation during monomorphization",
    explanation: "\
A call through a trait bound keeps the trait method symbolic until
monomorphization selects the implementation for the concrete type arguments. The
selection failed: no implementation of the trait matches the concrete self type
and trait arguments, or the selected implementation requires a bound the
arguments do not satisfy.

Type checking usually reports this at the call site. If it reaches
monomorphization, check that an `impl Trait for Type` exists for every concrete
instantiation the program uses and that its own bounds hold.",
};

/// The entry point declares generic parameters.
pub const E7003: ErrorCode = ErrorCode {
    code: "E7003",
    title: "entry point cannot be generic",
    explanation: "\
`main` is the root of monomorphization: there is no caller to supply its type
arguments. A generic `main` has no concrete instance and no command-line syntax
would choose one.

Remove the type parameters from `main` and let it call generic functions with
concrete arguments.",
};

/// Monomorphization produced too many instances.
pub const E7004: ErrorCode = ErrorCode {
    code: "E7004",
    title: "monomorphization instance limit reached",
    explanation: "\
Each distinct set of type arguments creates one function instance. A program that
instantiates generic functions with very many combinations can exhaust the
collection limit before code generation starts.

Reduce the number of distinct instantiations, for example by using one type
argument per generic function, or split the program so each part uses fewer
combinations. The limit exists so such a program reports an error instead of
consuming unbounded memory.",
};

/// A vtable slot has no concrete method implementation.
pub const E7005: ErrorCode = ErrorCode {
    code: "E7005",
    title: "vtable method has no implementation",
    explanation: "\
Monomorphization builds one vtable for each concrete type and trait reference.
Every method slot must resolve to the concrete method instance selected by the
implementation. A slot with no implementation means the vtable would contain a
missing entry, so code generation cannot produce a safe indirect call.\n\nType checking normally rejects this before monomorphization. If it reaches
this stage, make sure the trait is implemented for the concrete type and that
the trait arguments match the implementation. Report the program if the
implementation exists and the compiler still cannot find it.",
};

/// The vtable collection limit was reached.
pub const E7006: ErrorCode = ErrorCode {
    code: "E7006",
    title: "vtable limit reached",
    explanation: "\
Every distinct concrete type and trait reference pair needs its own vtable. A
program that creates trait objects for very many combinations can exhaust the
vtable collection limit before code generation starts.\n\nReduce the number of concrete type and trait combinations, for example by
grouping implementations behind fewer traits, or split the program so each part
uses fewer trait objects. The limit exists so such a program reports an error
instead of consuming unbounded memory.",
};

/// A constant trait object has no collected vtable.
pub const E7007: ErrorCode = ErrorCode {
    code: "E7007",
    title: "constant trait object has no vtable",
    explanation: "\
A constant that holds a trait object names a concrete implementation and a
trait. Monomorphization collects one vtable for every reachable pair, and code
generation needs that table to initialize the constant.

Implement the trait for the concrete type, or remove the constant that needs the
missing table. The compiler reports this rather than emitting a null vtable.",
};

/// Drop glue collection reached its limit.
pub const E7008: ErrorCode = ErrorCode {
    code: "E7008",
    title: "drop glue limit reached",
    explanation: "\
Dropping a value runs one glue function per concrete type involved, and a type
that contains other droppable types nests their glue. A program with very many
distinct types that need dropping, or with types nested deeper than the glue
builder follows, can exhaust the drop glue limit before code generation starts.

Reduce the number of distinct types that need a destructor, for example by
grouping values behind a single aggregate, or split the program so each part
uses fewer of them. The limit exists so such a program reports an error instead
of consuming unbounded memory.",
};

/// A read of an associated constant has no implementation to evaluate.
pub const E7009: ErrorCode = ErrorCode {
    code: "E7009",
    title: "associated constant read has no implementation",
    explanation: "\
A read of an associated constant produces the value of one implementation's
initializer: the implementation the concrete self type selects, or the trait's
default body when the implementation inherits it. Monomorphization selects that
implementation once the self type is concrete, so nothing else can supply the
value.\n\nWhen no implementation of the trait applies to the self type, the read has no
initializer to evaluate. Implement the trait for that type, or read the constant
through a type that already implements it.",
};

/// A compile plan file is missing, unreadable, or uses an unknown schema.
pub const E8001: ErrorCode = ErrorCode {
    code: "E8001",
    title: "invalid compile plan file",
    explanation: "\
`sealc --plan-file` reads a versioned JSON plan produced by `seal`. A missing\nfile, malformed JSON, or a schema version newer than this compiler understands\nis rejected before any source is loaded.\n\nRegenerate the plan with a matching `seal`, or use `sealc` directly for a\nsingle-file build.",
};

/// A dependency kind is not supported by the current project layer.
pub const E8002: ErrorCode = ErrorCode {
    code: "E8002",
    title: "unsupported dependency",
    explanation: "\
This phase resolves path dependencies inside the project. Registry and git\ndependencies need the registry, feature resolution, and lockfile support that\narrive in the next phase, so they are rejected instead of being silently\nignored.\n\nUse a `path` dependency, or wait for registry resolution.",
};

/// A target declaration is invalid.
pub const E8003: ErrorCode = ErrorCode {
    code: "E8003",
    title: "invalid target",
    explanation: "\
A target must declare a supported kind, a primary source, and an entry function\nwhen its kind produces an executable. Check the `[targets.<name>]` table and the\nsource globs it uses.",
};

/// A source glob matched no files.
pub const E8004: ErrorCode = ErrorCode {
    code: "E8004",
    title: "source glob matched no files",
    explanation: "\
Every source glob must match at least one `.sl` file. A pattern that silently\nmatches nothing would hide a misspelled directory or extension.\n\nFix the pattern or add the missing source file.",
};

/// A manifest is invalid or contradicts another manifest.
pub const E8005: ErrorCode = ErrorCode {
    code: "E8005",
    title: "invalid manifest",
    explanation: "\
`seal.toml` is validated as a whole: names, versions, targets, profiles, path\ndependencies, and globs must be consistent across the project. The diagnostic\npoints at the key that needs to change.",
};

/// The package graph contains a cycle.
pub const E8006: ErrorCode = ErrorCode {
    code: "E8006",
    title: "dependency cycle",
    explanation: "\
Packages are compiled in dependency order. A cycle has no first package, so it\ncannot be ordered. The diagnostic lists the cycle so one edge can be removed or\nthe packages can be merged.",
};

/// Feature resolution failed.
pub const E8007: ErrorCode = ErrorCode {
    code: "E8007",
    title: "feature resolution failed",
    explanation: "\
Features are enabled per dependency edge and must form one consistent\nconfiguration. An unknown feature or a conflicting selection is reported here.",
};

/// The lockfile is invalid or out of date.
pub const E8008: ErrorCode = ErrorCode {
    code: "E8008",
    title: "lockfile error",
    explanation: "\
`seal.lock` records the resolved path packages and their checksums. It is\ndeterministic and versioned; `--locked` refuses to change it.\n\nRun `seal build` without `--locked`, or regenerate the lockfile with `seal` when\nthe manifest changed intentionally.",
};

/// A profile is invalid or unknown.
pub const E8009: ErrorCode = ErrorCode {
    code: "E8009",
    title: "invalid profile",
    explanation: "\
A profile controls optimization, debug information, assertions, LTO, and code\ngeneration units. It must be declared before it is selected, and its values must\nbe inside the supported ranges.",
};

/// A project produced a structurally invalid compile plan.
pub const E8010: ErrorCode = ErrorCode {
    code: "E8010",
    title: "invalid compile plan",
    explanation: "\
A plan names packages in dependency order, exactly one primary package, and one\nprimary source per package. A dependency may only point to an earlier package.\nThe project layer reports this code when its output violates one of those\ninvariants, so the compiler never loads a malformed graph.",
};

/// A dependency source or checksum violates the project boundary.
pub const E8021: ErrorCode = ErrorCode {
    code: "E8021",
    title: "dependency integrity check failed",
    explanation: "\
A path dependency must live inside the project root, and registry bytes must\nmatch the SHA-256 digest recorded by the signed index and the lockfile. Either
check protects the build from a directory or archive the project does not own.\n\nMove the path dependency inside the project, or discard the changed registry\ncache and run the command again without `--offline`.",
};

/// Registry configuration or transport is invalid.
pub const E8020: ErrorCode = ErrorCode {
    code: "E8020",
    title: "registry configuration error",
    explanation: "\
The registry URL, mirror, TLS settings, or transport response is invalid. Seal\naccepts HTTPS and local `file://` registries; plain HTTP requires the explicit\n`allow-insecure` setting used by local test registries.\n\nCheck `[registry]` in the root manifest and the `SEAL_REGISTRY_*` environment\nvariables. Tokens belong in a credential file or an environment variable, never\nin a URL.",
};

/// A sparse index document is invalid.
pub const E8025: ErrorCode = ErrorCode {
    code: "E8025",
    title: "invalid registry index",
    explanation: "\
The sparse index is missing or contains an unsupported format, an invalid\npackage name, a malformed version, an unsafe archive path, or a broken\ndependency declaration. The index is signed metadata, so a malformed document is\nrejected instead of being guessed at.\n\nInspect the package index and the TUF targets metadata, then publish a corrected\nversion.",
};

/// Version resolution found no consistent solution.
pub const E8026: ErrorCode = ErrorCode {
    code: "E8026",
    title: "dependency resolution failed",
    explanation: "\
PubGrub could not choose one version for every registry requirement. The report\nnames the conflicting packages and the requirements that caused the conflict.\nResolution also stops after a bounded number of steps so a hostile index cannot\nconsume unbounded time.\n\nRelax or align the version requirements, or run `seal update --precise` after\nchoosing compatible versions.",
};

/// A registry archive is unsafe or malformed.
pub const E8027: ErrorCode = ErrorCode {
    code: "E8027",
    title: "unsafe package archive",
    explanation: "\
Registry packages are `.tar.zst` archives. Seal rejects absolute paths, `..`\ncomponents, symlinks, hard links, devices, FIFOs, duplicate entries, oversized\nentries, and decompression bombs before any package file is used.\n\nPublish a clean archive that contains `seal.toml` at its root.",
};

/// A lockfile cannot be reconciled with the registry selection.
pub const E8028: ErrorCode = ErrorCode {
    code: "E8028",
    title: "registry lock conflict",
    explanation: "\
The lockfile names a registry package that the current index no longer offers,\nor a lockfile transformation would violate the registry's immutable metadata.\nSeal does not silently replace a locked package with another version.\n\nRun `seal update` with an explicit new requirement, or restore the index entry\nthat the lockfile references.",
};

/// A vendor tree is inconsistent.
pub const E8029: ErrorCode = ErrorCode {
    code: "E8029",
    title: "invalid vendor tree",
    explanation: "\
`vendor/seal-vendor.toml` records every vendored package and a digest of its\ntree. A missing directory, a changed file, or a checksum mismatch means the\noffline build would use bytes the project did not verify.\n\nRun `seal vendor` again while the registry or its cache is available.",
};

/// Audit policy rejected a package.
pub const E8030: ErrorCode = ErrorCode {
    code: "E8030",
    title: "dependency audit failed",
    explanation: "\
`seal audit` checks locked registry packages against advisories, license policy,\nsource policy, yanked versions, checksums, and provenance requirements. A\nfinding is reported with this code and the audit exits unsuccessfully.\n\nUpdate the affected package, change the policy deliberately, or remove the\ndependency.",
};

/// SBOM generation failed.
pub const E8031: ErrorCode = ErrorCode {
    code: "E8031",
    title: "SBOM generation failed",
    explanation: "\
The SBOM is a CycloneDX JSON document derived from the lockfile and plan. Seal\nrejects a package with a non-SHA-256 digest or another value that cannot be\nrepresented in the document.\n\nRegenerate the lockfile and run `seal sbom` again.",
};

/// Registry search or info failed.
pub const E8032: ErrorCode = ErrorCode {
    code: "E8032",
    title: "registry query failed",
    explanation: "\
`seal search` and `seal info` read the signed catalog and package indexes. An\ninvalid catalog, an unknown package, or a malformed response is reported here.\n\nCheck the package name, or refresh the registry metadata.",
};

/// A yanked version was selected.
pub const E8033: ErrorCode = ErrorCode {
    code: "E8033",
    title: "dependency version is yanked",
    explanation: "\
The registry marks this release as yanked. New resolutions do not select yanked\nversions, and an explicit request for one is rejected. An already locked version\nmay continue to build so an existing project does not break unexpectedly.\n\nRun `seal update` to select a supported release.",
};

/// A license violates the audit policy.
pub const E8034: ErrorCode = ErrorCode {
    code: "E8034",
    title: "dependency license is not allowed",
    explanation: "\
The package license is denied, is absent while the policy requires a license, or\nis outside the configured allow-list. Seal treats the policy as a contract and\nnever silently downgrades the finding to a warning.\n\nChange the dependency, or update `[registry.policy]` deliberately.",
};

/// A source violates the audit policy.
pub const E8035: ErrorCode = ErrorCode {
    code: "E8035",
    title: "dependency source is not allowed",
    explanation: "\
The lockfile source does not start with an allowed prefix from\n`[registry.policy] allow-sources`. This prevents a dependency from silently\nmoving from the approved registry to another source.\n\nUpdate the package from the approved registry, or add the source prefix after\nreviewing it.",
};

/// An advisory affects a locked package.
pub const E8036: ErrorCode = ErrorCode {
    code: "E8036",
    title: "dependency advisory applies",
    explanation: "\
The registry advisory feed lists a security advisory whose affected range\nmatches a locked package version. The audit reports the advisory id and\nseverity.\n\nUpdate the package to a fixed version, or record an explicit exception in the\npolicy after assessing the risk.",
};

/// Required provenance is absent.
pub const E8037: ErrorCode = ErrorCode {
    code: "E8037",
    title: "dependency provenance is missing",
    explanation: "\
The policy requires provenance metadata for registry packages, but the signed\nindex entry has none. Provenance binds the published archive to its build\ninputs; without it the audit cannot establish that binding.\n\nUse a registry that publishes provenance, or relax the policy deliberately.",
};

/// A registry response exceeds a size limit.
pub const E8038: ErrorCode = ErrorCode {
    code: "E8038",
    title: "registry response is too large",
    explanation: "\
Seal bounds every registry response: metadata, indexes, advisories, archives,\nand extracted packages all have explicit size limits. A larger response is\nrejected before it can exhaust memory or disk, whether it comes from a broken\nserver or a hostile one.\n\nPublish smaller metadata, or split an oversized package into modules.",
};

/// Registry metadata is internally inconsistent.
pub const E8039: ErrorCode = ErrorCode {
    code: "E8039",
    title: "inconsistent registry metadata",
    explanation: "\
The index, TUF metadata, package manifest, and lockfile must describe the same\npackage name, version, dependencies, and digest. Seal rejects a mismatch rather\nthan combining bytes from two different publications.\n\nRepublish the package and refresh the signed metadata.",
};

/// A path dependency does not exist.
pub const E8022: ErrorCode = ErrorCode {
    code: "E8022",
    title: "missing path dependency",
    explanation: "\
Every path dependency must point at a directory containing a `seal.toml` with a\n`[package]` table. Fix the path or create the manifest.",
};

/// A path dependency version is incompatible.
pub const E8023: ErrorCode = ErrorCode {
    code: "E8023",
    title: "incompatible dependency version",
    explanation: "\
The version requirement on a path dependency must match the package version in\nthat directory. Update the requirement or the dependency manifest.",
};

/// A dependency declaration is ambiguous or malformed.
pub const E8024: ErrorCode = ErrorCode {
    code: "E8024",
    title: "invalid dependency declaration",
    explanation: "\
A dependency needs exactly one source and a unique local alias. Two declarations\nthat resolve to the same name cannot be told apart at the use site.",
};

/// A project file could not be read.
pub const E8011: ErrorCode = ErrorCode {
    code: "E8011",
    title: "project I/O error",
    explanation: "\
The project layer could not read or write a file it needs, such as `seal.toml` or\n`seal.lock`. Check the path, permissions, and that the project root exists.",
};

/// An affected-path report could not be produced.
pub const E8012: ErrorCode = ErrorCode {
    code: "E8012",
    title: "affected-path query failed",
    explanation: "\
`seal affected` maps a Git diff and untracked files to packages and targets.\nThe report is deterministic data, so a failure to serialize it or read the\nrepository means CI cannot trust the selection.\n\nCheck that the project is a Git working tree and that `--since` names a valid\nrevision, then run the command again.",
};

/// A graph query named a node that does not exist.
pub const E8013: ErrorCode = ErrorCode {
    code: "E8013",
    title: "graph focus not found",
    explanation: "\
`seal graph --focus` accepts a node identity or display label from the chosen\ngraph. A focus that names no node cannot produce a meaningful subgraph.\n\nRun the command without `--focus` to list every node, then pass one of those\nidentities or labels.",
};

/// A selection explanation could not be produced.
pub const E8014: ErrorCode = ErrorCode {
    code: "E8014",
    title: "selection explanation failed",
    explanation: "\
`seal why` explains the package, feature, file, or target selected by the\ncompile plan. The query must name a target that belongs to the primary package,\nand its report must serialize as JSON.\n\nRun `seal tree` or `seal metadata` to inspect the available targets, then pass\na valid name.",
};

/// A cache object or action record is missing, corrupt, or unreadable.
pub const E8040: ErrorCode = ErrorCode {
    code: "E8040",
    title: "cache entry is invalid",
    explanation: "\
The local cache stores objects by their blake3 digest and action records by the\ndigest of their inputs. An object whose bytes no longer hash to its name, or a\nrecord whose outputs are missing, cannot be trusted.\n\nA build discards the record and rebuilds the action. Run `seal cache verify` to\nhash every object and report the corrupt paths, or `seal cache prune` to drop\nold entries.",
};

/// A sandboxed command could not see or use a declared input.
pub const E8041: ErrorCode = ErrorCode {
    code: "E8041",
    title: "sandbox policy violation",
    explanation: "\
Generators, native probes, and tasks run in a sandbox that exposes only declared\ninputs, output directories, the host toolchain, and an explicit environment. A\ncommand that reads an undeclared file, needs a missing tool, or starts a process\nwithout the required isolation is reported here.\n\nDeclare the path or environment value in `seal.toml`, or install the tool the\ncommand needs. On a host without bubblewrap, set a policy that allows the\nportable fallback only when the weaker isolation is acceptable.",
};

/// A generator broke its declared output contract.
pub const E8042: ErrorCode = ErrorCode {
    code: "E8042",
    title: "generator output contract violated",
    explanation: "\
A generator declares the exact files it writes. Every declared output must exist\nafter the command succeeds, and no file below a declared output directory may be\nleft undeclared. A declared output may not overwrite a source file.\n\nMake the generator write exactly `outputs`, or update the declaration when the\nnew files are intentional.",
};

/// A native dependency could not be resolved.
pub const E8043: ErrorCode = ErrorCode {
    code: "E8043",
    title: "native dependency not resolved",
    explanation: "\
A `[native.<alias>]` entry resolves either from explicit `libs` and\n`search-paths` or through `pkg-config`. The probe runs in the sandbox and its\nresult is cached; a missing pkg-config package, an unavailable pkg-config, or a\nflag Seal cannot forward is reported here instead of being ignored.\n\nInstall the development package, set `PKG_CONFIG_PATH`, or declare the library\nexplicitly.",
};

/// A sandboxed command exceeded its wall-clock limit.
pub const E8044: ErrorCode = ErrorCode {
    code: "E8044",
    title: "sandbox timeout",
    explanation: "\
A task step may declare `timeout` in seconds. When the limit is reached the\nprocess is killed and the step fails with this code. The timeout exists so a\nhung generator or task cannot block a build forever.\n\nRaise the timeout only when the work is genuinely long, or fix the command that\nnever terminates.",
};

/// An action failed to run or the action graph is invalid.
pub const E8045: ErrorCode = ErrorCode {
    code: "E8045",
    title: "build action failed",
    explanation: "\
The action graph must be acyclic, every dependency must exist, and every action\nmust produce the outputs it promised. A frontend or link failure is reported\nhere after the compiler's own diagnostics.\n\nFix the underlined source error or the linker input; `seal build --timings`\nshows which action failed.",
};

/// A declarative task failed.
pub const E8046: ErrorCode = ErrorCode {
    code: "E8046",
    title: "task failed",
    explanation: "\
`seal task <NAME>` runs the steps of `[tasks.<NAME>]` in order. A failing step\nstops the task unless `--no-fail-fast` is given. Steps are executed as a program\nand argument vector, never through a shell.\n\nRun the failing program directly to see its full output, or adjust the step.",
};

/// Two build outputs claim the same path.
pub const E8047: ErrorCode = ErrorCode {
    code: "E8047",
    title: "build output conflict",
    explanation: "\
Each artifact path and each generated file has exactly one producer. Two actions\nwriting the same path would make the result depend on execution order.\n\nRename one target or one generated output so every path has a single owner.",
};

/// A project target or target specification is unknown or invalid.
pub const E8060: ErrorCode = ErrorCode {
    code: "E8060",
    title: "invalid target specification",
    explanation: "\
A target declaration names a triple or a property the compiler cannot use. Every\n`seal/targets/<triple>.toml` file must name the same triple as its file, use a\nsupported pointer width and byte order, and declare a valid runtime and panic\npolicy.\n\nRun `seal target info <TRIPLE>` to inspect a specification and fix the named\nfield.",
};

/// A toolchain is not installed, verified, or compatible.
pub const E8061: ErrorCode = ErrorCode {
    code: "E8061",
    title: "toolchain verification failed",
    explanation: "\
A toolchain is only installed after its complete tree matches the SHA-256 digest\nin `seal-toolchain.toml`. A mismatch, a symlink, an unsupported checksum, a\nmissing offline bundle, or a pin that names a different compiler version is\nrejected before any file is copied or used.\n\nInstall a verified bundle with `seal toolchain install --from <DIR>`, or remove\nthe pin when the embedded compiler is the intended toolchain.",
};

/// A linker, sysroot, or linker script is missing or unusable.
pub const E8062: ErrorCode = ErrorCode {
    code: "E8062",
    title: "missing cross linker input",
    explanation: "\
A cross or freestanding executable needs a linker and, when declared, a sysroot\nand linker script built for the target. The compiler does not silently fall back\nto the host toolchain, because that would either fail late or produce an object\nfor the wrong target.\n\nDeclare `linker`, `sysroot`, and `linker-script` in the target specification or\nthe target manifest, and make sure each path exists.",
};

/// A `.sealmono` metadata artifact is invalid.
pub const E8070: ErrorCode = ErrorCode {
    code: "E8070",
    title: "invalid frontend metadata",
    explanation: "\
A `.sealmono` artifact is the versioned output of the frontend. Its magic,
format version, header, module count, sizes, and blake3 digests must all match;
a truncated, corrupted, or newer artifact is rejected before LLVM runs.\n\nRebuild the artifact with the same compiler version. `seal cache clean` and a
fresh `seal build` also recreate it.",
};

/// TUF metadata failed verification.
pub const E8080: ErrorCode = ErrorCode {
    code: "E8080",
    title: "TUF verification failed",
    explanation: "\
The registry's root, timestamp, snapshot, or targets metadata failed signature,\nexpiry, length, digest, rollback, or mix-and-match verification. A missing\ntrusted root is also reported here.\n\nPin the correct `root.json`, make sure the system clock is accurate, and refresh\nthe registry metadata. Never disable verification to work around the error.",
};

/// Registry namespace operation failed.
pub const E8081: ErrorCode = ErrorCode {
    code: "E8081",
    title: "registry namespace error",
    explanation: "\
A registry namespace or package ownership rule rejected the operation. Names\nare a shared public resource, so publishing or transferring one requires the\nowner's authorization.\n\nUse the account that owns the namespace, or choose a different name.",
};

/// A registry package cannot be overwritten.
pub const E8082: ErrorCode = ErrorCode {
    code: "E8082",
    title: "published version is immutable",
    explanation: "\
A version that has been published cannot be replaced in place. Consumers and\nlockfiles rely on the version identifying exactly one archive, so a changed\nversion would make the same lockfile resolve to different bytes.\n\nPublish a new version instead.",
};

/// A registry publish operation was rejected.
pub const E8083: ErrorCode = ErrorCode {
    code: "E8083",
    title: "registry publish rejected",
    explanation: "\
The registry rejected a package publication because of permissions, validation,\nquota, or an unsupported metadata field. The response identifies the rejected\ncondition.\n\nFix the package metadata or request the required permission.",
};

/// Registry credentials are missing or rejected.
pub const E8084: ErrorCode = ErrorCode {
    code: "E8084",
    title: "registry credentials unavailable",
    explanation: "\
The registry requires authentication but no usable token was found, or the\nregistry rejected the token. Seal reads `SEAL_REGISTRY_TOKEN`, the variable named\nby `token-env`, or a credentials file that must have mode 0600 on Unix.\n\nSet a scoped token without putting it in `seal.toml`, and make sure the\ncredentials file is not readable by other users.",
};

/// An offline operation needs missing bytes.
pub const E8085: ErrorCode = ErrorCode {
    code: "E8085",
    title: "offline registry data is missing",
    explanation: "\
`--offline`, `--frozen`, or `[registry] offline = true` forbids network access,\nbut a required index, archive, advisory, or TUF document is not present in the\nlocal cache or vendor tree.\n\nRun the command once with network access, or create a complete vendor tree with\n`seal vendor`.",
};

/// A downloaded package disagrees with its index entry.
pub const E8086: ErrorCode = ErrorCode {
    code: "E8086",
    title: "package metadata mismatch",
    explanation: "\
The archive's `seal.toml` does not describe the name, version, dependencies, or\nother metadata claimed by its signed index entry. Seal verifies the archive\ndigest and then cross-checks the manifest so a valid archive cannot smuggle a\ndifferent dependency graph into the build.\n\nRepublish the package with a matching manifest and index entry.",
};

/// Registry provenance verification failed.
pub const E8087: ErrorCode = ErrorCode {
    code: "E8087",
    title: "provenance verification failed",
    explanation: "\
Provenance metadata is malformed, has an unsupported digest, or does not bind\nthe published archive to the expected build inputs. Seal reports the mismatch\ninstead of treating an unverifiable claim as evidence.\n\nRepublish the package with valid provenance, or use a registry that provides it.",
};

/// A registry cache operation failed.
pub const E8088: ErrorCode = ErrorCode {
    code: "E8088",
    title: "registry cache error",
    explanation: "\
The local registry cache could not be read, written, or replaced atomically.\nThis can happen when the disk is full, permissions changed, or another process\nleft a temporary file behind.\n\nCheck free space and permissions, then remove the temporary file or run the\ncommand again.",
};

/// A registry cache entry is corrupt.
pub const E8089: ErrorCode = ErrorCode {
    code: "E8089",
    title: "corrupt registry cache entry",
    explanation: "\
A cached index, metadata document, or package marker no longer matches the\ndigest recorded for it. The cache is an optimization, never a source of trust,\nso a corrupt entry is rejected or discarded.\n\nRun the command again without `--offline` to rebuild the entry.",
};

/// The public API snapshot could not be produced or read.
pub const E8090: ErrorCode = ErrorCode {
    code: "E8090",
    title: "API snapshot unavailable",
    explanation: "\
`seal api`, `seal semver-check`, and `seal publish` read a versioned snapshot of\nthe package's public items. The snapshot is missing, malformed, names an\nunsupported schema, or the package has no library target to describe.\n\nBuild the package successfully first and make sure the snapshot names the\npackage and version being checked.",
};

/// An API compatibility report could not be produced.
pub const E8091: ErrorCode = ErrorCode {
    code: "E8091",
    title: "API compatibility check failed",
    explanation: "\
Seal compares two public API snapshots to classify removals, signature changes,\nand additions as breaking, minor, or patch. The comparison failed because a\nsnapshot is inconsistent, uses a different schema, or names a different package.\n\nRegenerate both snapshots with the same compiler version before comparing them.",
};

/// A breaking API change needs a larger version bump.
pub const E8092: ErrorCode = ErrorCode {
    code: "E8092",
    title: "breaking change without a version bump",
    explanation: "\
The API snapshot removes or changes a public item, but the new version does not\nraise the major component (or the minor component on a `0.x` line). Consumers\nresolve compatible updates by version, so publishing the change would break\nthem without warning.\n\nBump the version according to semantic versioning, or restore the public API.",
};

/// A publication request was malformed or rejected.
pub const E8093: ErrorCode = ErrorCode {
    code: "E8093",
    title: "publication request rejected",
    explanation: "\
`seal publish` or `seal yank` sent a request the registry could not accept. The\npackage name, version, archive, SBOM, provenance, or command arguments are\nmalformed, or the package is not publishable as written.\n\nRead the reported field, fix the package metadata, and retry with a new version\nwhen the previous one was already published.",
};

/// A namespace is not owned by the caller.
pub const E8094: ErrorCode = ErrorCode {
    code: "E8094",
    title: "namespace is not owned",
    explanation: "\
Publishing into a scope requires an owner or a token scoped to that namespace.\nThe caller authenticated successfully but does not control the namespace.\n\nClaim the namespace with `seal owner`, or ask an owner to add the identity.",
};

/// The working tree has uncommitted changes.
pub const E8095: ErrorCode = ErrorCode {
    code: "E8095",
    title: "dirty working tree",
    explanation: "\
`seal publish` records the source tree that produced a version. A dirty Git\nworking tree means the archive may not correspond to any commit, which weakens\nprovenance and reproducibility.\n\nCommit or stash the changes, or pass `--allow-dirty` deliberately.",
};

/// Provenance or an attestation could not be verified.
pub const E8096: ErrorCode = ErrorCode {
    code: "E8096",
    title: "publication provenance is invalid",
    explanation: "\
The DSSE/in-toto provenance envelope, its Ed25519 signature, the SBOM digest, or\nthe API snapshot digest does not match the published archive. The registry and\n`seal audit --require-provenance` reject unverifiable claims.\n\nRepublish with a valid signing key and matching artifacts, or use a package\nwhose provenance verifies.",
};

/// The transparency log could not be verified.
pub const E8097: ErrorCode = ErrorCode {
    code: "E8097",
    title: "transparency log verification failed",
    explanation: "\
The registry's Merkle tree head, its signature, or an inclusion proof does not\nmatch the published entry. A log that cannot prove inclusion is not evidence\nthat a version was published.\n\nRefresh the registry metadata and report the inconsistency to the registry\noperator; never ignore the failure.",
};

/// A registry quota or rate limit was exceeded.
pub const E8098: ErrorCode = ErrorCode {
    code: "E8098",
    title: "registry quota exceeded",
    explanation: "\
The registry limits publication size, versions per package, or requests per\nclient. The request was rejected without changing stored state.\n\nWait for the rate-limit window, remove unneeded versions, or ask the operator\nfor a larger quota.",
};

/// The registry server failed or its state is corrupt.
pub const E8099: ErrorCode = ErrorCode {
    code: "E8099",
    title: "registry server error",
    explanation: "\
The registry server could not complete the request because its persisted state,\nsigning keys, content-addressed store, or HTTP layer failed. The server never\nexecutes package code.\n\nInspect the server log and storage permissions, then retry or restore the\nregistry from a verified backup.",
};

/// No test or benchmark target matches the selection.
pub const E8100: ErrorCode = ErrorCode {
    code: "E8100",
    title: "no test target matches the selection",
    explanation: "\
`seal test` builds the test targets of the selected packages. A package with
neither a `kind = \"test\"` target nor test functions in its library has nothing
to run.\n\nDeclare a test target, add `test func` items to the library, or select a
different package. A binary package has no library to reuse, so `@test`
functions in `src/main.sl` do not form a target: move them to `tests/*.sl` or
declare a `kind = \"test\"` target over that source.",
};

/// The test harness executable could not be run.
pub const E8101: ErrorCode = ErrorCode {
    code: "E8101",
    title: "test harness could not be executed",
    explanation: "\
The compiled test executable could not be started, or its `--list` output could
not be read. The runner reports the operating-system error.\n\nCheck that the target executable exists and is executable, and that the target
is a host target.",
};

/// A test-runner option is invalid.
pub const E8102: ErrorCode = ErrorCode {
    code: "E8102",
    title: "invalid test runner option",
    explanation: "\
The runner rejects a filter, partition, retry, timeout, or stress value that
cannot describe a valid run. For example a partition must be `N/M` with
`0 <= N < M`, and a timeout must be positive.\n\nCorrect the option and retry. No tests were run.",
};

/// `assert` was used outside a test or benchmark build.
pub const E8105: ErrorCode = ErrorCode {
    code: "E8105",
    title: "assertion outside a test build",
    explanation: "\
The `assert`, `assert_eq`, and `assert_ne` intrinsics exist only when
`cfg(test)` or `cfg(bench)` is active, because a normal program has no test
runner to report the failure. Each is compiled as a panic with the call site.\n\nEnable the configuration with a test target, or write an ordinary `if` for a
runtime check in a normal build.",
};

/// An assertion message is not a string literal.
pub const E8106: ErrorCode = ErrorCode {
    code: "E8106",
    title: "assertion message must be a string literal",
    explanation: "\
The optional message argument to `assert`, `assert_eq`, or `assert_ne` is
embedded in the generated program as the panic message. Formatting or evaluating
a value there would require runtime allocation and a formatting subsystem, so
only a string literal is accepted.\n\nWrite the message directly, as in `assert(ok, \"value is valid\")` or
`assert_eq(left, right, \"values differ\")`.",
};

/// A test or benchmark entry point has an invalid signature.
pub const E8107: ErrorCode = ErrorCode {
    code: "E8107",
    title: "invalid test or benchmark function",
    explanation: "\
A `@test` or `@bench` function, including the legacy `test func` and `bench
func` spellings, is called directly by the generated harness. It must be a free
function with no generic parameters, no parameters, and a unit return type.\n\nMove the setup into the function body and remove parameters, generics, and the
return value.",
};

/// Test results could not be written.
pub const E8108: ErrorCode = ErrorCode {
    code: "E8108",
    title: "cannot write test results",
    explanation: "\
The runner completed but could not write the requested JUnit XML or JSON report.
The destination directory may be missing or read-only.\n\nCreate the directory or choose another output path. The test results themselves
remain valid and are also printed to the terminal.",
};

/// The watcher could not start or observe the project.
pub const E8109: ErrorCode = ErrorCode {
    code: "E8109",
    title: "watch could not observe the project",
    explanation: "\
`seal watch` scans the project sources for changes. It failed to read a source
directory or to prepare the build.\n\nCheck the project path and permissions, then restart the watcher.",
};

/// The resolved configuration is invalid.
pub const E8110: ErrorCode = ErrorCode {
    code: "E8110",
    title: "invalid project configuration",
    explanation: "\
`seal config` resolves values from the command line, environment, project
manifest, user configuration, and defaults. A value in one of those layers is
not valid for its key.\n\nRun `seal config --list` to see each origin, and correct the layer named in the
diagnostic.",
};

/// Shell completions or a manual page could not be generated.
pub const E8111: ErrorCode = ErrorCode {
    code: "E8111",
    title: "cannot generate completions or manual pages",
    explanation: "\
`seal completions` and `seal man` render the command tree into shell scripts or
troff. The requested shell is unknown, or the output path could not be written.\n\nUse `bash`, `zsh`, `fish`, or `pwsh`, and check the output directory.",
};

/// A lint name passed to `seal lint` is unknown.
pub const E8112: ErrorCode = ErrorCode {
    code: "E8112",
    title: "unknown lint name",
    explanation: "\
`seal lint --deny` accepts stable lint names from the compiler, or the group
name `warnings`. An unknown name is rejected rather than silently ignored,
because a typo would otherwise disable the policy the user intended.\n\nRun `seal lint --help` to list the supported names.",
};

/// The remote endpoint configuration is invalid.
pub const E8120: ErrorCode = ErrorCode {
    code: "E8120",
    title: "invalid remote configuration",
    explanation: "\
The remote endpoint URL, instance name, certificate, timeout, retry limit, or
token is invalid. Remote settings come from command-line flags, `SEAL_REMOTE_*`
environment variables, and the user configuration; the token is read only from
`SEAL_REMOTE_TOKEN` so it never appears in process listings.\n\nRun `seal config --list` to see the effective values and their origins.",
};

/// The remote endpoint could not be reached.
pub const E8121: ErrorCode = ErrorCode {
    code: "E8121",
    title: "remote transport failed",
    explanation: "\
The remote cache or execution service refused a connection, closed the stream,
or returned an invalid gRPC response. Without `--require-remote` the build
reports a warning and continues with the local cache and local execution.\n\nCheck the endpoint URL, network path, and TLS settings, then retry.",
};

/// A remote digest did not match its bytes.
pub const E8122: ErrorCode = ErrorCode {
    code: "E8122",
    title: "remote digest mismatch",
    explanation: "\
Every blob and action record is identified by its content digest. The remote
endpoint returned bytes that do not hash to the requested digest, so the result
is rejected instead of being written to the local CAS.\n\nThis indicates a corrupt server, proxy, or storage backend. Do not disable the
check; repair the endpoint.",
};

/// The remote endpoint rejected the credentials.
pub const E8123: ErrorCode = ErrorCode {
    code: "E8123",
    title: "remote authentication failed",
    explanation: "\
The remote service requires a bearer token and rejected the request. Set
`SEAL_REMOTE_TOKEN` to a valid token; the value is sent only in the
`authorization` header and is redacted from diagnostics.\n\nWithout `--require-remote`, authentication failures degrade to local builds.",
};

/// A remote action or cache record is missing an output.
pub const E8124: ErrorCode = ErrorCode {
    code: "E8124",
    title: "remote output missing",
    explanation: "\
An action declared an output that the remote worker or cache record did not
produce. Declared outputs must exist, be regular files, and stay inside the
working directory. The result is rejected because continuing would feed an
incomplete artifact to the next action.\n\nInspect the remote worker logs and the action's output list.",
};

/// A remote action failed.
pub const E8125: ErrorCode = ErrorCode {
    code: "E8125",
    title: "remote action failed",
    explanation: "\
The remote worker ran the action and it exited with a nonzero status. The
diagnostic includes the remote stderr, with the bearer token redacted. Remote
execution does not mask compiler or code generation failures with a local
retry.\n\nFix the action's input or command, or disable remote execution for it.",
};

/// The remote endpoint does not support a required capability.
pub const E8126: ErrorCode = ErrorCode {
    code: "E8126",
    title: "remote capability unavailable",
    explanation: "\
The endpoint does not advertise the CAS, ActionCache, Execution, or ByteStream
capability needed by the requested operation. Remote execution also requires
`--remote-execution` and an endpoint whose capabilities allow it.\n\nUse a REAPI v2 endpoint that implements the requested service.",
};

/// The remote cache rejected an update.
pub const E8127: ErrorCode = ErrorCode {
    code: "E8127",
    title: "remote cache update failed",
    explanation: "\
The local action succeeded but the remote cache refused the action result or
one of its blobs. Without `--require-remote` the artifact is kept locally and
the build continues; with it, the build fails.\n\nCheck endpoint quotas, permissions, and storage health.",
};

/// Offline mode and a remote endpoint were both requested.
pub const E8128: ErrorCode = ErrorCode {
    code: "E8128",
    title: "remote access conflicts with offline mode",
    explanation: "\
`--offline` forbids network access, while a remote endpoint was configured by a
flag, environment variable, or user configuration. Remove one of the two.\n\nOffline builds always use the local cache and local execution.",
};

/// A strict remote mode was requested without an endpoint.
pub const E8129: ErrorCode = ErrorCode {
    code: "E8129",
    title: "remote endpoint required",
    explanation: "\
`--remote-execution` and `--require-remote` make the remote endpoint part of the
build contract, but no endpoint was configured. Set `--remote` or
`SEAL_REMOTE_URL`.\n\nThe build refuses to silently fall back to local execution in strict mode.",
};

/// The remote endpoint violated the REAPI protocol.
pub const E8130: ErrorCode = ErrorCode {
    code: "E8130",
    title: "remote protocol error",
    explanation: "\
The remote endpoint returned a malformed REAPI message, an unexpected operation
state, or an internal server error. The client rejects the response rather than
interpreting partial data.\n\nCheck the server version and the `remote_execution.proto` compatibility.",
};

/// A remote request exceeded its deadline.
pub const E8131: ErrorCode = ErrorCode {
    code: "E8131",
    title: "remote request timed out",
    explanation: "\
A remote request exceeded `--remote-timeout` or the worker's execution
deadline. Without `--require-remote` the action is retried locally; with it, the
build fails.\n\nIncrease the timeout for large actions or investigate the endpoint latency.",
};

/// The remote worker could not run an action in its sandbox.
pub const E8132: ErrorCode = ErrorCode {
    code: "E8132",
    title: "remote sandbox failed",
    explanation: "\
The worker could not create an isolated working directory, materialize the
input tree, launch the sandbox, or collect outputs. The server rejects the
action instead of running it unsandboxed.\n\nCheck the worker's sandbox backend and filesystem permissions.",
};

/// The standard library could not be located.
pub const E8133: ErrorCode = ErrorCode {
    code: "E8133",
    title: "standard library not found",
    explanation: "\
The compiler could not find a directory containing `stdlib.toml`. It looks at
`SEAL_STDLIB`, then `<prefix>/lib/seal/stdlib/<language>` and
`<prefix>/share/seal/stdlib/<language>`, then a development fallback.\n\nSet `SEAL_STDLIB` to the directory that contains `stdlib.toml`, or install the
standard library next to the compiler binaries.",
};

/// The standard library targets another language version.
pub const E8134: ErrorCode = ErrorCode {
    code: "E8134",
    title: "standard-library language mismatch",
    explanation: "\
The descriptor's `language` is not the language version this compiler
implements. A standard library compiled for another language version may use
syntax or semantics the compiler does not accept.\n\nInstall the standard library released for this compiler.",
};

/// The standard-library descriptor or digest is invalid.
pub const E8135: ErrorCode = ErrorCode {
    code: "E8135",
    title: "invalid standard-library descriptor or digest",
    explanation: "\
`stdlib.toml` has an unknown field, a missing field, an invalid package name,
an invalid prelude path, an unsupported format, or a digest that does not match
the descriptor, package manifests, and source files. A misspelled key is an
error instead of silently ignored, and an edited tree no longer matches its
recorded digest.\n\nFix the descriptor, or rebuild the standard library and update its digest.",
};

/// A user package uses a reserved standard-library name.
pub const E8136: ErrorCode = ErrorCode {
    code: "E8136",
    title: "reserved standard-library name",
    explanation: "\
The names `core` and `std` are injected into every package that selects a
standard-library mode. A user package cannot be called `core` or `std`, and a
dependency alias cannot use either name.\n\nRename the package or the dependency alias.",
};

/// The standard-library package list or dependency graph is invalid.
pub const E8137: ErrorCode = ErrorCode {
    code: "E8137",
    title: "invalid standard-library dependency graph",
    explanation: "\
The descriptor lists a package twice, a standard-library package depends on a
package the descriptor does not list, uses an unsupported dependency option,
points at the wrong directory, or forms a cycle.\n\nDeclare only internal path dependencies between listed packages and remove the
cycle.",
};

/// A package selects a standard-library mode its target cannot use.
pub const E8138: ErrorCode = ErrorCode {
    code: "E8138",
    title: "standard-library mode conflicts with the target",
    explanation: "\
A target with `runtime = \"none\"` cannot use `stdlib = \"std\"`, because the
hosted library assumes an operating system and a runtime. The default for such
a target is `core`.\n\nSelect `stdlib = \"core\"`, select `stdlib = \"none\"`, or use a hosted target.",
};

/// A standard-library package, source, or path is invalid.
pub const E8139: ErrorCode = ErrorCode {
    code: "E8139",
    title: "invalid standard-library package",
    explanation: "\
A standard-library package directory, manifest, source file, or symlink is
missing, is not a regular file, escapes the standard-library root, or does not
match its package name.\n\nThe standard library is trusted content: every path must stay inside its root
and every source must be a regular file.",
};

/// `seal stdlib verify` found a mismatch.
pub const E8140: ErrorCode = ErrorCode {
    code: "E8140",
    title: "standard-library verification failed",
    explanation: "\
`seal stdlib verify` recomputed the digest of the installed standard library and
it does not match the descriptor. A source file was edited, removed, or added
after installation.\n\nReinstall the standard library or restore the matching tree.",
};

/// A compile plan and the local standard library disagree.
pub const E8141: ErrorCode = ErrorCode {
    code: "E8141",
    title: "compile plan and standard library mismatch",
    explanation: "\
The plan records the standard-library language, version, and digest it was
built against, and the installed standard library has a different identity. The
plan also fails this code when its own standard-library fields contradict each
other: a package selects a mode without an identity, a prelude names both
sources, or a prelude names a library the package did not select.\n\nUse the standard library the plan was built with, rebuild the plan, or set
`SEAL_STDLIB` to a matching installation.",
};

/// Two builds of the same project produced different bytes.
pub const E8104: ErrorCode = ErrorCode {
    code: "E8104",
    title: "reproducibility check failed",
    explanation: "\
`seal verify-repro` copies a self-contained project into two temporary
directories, builds both, and compares every file below `seal/target`. A
difference means a path, timestamp, hash-map order, or host value leaked into an
artifact.\n\nRun with `--keep` to inspect the two trees and compare the reported
artifact with `cmp`.",
};

/// More than one runnable target matches a command.
pub const E8103: ErrorCode = ErrorCode {
    code: "E8103",
    title: "ambiguous runnable target",
    explanation: "\
`seal run` needs exactly one executable target. A package with several binaries,\nexamples, or generators is ambiguous. Select one with `--bin`, `--example`, or\nname the target explicitly.",
};

/// The internal compiler error code.
pub const E9001: ErrorCode = ErrorCode {
    code: "E9001",
    title: "internal compiler error",
    explanation: "\
The compiler hit an internal invariant that should never fail. This is a bug in
Seal, not in your program. The report includes the message and, when enabled with
`SEAL_BACKTRACE=1`, a backtrace.

Please report the program that triggered the error together with the compiler
version and the backtrace.",
};

/// Too many errors were emitted.
pub const E9002: ErrorCode = ErrorCode {
    code: "E9002",
    title: "too many errors emitted",
    explanation: "\
The compiler stops after a fixed number of errors to keep the output usable. Later
errors are often consequences of the first ones, so fixing the reported errors
usually makes the rest disappear.

Fix the errors above and rebuild. The limit can be raised with `--max-errors`.",
};

/// A `for` loop pattern does not match every element.
pub const E3034: ErrorCode = ErrorCode {
    code: "E3034",
    title: "refutable pattern in for loop",
    explanation: "\
A for loop runs its body only when the iteration value matches the pattern. A
pattern that does not match every value of the element type would silently skip
iterations, so it is rejected.\n\nWrite an irrefutable pattern, such as a binding, `_`, or a destructuring pattern
whose fields are all irrefutable.",
};

/// A `for` loop source has no iteration protocol.
pub const E3035: ErrorCode = ErrorCode {
    code: "E3035",
    title: "value is not iterable",
    explanation: "\
A for loop iterates an integer range, an array by value, or a reference to an
array or slice. A custom source may instead implement `IntoIterator`, whose
`IntoIter` associated type must implement `Iterator<Item = Self::Item>`; a
source that implements `Iterator` directly uses the fallback. `IntoIterator`
takes precedence when both are available. Other values have no elements to
visit, so the loop cannot run.\n\nIterate an integer range such as `0..len(values)`, an array, `&array`, or a
slice reference. For a custom type, implement `IntoIterator` and `Iterator`, or
implement `Iterator` on the source itself. `Item` and `IntoIter` choose the
element and cursor types, and duplicate implementations are reported separately.",
};

/// A tuple element index is outside the tuple.
pub const E3036: ErrorCode = ErrorCode {
    code: "E3036",
    title: "tuple index out of bounds",
    explanation: "\
Tuple elements are numbered from zero, in the order they appear in the tuple
type. Accessing an element that the tuple does not have is rejected, because
the resulting type would not exist.\n\nCheck the tuple's arity and use an index below it. For example, `(a, b)` has
fields `0` and `1`, not `2`.",
};

/// A tuple pattern has the wrong number of element patterns.
pub const E3037: ErrorCode = ErrorCode {
    code: "E3037",
    title: "tuple pattern has the wrong arity",
    explanation: "\
A tuple pattern must describe every element of the tuple exactly once. Unlike a
struct pattern, a tuple has no field names and no `..` shorthand: omitting an
element would leave its value unaccounted for.\n\nWrite one pattern per tuple element, using `_` for elements the arm ignores.",
};

/// A generic argument could not be inferred.
pub const E3038: ErrorCode = ErrorCode {
    code: "E3038",
    title: "cannot infer a generic type argument",
    explanation: "\
A generic parameter has no value and nothing in the call determines it. Seal
does not guess defaults for type parameters, because guessing would make the
meaning of a program depend on an implementation detail.\n\nAnnotate the binding, pass the type argument explicitly, or pass an argument
whose type determines the parameter.",
};

/// A trait bound is not satisfied.
pub const E3039: ErrorCode = ErrorCode {
    code: "E3039",
    title: "trait bound is not satisfied",
    explanation: "\
A generic argument must implement every bound declared by its parameter. The
solver looked at explicit impls and at the bounds visible on type parameters,
and found no implementation for this argument.\n\nImplement the trait for the argument, or pass a different type.",
};

/// A trait goal has more than one candidate.
pub const E3040: ErrorCode = ErrorCode {
    code: "E3040",
    title: "ambiguous trait bound or method",
    explanation: "\
More than one bound or implementation can satisfy this request, so the compiler
cannot choose without guessing. Coherence should reject most overlapping impls
before they reach this point.\n\nRemove one candidate, or make the request more specific.",
};

/// An operation needs a capability a type parameter does not declare.
pub const E3041: ErrorCode = ErrorCode {
    code: "E3041",
    title: "operation is not available for a type parameter",
    explanation: "\
A type parameter is opaque inside a generic body: it is only known to implement
the bounds written on it. Arithmetic, comparison, field access, and indexing
need a concrete representation, so they cannot be applied to an unconstrained
`T`.\n\nUse an operation provided by a bound, or make the function concrete.",
};

/// Trait proof search exceeded its recursion limit.
pub const E3042: ErrorCode = ErrorCode {
    code: "E3042",
    title: "trait proof recursion limit exceeded",
    explanation: "\
Conditional implementations may depend on other bounds. The solver follows
those dependencies with a depth limit and an active-goal stack, so a cycle is
reported instead of overflowing the compiler stack.\n\nBreak the cycle between the conditional implementations.",
};

/// An argument does not satisfy a `Copy` bound.
pub const E3043: ErrorCode = ErrorCode {
    code: "E3043",
    title: "type argument does not satisfy `Copy`",
    explanation: "\
A parameter declared with `T: Copy` accepts only types that can be duplicated
bitwise. A user-defined aggregate is `Copy` only with an explicit `impl Copy`
covering the declaration and every field of every variant.\n\nPass a scalar,
reference, array, tuple, or a `Copy` aggregate.",
};

/// A generic method call has the wrong number of type arguments.
pub const E3044: ErrorCode = ErrorCode {
    code: "E3044",
    title: "wrong number of method type arguments",
    explanation: "\
A method declares its own type parameters after the parameters of its impl.
Explicit `.method::<...>()` arguments must match exactly the method's own
parameters.\n\nSupply one type argument per method parameter, or omit the list.",
};

/// No unique inherent impl matches a method receiver or type arguments.
pub const E3045: ErrorCode = ErrorCode {
    code: "E3045",
    title: "no unique inherent implementation",
    explanation: "\
Selecting an inherent method requires exactly one impl whose self type matches
the receiver or the type arguments written on the aggregate. Two overlapping
impl blocks, or type arguments that match no impl of the aggregate, leave the
call without a unique target.\n\nRemove one of the overlapping methods, or use type arguments that match the
impl self type.",
};

/// A trait-object coercion has no unique implementation.
pub const E3046: ErrorCode = ErrorCode {
    code: "E3046",
    title: "no unique implementation for trait object",
    explanation: "\
Coercing `*S` to `*dyn Trait`, `*mut S` to `*mut dyn Trait`, or a custom DST
pointer to one whose tail is a trait object needs exactly one implementation of
the target trait for the concrete value, with the exact trait arguments written
in the `dyn` type. The coercion cannot choose between several candidates, and it
cannot invent an implementation that does not exist.\n\nImplement the trait for the concrete type, correct the trait arguments, or
remove the conflicting implementation. If the value should keep static
dispatch, use the concrete pointer type instead of a trait object.",
};

/// A pointer unsizing coercion is not valid.
pub const E3047: ErrorCode = ErrorCode {
    code: "E3047",
    title: "invalid pointer unsizing coercion",
    explanation: "\
A pointer conversion may change only the metadata word, never the data address
or the layout of the pointed-to value. A trait object can only be formed from a
pointer to a sized concrete value, with the same reference kind. A custom DST
pointer can only be formed from a pointer to the same struct definition with
identical prefix fields and a tail that reaches the requested unsized tail
through one array-to-slice or concrete-to-trait-object step.
The reference kind is preserved in both conversions: a mutable pointer does not
silently become a shared pointer, and a shared pointer cannot become mutable.
Nested coercions such as `*[S]` to `*[dyn Trait]` are also rejected because they
would change the element layout, not just the pointer metadata.\n\nUse a pointer with the same mutability, keep the same struct and prefix fields,
make the source pointee sized, or reborrow explicitly with `&*pointer` when a
shared trait object is required. Trait-object
upcasting from one trait to a supertrait is not a coercion in this language.",
};

/// An explicit cast is not a numeric conversion.
pub const E3048: ErrorCode = ErrorCode {
    code: "E3048",
    title: "invalid cast",
    explanation: "\
The `as` operator converts between primitive numeric types only: any integer
to any other integer, an integer to `f32` or `f64`, a floating-point value to
an integer, and `f32` to `f64` or back. Every other pair is rejected, including
`bool`, `char`, `str`, references, slices, arrays, tuples, structs, enums,
trait objects, and the never type.\n\nNumeric casts may lose information. Integers narrow by truncating the high bits
and widen by sign- or zero-extending; integer-to-float conversion rounds to
nearest, ties to even; float-to-int conversion truncates toward zero, maps NaN
to zero, and saturates at the destination bounds.\n\nUse the named conversions `bool.to_i32()` and `char.to_u32()` for those scalar
types. Converting an enum to its discriminant, reinterpreting aggregates, and
pointer casts are separate features, and fallible conversions belong in a
checked API rather than in `as`.",
};

/// A cast involves a type parameter.
pub const E3049: ErrorCode = ErrorCode {
    code: "E3049",
    title: "cast of a type parameter",
    explanation: "\
An explicit cast must select a concrete numeric conversion when it is checked.
Seal has no numeric-bound trait, so the compiler cannot decide which integer or
floating-point conversion a type parameter `T` performs, and monomorphization
cannot postpone that choice: the cast kind is recorded before instantiation.\n\nMake the cast concrete, for example by casting a value whose type is known,
or perform the conversion inside the impl that supplies the concrete type.",
};

/// A `for` source matches more than one `IntoIterator` implementation.
pub const E3050: ErrorCode = ErrorCode {
    code: "E3050",
    title: "ambiguous IntoIterator protocol",
    explanation: "\
A `for` source resolves through the `IntoIterator` protocol before falling back
to a direct `Iterator` implementation. If more than one reachable
`IntoIterator` candidate remains after reference-layer selection, the loop
cannot choose `Item` or `IntoIter`, and the compiler does not guess from
declaration order. Exact duplicate implementations for one self type are
already rejected by coherence as `E2021`.\n\nUse a source type with exactly one implementation, add a more specific type, or
wrap the source in a newtype with one iteration behavior.",
};

/// An iterator type does not implement `Iterator<T>`.
pub const E3051: ErrorCode = ErrorCode {
    code: "E3051",
    title: "iterator protocol is not implemented",
    explanation: "\
`IntoIterator::iter` returns the associated `IntoIter` type, and the loop then
requires `IntoIter: Iterator<Item = Self::Item>`. The declaration carries that
bound, so an implementation that chooses a non-iterator type normally reports
`E3128` at its definition. If the loop still cannot prove the bound, the
compiler cannot call `has_next` or `next` and reports this error at the loop.\n\nImplement `Iterator` for the `IntoIter` type with the declared item type, or
change the `IntoIter` definition to a type that already implements it.",
};

/// An iterator type matches more than one `Iterator` implementation.
pub const E3052: ErrorCode = ErrorCode {
    code: "E3052",
    title: "ambiguous Iterator protocol",
    explanation: "\
A custom loop or a direct-`Iterator` source needs exactly one reachable
`Iterator` candidate for the iterator type. Several candidates would make the
loop binding and every `next` call ambiguous, so the compiler does not choose one
by declaration order. Exact duplicate implementations for one self type
are already rejected by coherence as `E2021`.\n\nUse a type with one `Iterator` implementation, a newtype, or an explicit
conversion that selects the intended item type.",
};

/// An index expression matches more than one protocol implementation.
pub const E3053: ErrorCode = ErrorCode {
    code: "E3053",
    title: "ambiguous indexing protocol",
    explanation: "\
Custom indexing resolves through the `Index` protocol for reads and `IndexMut`
for writes. A type may implement a protocol for several index types, and the
index expression chooses one by its own type. When the expression cannot choose
exactly one implementation, the compiler does not guess: silently preferring the
first candidate would make the program depend on declaration order.\n\nMake the index expression's type select one implementation, add a more specific
implementation, or wrap the base type in a newtype with a single indexing
behavior.",
};

/// A write indexes a value that does not implement `IndexMut`.
pub const E3054: ErrorCode = ErrorCode {
    code: "E3054",
    title: "indexing is not mutable",
    explanation: "\
Writes and exclusive borrows of an indexed value resolve through the `IndexMut`
protocol, which returns an exclusive reference to the selected element. `IndexMut`
extends `Index`, so an implementation must supply both: `Index` fixes `Output`
and returns a shared reference, while `IndexMut` returns an exclusive reference
to the same `Output`. `Index` alone does not grant write access.\n\nImplement `IndexMut` together with its `Index` supertrait, or use the indexed
value only in read positions.",
};

/// A protocol type argument cannot be inferred.
pub const E3055: ErrorCode = ErrorCode {
    code: "E3055",
    title: "cannot infer a protocol type argument",
    explanation: "\
An indexing or iteration protocol names a type that the surrounding expression
must determine. The index expression supplies the key type; for `Index` the
implementation's `Output` then fixes the element type, while for iteration the
implementation or expected type supplies the item. When an index key or
iteration type remains unresolved, the compiler cannot choose a concrete
implementation or generate a well-typed call. An unresolved `Index::Output` is
reported as `E3129` instead.\n\nAnnotate the index expression or the resulting value, use an implementation that
fixes the type, or pass a concrete type where the protocol is used.",
};

/// A static's type is not `Sized`.
pub const E3056: ErrorCode = ErrorCode {
    code: "E3056",
    title: "static type is not sized",
    explanation: "\
Every static owns one allocation whose size must be known when the program is
built. `str`, `[T]`, and bare trait objects are unsized, so they cannot be the
type of a static.

Store the value behind a reference (`*str`, `*[T]`, `*dyn Trait`) or use a sized
aggregate that contains the data.",
};

/// A const's type is not `Sized`.
pub const E3057: ErrorCode = ErrorCode {
    code: "E3057",
    title: "const type is not sized",
    explanation: "\
A `const` is inlined wherever it is used, so its type must have a fixed size.
Unsized types have no value to copy: `str`, `[T]`, and bare trait objects exist
only behind a reference.

Use a sized type, or declare the value as a reference such as `*str`.",
};

/// A non-`Copy` value would be moved out of a static.
pub const E3058: ErrorCode = ErrorCode {
    code: "E3058",
    title: "cannot move out of a static",
    explanation: "\
A static is one allocation shared by the whole program, so reading a non-`Copy`
value out of it would move storage that other code can still reach. The compiler
rejects the move instead of duplicating or invalidating the global.

Read a `Copy` field, borrow the static (`*T` or `*mut T`), or copy the value
into a local before using it.",
};

/// An immutable static is assigned.
pub const E3059: ErrorCode = ErrorCode {
    code: "E3059",
    title: "cannot assign to an immutable static",
    explanation: "\
Only `static mut` is writable. A plain `static` is initialized before the
program starts and never changes afterwards, so an assignment, a compound
assignment, or an exclusive borrow of it is rejected.

Declare the storage with `static mut` and perform the access inside `unsafe`, or
keep the value immutable and compute a new local value instead.",
};

/// A const or static mentions a generic parameter.
pub const E3060: ErrorCode = ErrorCode {
    code: "E3060",
    title: "const or static item mentions a generic parameter",
    explanation: "\
A `const` or `static` has exactly one value for the whole program, so its type
and initializer cannot depend on a type parameter that varies per call or per
instantiation. A declaration inside a generic function has the same rule: the
storage is shared by every instantiation.

Use a concrete type, move the value into a local, or compute it through a
generic `const func` whose result is materialized per call.",
};

/// A const function mentions a mutable raw pointer.
pub const E3062: ErrorCode = ErrorCode {
    code: "E3062",
    title: "const function mentions a mutable raw pointer",
    explanation: "\
Compile-time evaluation has no mutable memory to hand out, so a `const func`
cannot declare, accept, return, or construct a `*mut T` value, directly or
through an aggregate it names.

Use a shared reference (`*T`) for data the function only reads, or move the
pointer manipulation into an ordinary function that runs only at runtime.",
};

/// A mutable static place is accessed outside `unsafe`.
pub const E3063: ErrorCode = ErrorCode {
    code: "E3063",
    title: "mutable static access requires unsafe",
    explanation: "\
Reading, writing, borrowing, or projecting a `static mut` place is only allowed
inside an `unsafe { ... }` block. Mutable global storage can be reached from
anywhere, so the marker records that the programmer, not the compiler, is
responsible for the parts of aliasing that a single function cannot see.

Wrap the access in `unsafe { ... }`, or use an immutable `static` when the value
does not need to change.",
};

/// `Drop` is used as a trait bound or supertrait.
pub const E3064: ErrorCode = ErrorCode {
    code: "E3064",
    title: "Drop cannot be used as a trait bound",
    explanation: "\
`Drop` is not a requirement a generic function can ask for. The destructor is
tied to one concrete declaration and is called automatically when a value of
that type goes out of scope; a bound would promise the compiler could call it
for a value whose declaration it does not know yet.

Implement `Drop` for the concrete type. The destructor is then selected by the
compiler; no bound or generic function can name it.",
};

/// `Drop::drop` is called like an ordinary method.
pub const E3065: ErrorCode = ErrorCode {
    code: "E3065",
    title: "the destructor cannot be called directly",
    explanation: "\
`Drop::drop` is not part of the callable interface of a type. It takes a raw
mutable pointer to a value the compiler has already decided to release, and
calling it by hand would run the destructor while the value is still alive,
leading to a second run when the value actually goes out of scope.

Remove the call and let the end of the value's scope run the destructor at the
usual time.",
};

/// `Drop` is used as a trait object.
pub const E3066: ErrorCode = ErrorCode {
    code: "E3066",
    title: "Drop cannot be used as a trait object",
    explanation: "\
A destructor is selected from the concrete declaration of the value being
released, so it cannot be dispatched through a `dyn Drop` table. `Drop` also
declares a raw-pointer receiver, which is not a dispatchable calling
convention for a trait object.

Implement `Drop` for the concrete type, or use an ordinary trait for the
behavior a `dyn` value should expose.",
};

/// An `impl Drop` is specialized or duplicated.
pub const E3067: ErrorCode = ErrorCode {
    code: "E3067",
    title: "invalid Drop implementation",
    explanation: "\
Every aggregate has at most one destructor. The implementation must also cover
the whole type declaration: `impl Drop for Pair<T>` is valid for a `Pair` with
one parameter, but `impl Drop for Pair<i32>` and `impl<T> Drop for Pair<T, T>`
are not, because a destructor cannot be selected per instantiation.

Write one `impl Drop for TypeName<...>` that repeats the declaration's
parameters in order, and remove any other implementation for the same type.",
};

/// A `Copy` type implements `Drop`.
pub const E3068: ErrorCode = ErrorCode {
    code: "E3068",
    title: "a Copy type cannot implement Drop",
    explanation: "\
A `Copy` value is duplicated by assignment, by passing it to a function, and by
returning it. Each duplicate would run the same destructor, so the resource the
destructor releases would be released more than once.

Remove `Copy` from the type and pass references where a copy was used, or keep
the type `Copy` and release its resource without a destructor.",
};

/// A destructor is declared as a const function.
pub const E3069: ErrorCode = ErrorCode {
    code: "E3069",
    title: "a destructor cannot be const",
    explanation: "\
A destructor runs when a value goes out of scope, which only happens while the
program is running. Compile-time evaluation has no scope to leave, so a
`const func drop` could never run at the time it exists for.

Remove `const` from the destructor. If the value also needs a compile-time
constructor, give it an ordinary `const func` with a different name.",
};

/// An unsafe operation is performed outside `unsafe`.
pub const E3070: ErrorCode = ErrorCode {
    code: "E3070",
    title: "an unsafe operation requires unsafe",
    explanation: "\
Dereferencing a raw pointer, calling an unsafe function, or performing unsafe
pointer arithmetic assumes a contract the compiler cannot check. The operation
is only allowed inside an `unsafe { ... }` block, which records that the
programmer has established that contract.

Move the operation into an `unsafe` block and document why its preconditions
hold.",
};

/// `unsafe` is applied to an item that is not a function.
pub const E3071: ErrorCode = ErrorCode {
    code: "E3071",
    title: "unsafe applies only to functions",
    explanation: "\
`unsafe` marks a callable contract: the caller must establish a precondition
before invoking it. A struct, enum, constant, static, field, or type alias has
no call site where that contract could be checked, so the marker has no meaning
there.

Remove `unsafe` from the item. Unsafe behavior belongs in a function or method,
where callers can see the requirement.",
};

/// A destructor is declared unsafe.
pub const E3072: ErrorCode = ErrorCode {
    code: "E3072",
    title: "a destructor cannot be unsafe",
    explanation: "\
A destructor runs automatically when a value goes out of scope, outside any
`unsafe` block. If `drop` were unsafe, every scope exit would either need an
`unsafe` block it cannot have or would silently perform an unchecked operation.

Keep the destructor safe and move any unsafe work into an explicit method that
the destructor's owner calls before the value is dropped.",
};

/// The entry point is declared unsafe.
pub const E3073: ErrorCode = ErrorCode {
    code: "E3073",
    title: "the entry point cannot be unsafe",
    explanation: "\
The C runtime calls the process entry point directly, so no Seal caller exists
to establish an `unsafe` contract or wrap the call in an `unsafe` block. An
unsafe entry point would be invoked without anyone satisfying its precondition.

Make `main` safe and keep unsafe work in a function that `main` calls inside an
`unsafe { ... }` block.",
};

/// An operation is invalid for a raw pointer or the place it selects.
pub const E3075: ErrorCode = ErrorCode {
    code: "E3075",
    title: "invalid raw pointer operation",
    explanation: "\
A raw pointer carries a static permission in its type: `*raw T` is read-only
and `*raw mut T` permits writes. Writing through `*raw T`, borrowing it as
mutable, or doing arithmetic on a fat pointer without first calling `data()`
would claim a capability the type does not grant.

Declare the pointer `*raw mut T` when writes are intended, and discard fat
metadata explicitly with `data()` before pointer arithmetic.",
};

/// An `impl Copy` is specialized, duplicated by validation, or does not cover
/// the whole type declaration.
pub const E3076: ErrorCode = ErrorCode {
    code: "E3076",
    title: "invalid Copy implementation",
    explanation: "\
`Copy` is an opt-in property of the whole type declaration. An implementation
must repeat the declaration's parameters in order: `impl<T> Copy for Wrapper<T>`
is valid for a `Wrapper` with one parameter, but `impl Copy for Wrapper<i32>`
and `impl<T, U> Copy for Wrapper<U, T>` are not, because different
instantiations would disagree about whether the type is `Copy`.

Write one `impl Copy for TypeName<...>` that covers the declaration, and remove
any specialized or duplicate implementation.",
};

/// A field of a type that opted into `Copy` is not `Copy`.
pub const E3077: ErrorCode = ErrorCode {
    code: "E3077",
    title: "a field of a Copy type is not Copy",
    explanation: "\
A `Copy` value is duplicated bitwise, so every field of every variant must be
`Copy` too. A field whose type is a type parameter needs a `Copy` bound on that
parameter; a raw pointer is always `Copy` whatever it points to, and arrays and
tuples are `Copy` when their elements are.

Remove the non-`Copy` field, make its type `Copy`, or drop the `Copy`
implementation for the aggregate.",
};

/// `Copy` is used as a supertrait or as a trait object.
pub const E3078: ErrorCode = ErrorCode {
    code: "E3078",
    title: "Copy is a built-in bound, not a trait",
    explanation: "\
`Copy` describes a property of sized values and is checked from the type's
fields. It has no methods and cannot be used as a supertrait or as the trait of
a trait object, because neither use has behavior to dispatch through a table.

Use `Copy` as a bound such as `T: Copy` instead, or remove it from the
supertrait list.",
};

/// An ABI is unknown or unavailable on the target.
pub const E3080: ErrorCode = ErrorCode {
    code: "E3080",
    title: "unknown or unavailable ABI",
    explanation: "\
An `extern` declaration names its calling convention as a string. The compiler
supports the C family (`\"c\"`, `\"cdecl\"`, and `\"system\"`); a spelling it does
not implement, or one that does not exist on the selected target, cannot be
used for a declaration.

Use `\"c\"` for the target's default C convention. Other conventions arrive as
the compiler learns to emit them.",
};

/// An `extern` item is malformed.
pub const E3081: ErrorCode = ErrorCode {
    code: "E3081",
    title: "malformed external declaration",
    explanation: "\
An external declaration names one C function or one C static. It has no body,
no initializer, and no generic parameters, and it may only appear at file scope
or inside an `extern` block.

Write `extern \"c\" func name(parameter: Type) -> Type;` or
`extern \"c\" static name: Type;`, and keep the ABI string on the declaration or
on its enclosing block.",
};

/// An external declaration names an invalid linker symbol.
pub const E3082: ErrorCode = ErrorCode {
    code: "E3082",
    title: "invalid external symbol name",
    explanation: "\
Every external declaration names a linker symbol. The symbol must be non-empty,
must not contain whitespace or a NUL byte, and must not be `main`: the entry
point belongs to the Seal program and cannot be imported from C.

Rename the declaration, or give it a valid `link_name` string.",
};

/// Two external declarations use one symbol with different types.
pub const E3083: ErrorCode = ErrorCode {
    code: "E3083",
    title: "conflicting external symbol declarations",
    explanation: "\
Several declarations may name the same C symbol, but they must agree on the
ABI, the kind of item, and every type in the signature. The linker has one
symbol, so two incompatible views of it would make calls depend on which
declaration the compiler happened to see.

Remove one declaration, or make the signatures identical.",
};

/// A type at a C boundary is not FFI-safe.
pub const E3084: ErrorCode = ErrorCode {
    code: "E3084",
    title: "type is not FFI-safe",
    explanation: "\
A type crossing a C boundary must have a representation C can describe. Checked
references, fat pointers, `char`, 128-bit integers, tuples, and aggregates
without a declared C layout have no portable C equivalent.

Use raw pointers for pointers, `c_char` for a C character, a 64-bit integer for
a wide value, and a C-layout aggregate for a struct. The diagnostic names the
reason for the rejected type.",
};

/// A field of an external struct has no valid C representation.
///
/// `extern struct` describes memory C owns or receives, so its fields must have
/// a fixed C layout. An empty struct and a zero-sized field occupy no C storage,
/// and `bool` has a C++/C99 meaning that varies across compilers; `c_bool` is
/// the explicit one-byte type.
pub const E3085: ErrorCode = ErrorCode {
    code: "E3085",
    title: "invalid field in an external struct",
    explanation: "\
An `extern struct` describes a C struct. Every field must have a non-zero C
representation: an empty external struct, `()`, a zero-length array, and an
opaque type by value all occupy no storage C can describe. `bool` is rejected
because its width is not portable across C compilers; use `c_bool` for one byte.

Remove the field or give it a sized C type. Use `extern struct` for a nested C
aggregate, and a raw pointer for storage C owns.",
};

/// An opaque type is used by value or dereferenced.
///
/// An `extern type` names a C type whose size and layout Seal does not know. It
/// has no storage, so it may only appear behind a raw pointer that C fills in.
pub const E3087: ErrorCode = ErrorCode {
    code: "E3087",
    title: "opaque type used by value",
    explanation: "\
An opaque type declared with `extern type`, including the built-in `c_void`,
has no size, alignment, fields, or destructor. Seal cannot allocate, copy, pass
by value, or dereference it; only C knows the object's layout.

Use a raw pointer such as `*raw mut FILE`. Passing the pointer to C is safe;
dereferencing it in Seal is not, because Seal has no layout to interpret. The
name may also appear as a generic type argument, as in `Wrap<Handle>`: the
declaration is then checked with the opaque argument, and instantiating a safe
`*T` with it is rejected with `E3108` while `*raw T` remains legal.",
};

/// An external static is accessed outside `unsafe`.
pub const E3086: ErrorCode = ErrorCode {
    code: "E3086",
    title: "external static access requires unsafe",
    explanation: "\
An external static is storage owned by C. Its address, lifetime, and concurrent
accesses are outside the Seal memory model, and a `static mut` may change
without any Seal code observing the change. Every read and write therefore
requires an `unsafe` block.

Wrap the access in `unsafe { ... }`. Only an external `static mut` may be
written; an immutable external static is read-only in Seal.",
};

/// A variadic declaration or argument is invalid.
pub const E3088: ErrorCode = ErrorCode {
    code: "E3088",
    title: "invalid variadic declaration or argument",
    explanation: "\
A variadic declaration needs at least one named parameter before `...`, and `...`
must be the last element of the parameter list. Only an external C function may
be variadic.

Arguments after the fixed parameters go through the C default argument
promotions: an integer narrower than `int` and `bool` become `int`, and `f32`
becomes `f64`. 32- and 64-bit integers, `f64`, and thin raw pointers pass
unchanged. C cannot receive an aggregate, enum, `char`, 128-bit integer, checked
reference, fat pointer, slice, or string through `...`; pass a raw pointer
instead.",
};

/// A C function pointer type or operation is invalid.
pub const E3089: ErrorCode = ErrorCode {
    code: "E3089",
    title: "invalid C function pointer use",
    explanation: "\
A C function pointer is written `*raw extern \"c\" func(...) -> ...`. It is
read-only, so `*raw mut extern` is rejected. Calling through the pointer always
requires `unsafe`, because the compiler cannot prove that the address is valid,
non-null, and points at a function with the declared signature.

A Seal function becomes such a pointer only through an explicit `as` cast inside
`unsafe`. The function must have no receiver and the target signature must match
exactly. A generic function must be instantiated with explicit type arguments
before its address can be taken.",
};

/// A C string literal contains an interior NUL byte.
pub const E3090: ErrorCode = ErrorCode {
    code: "E3090",
    title: "C string literal contains an interior NUL",
    explanation: "\
A C string is terminated by the first NUL byte. A `c\"...\"` literal that
contains `\\0` in the middle would end at that byte, so the text after it would
never reach C and the length of the literal would not mean what it appears to.

Remove the interior NUL. The terminator is added automatically by the compiler;
write `c\"\"` for an empty C string.",
};

/// A `link` directive is invalid.
pub const E3091: ErrorCode = ErrorCode {
    code: "E3091",
    title: "invalid link directive",
    explanation: "\
A `link` directive names a library the final executable must link. It may only
appear inside an `extern` block and is written as `link \"name\";`, with one
string and a semicolon.

This code reports a malformed directive: a missing library string, an extra
token, or a missing semicolon. A well-formed name that the linker cannot accept
is rejected later with `E6005`.",
};

/// An external declaration appears in an invalid position.
pub const E3092: ErrorCode = ErrorCode {
    code: "E3092",
    title: "external declaration in an invalid position",
    explanation: "\
External declarations describe the program's link interface, which is fixed
before any function runs. They cannot be nested in an impl block or a trait,
and they cannot be declared as statements inside a body.

Move the declaration to file scope, or into an `extern` block at file scope.",
};

/// An external declaration is generic.
pub const E3093: ErrorCode = ErrorCode {
    code: "E3093",
    title: "an external declaration cannot be generic",
    explanation: "\
A C function has one concrete signature. Generic parameters would make the
imported signature depend on each instantiation, but the linker symbol names a
single function with a single ABI.

Remove the type parameters and declare the concrete signature the C function
exports.",
};

/// A closure's parameter or result type cannot be determined.
///
/// A closure literal has no declared signature of its own: its parameters and
/// result come from type annotations in the literal or from the expected type
/// at the position where it is used. When neither source supplies a type, the
/// closure cannot be typed and the parameter or result must be annotated.
pub const E3094: ErrorCode = ErrorCode {
    code: "E3094",
    title: "closure signature cannot be determined",
    explanation: "\
A closure is written `|a: i32, b| -> i32 { ... }`. An annotation on a
parameter or on the result fixes that type. Otherwise the position where the
closure is used must supply a signature, either as a `func(...)` type or as a
concrete `Fn` bound.

When the expected signature and the closure disagree in parameter count, in a
parameter type, or in the result, the closure cannot be stored where it is
used. Annotate the closure, or make its signature match the expected one.",
};

/// A closure body moves a value out of a captured reference.
///
/// A closure without `move` captures its environment by reference. Reading a
/// non-`Copy` capture would move the value out of storage the closure only
/// borrows, which would leave the enclosing frame without its value. Adding
/// `move` makes the closure own the captured value, so moving it out is valid
/// and turns the closure into an `FnOnce`.
pub const E3095: ErrorCode = ErrorCode {
    code: "E3095",
    title: "cannot move out of a captured reference",
    explanation: "\
A closure that does not start with `move` stores each capture as a reference.
Its body may read or write through those references, but a read of a non-`Copy`
capture tries to take the value out of the enclosing frame's storage, which the
closure does not own.

Write `move` before the parameter list to transfer the captured values into the
closure. The closure then owns them and becomes callable only once (`FnOnce`)
when the body moves one out. A capture whose type is `Copy` is copied, not
moved, so it stays usable after the closure is created.",
};

/// A closure value is used through an unsupported call syntax.
///
/// A closure is called directly, as `f(a, b)`. Writing `f.call(a, b)` treats
/// the closure as a value with a `call` method, but `Fn`, `FnMut`, and `FnOnce`
/// are compiler traits with `call` methods that take one tuple argument, and
/// those traits cannot be named or called dynamically in this position.
pub const E3096: ErrorCode = ErrorCode {
    code: "E3096",
    title: "unsupported callable use",
    explanation: "\
A closure is called with the call operator: `f(a, b)`. The traits `Fn`,
`FnMut`, and `FnOnce` describe closures to the type system, but they are not
callable as ordinary methods. The explicit `f.call(...)` form is rejected
because it would silently change the argument list into a single tuple and
would expose an implementation detail of the closure lowering.

Write `f(a, b)` instead. A closure that captures nothing can also be stored in
a `func(...)` pointer and called through that value.

The same code reports a malformed function-trait use: a bound whose first
argument is not a tuple, a result that is not sized, a missing argument list,
and a `dyn Fn(...)` object. Function traits are bounds for static dispatch,
not traits that can be implemented or turned into trait objects.",
};

/// A function trait is declared or implemented explicitly.
///
/// `Fn`, `FnMut`, and `FnOnce` are compiler-provided. Their implementations
/// are the closures the compiler types and safe function pointers; a user
/// declaration could not describe either one, and an explicit implementation
/// would create a second callable protocol the solver cannot relate to them.
pub const E3097: ErrorCode = ErrorCode {
    code: "E3097",
    title: "function trait cannot be declared or implemented",
    explanation: "\
The function traits are installed by the compiler before user items. Use one
as a bound, as in `func apply<F: Fn(i32) -> i32>(f: F)`, and the compiler
proves it for closures and safe function pointers with the signature and
receiver the bound requires.

Declaring `trait Fn<...>` or writing `impl Fn<...> for Type` is rejected:
closures are not nominal types with methods, and a user implementation could
not be called through the closure convention the compiler emits.",
};

/// A function pointer conversion changes the signature or weakens safety.
///
pub const E3098: ErrorCode = ErrorCode {
    code: "E3098",
    title: "incompatible function pointer conversion",
    explanation: "\
A function item becomes a Seal function pointer with its own signature. A
pointer type converts to another only when the parameter list and the result
are identical, and a safe `func(...)` may become `unsafe func(...)` with the
same signature. Converting an `unsafe func(...)` back to `func(...)` would
silently drop the caller's contract, and changing any parameter or the result
would let the pointer be called with the wrong values, so both are rejected.

Seal function pointers also never convert to C function pointers: crossing that
boundary needs the explicit `as *raw extern \"c\" func(...)` cast.",
};

/// A function pointer type is not part of the Seal value surface.
///
/// The first-class function plan allocates `E3094`-`E3099`; this entry is the
/// one the parser and type checker need, because they report invalid `func`
/// spellings and functions that cannot become values.
pub const E3099: ErrorCode = ErrorCode {
    code: "E3099",
    title: "unsupported function pointer type",
    explanation: "\
A Seal function pointer is written `func(A, B) -> R`, with a fixed parameter
list and the internal Seal ABI. The type names code only: it is never variadic,
and it never carries a C ABI. A C function signature is only valid behind a raw
pointer and is reached as `*raw extern \"c\" func(...)`.

Remove `...`, or use the C spelling when the function is implemented outside
Seal. The same code reports a function item that cannot become a pointer: a
method with a receiver, a trait function, an external function, or a generic
function whose instantiation was not written explicitly.",
};

/// A cast between pointer types is not supported.
pub const E3074: ErrorCode = ErrorCode {
    code: "E3074",
    title: "unsupported cast involving a raw pointer",
    explanation: "\
An explicit `as` cast converts only between the pointer shapes the memory model
supports. A reference becomes a raw pointer with the same pointee and no more
permission than the reference already had; a raw pointer may change its pointee
or its mutability only between compatible metadata; and only `usize` and
`isize` convert to and from a pointer.

Writing through a shared reference, forging a slice or trait-object length,
and narrowing a wide integer are all rejected. Use `data()` to discard fat
metadata, and keep the pointer's displacement inside the allocation it came
from.",
};

/// A constant asks for a pointer address chosen at link time.
pub const E4030: ErrorCode = ErrorCode {
    code: "E4030",
    title: "a pointer address is not computable at compile time",
    explanation: "\
A pointer's numeric address is chosen when the program is linked, so it is not
available while a constant is evaluated. Converting a pointer to `usize` or
`isize` in a constant would make the value depend on the linker's layout.

Compare pointers with `==`, inspect nullness with `is_null()`, or move the
address computation to a runtime function.",
};

/// A constant writes through a raw pointer.
pub const E4031: ErrorCode = ErrorCode {
    code: "E4031",
    title: "a constant cannot write through a raw pointer",
    explanation: "\
Constant evaluation produces an immutable value tree, and every use of a
constant must observe the same result. A write through a raw pointer would make
the result depend on evaluation order and mutate storage shared with other
uses, so it is rejected.

Build the value in the initializer instead, or perform the write in a runtime
function. Reading through a constant pointer remains available when the pointer
names allocation storage known at compile time.",
};

/// A constant calls an external function.
pub const E4033: ErrorCode = ErrorCode {
    code: "E4033",
    title: "an external function cannot run at compile time",
    explanation: "\
Constant evaluation only runs Seal functions marked `const func`. An external
function is implemented by C and may read the environment, allocate memory, or
have effects the compiler cannot reproduce or verify, so its value is not a
compile-time constant.

Call the function at run time, or replace it with a `const func` that computes
the required value from its arguments.",
};

/// A constant reads an external static.
pub const E4034: ErrorCode = ErrorCode {
    code: "E4034",
    title: "an external static cannot be read at compile time",
    explanation: "\
An external static is storage defined by C. Its initial value is chosen by the
linked program, not by the Seal compiler, so constant evaluation cannot know
it. Even an immutable external static may be initialized at run time by the C
library that owns it.

Read the static in a runtime function, or pass its value into the constant as
an explicit argument.",
};

/// A constant creates an owned view.
pub const E4035: ErrorCode = ErrorCode {
    code: "E4035",
    title: "an owned view cannot appear in a constant",
    explanation: "\
`owned_view(owner, source)` returns a reference whose loan keeps the owner
place borrowed. Constants have no runtime owner storage and cannot carry a loan
that a later use would have to respect, so the primitive is not available while
a constant is evaluated.\n\nCreate the view in a runtime function, or store the raw pointer in the constant
and call `owned_view` where the owning container is available.",
};

/// A constant reads through a pointer that names no constant allocation.
pub const E4032: ErrorCode = ErrorCode {
    code: "E4032",
    title: "raw pointer access is invalid in a constant",
    explanation: "\
A constant can read through a raw pointer only when the pointer names an
allocation whose bytes are known at compile time. A null pointer, an address
built from an arbitrary integer, a pointer whose pointee is unsized, or an
address outside its allocation has no value the evaluator can read.

Keep the access at run time, or read a value that the initializer already
contains. A constant may still inspect `is_null()`, `len()`, and `data()`
without dereferencing.",
};

/// Constant evaluation failed.
pub const E4001: ErrorCode = ErrorCode {
    code: "E4001",
    title: "constant evaluation failed",
    explanation: "\
The compiler evaluates every `const` and `static` initializer before the program
runs. Evaluation can fail for a specific rule, reported by a more precise code;
this code is the fallback that names the item when no specific reason applies.

The diagnostic includes the item and the operation that failed. Fix the
initializer so it can be computed from the values available at compile time.",
};

/// A constant expression divides by zero.
pub const E4002: ErrorCode = ErrorCode {
    code: "E4002",
    title: "division by zero in a constant",
    explanation: "\
Constant evaluation performs integer arithmetic exactly, so dividing by zero has
no value to produce and cannot be deferred to runtime: the initializer would
never have a well-defined result.

Guard the divisor, or compute the value in ordinary code where the division runs
at runtime.",
};

/// A constant expression takes a remainder by zero.
pub const E4003: ErrorCode = ErrorCode {
    code: "E4003",
    title: "remainder by zero in a constant",
    explanation: "\
The remainder operation is undefined when the divisor is zero, exactly like
division. A constant must have one well-defined value, so the evaluator reports
the operation instead of producing a result that depends on the target.

Guard the divisor, or perform the remainder at runtime.",
};

/// A constant expression overflows signed division.
pub const E4004: ErrorCode = ErrorCode {
    code: "E4004",
    title: "signed division overflow in a constant",
    explanation: "\
Signed division overflow is the one integer operation with no representable
result: the minimum value divided by `-1` exceeds the maximum. Runtime code
would trap, and constant evaluation reports it while the item is checked.

Use a wider type, avoid the negative divisor, or handle the boundary case
explicitly.",
};

/// A constant expression indexes outside an array or slice.
pub const E4005: ErrorCode = ErrorCode {
    code: "E4005",
    title: "index out of bounds in a constant",
    explanation: "\
Constant evaluation checks every array, slice, and tuple index against the
actual length, exactly like runtime indexing. An index outside that range has no
element, and the constant cannot be built.

Use an index inside the range, or change the array length or slice extent.",
};

/// A constant expression creates an invalid slice range.
pub const E4006: ErrorCode = ErrorCode {
    code: "E4006",
    title: "invalid slice range in a constant",
    explanation: "\
A slice range must start and end inside the source and must not be reversed.
Constant evaluation checks both bounds before creating the slice, so an empty or
malformed extent is reported instead of producing a reference outside the
allocation.

Adjust the bounds so `start <= end` and both lie within the slice.",
};

/// Constants depend on each other in a cycle.
pub const E4007: ErrorCode = ErrorCode {
    code: "E4007",
    title: "constant evaluation cycle",
    explanation: "\
Constants may refer to other constants, statics, and const functions. Each value
must be computable from values that do not depend on it, so a dependency cycle
has no starting point. The diagnostic lists the edges of the cycle rather than
only the repeated name.

Break the cycle by making one value independent, or compute it at runtime.",
};

/// Constant evaluation exceeded its step limit.
pub const E4008: ErrorCode = ErrorCode {
    code: "E4008",
    title: "constant evaluation step limit reached",
    explanation: "\
Constant evaluation is bounded so a hostile or accidental initializer cannot
keep the compiler running forever. The step budget counts interpreted
operations, including calls made from a `const func`.

Simplify the computation, move the work to runtime, or split the value into
smaller constants. The limit exists to fail deterministically rather than hang.",
};

/// Constant evaluation exceeded its call-depth limit.
pub const E4009: ErrorCode = ErrorCode {
    code: "E4009",
    title: "constant evaluation call depth reached",
    explanation: "\
A `const func` may call other `const func`s, including itself. Recursion is
allowed only while the interpreter's call-depth budget lasts; exceeding it means
the evaluation would not terminate within the guaranteed resources.

Reduce the recursion depth, or perform the computation at runtime.",
};

/// Constant evaluation exceeded its allocation or value-size limit.
pub const E4010: ErrorCode = ErrorCode {
    code: "E4010",
    title: "constant evaluation allocation limit reached",
    explanation: "\
Constant evaluation allocates values from a bounded budget. An initializer that
builds a very large array or string, or that creates many intermediate values,
can exhaust it before the item is complete.

Reduce the size of the constant, split it into several items, or build the value
at runtime.",
};

/// A constant context calls a non-const function.
pub const E4011: ErrorCode = ErrorCode {
    code: "E4011",
    title: "constant context calls a non-const function",
    explanation: "\
A `const` or `static` initializer runs at compile time, so every function it
calls must be marked `const func` and must itself be evaluable. An ordinary
function needs runtime state that does not exist during compilation.

Mark the callee `const func` and remove operations that only work at runtime, or
move the call into ordinary code that runs when the program executes.",
};

/// A constant value contains a mutable reference.
pub const E4012: ErrorCode = ErrorCode {
    code: "E4012",
    title: "constant value contains a mutable reference",
    explanation: "\
A `*mut T` grants exclusive access to storage. Constant values are shared,
immutable, and may be merged with identical values, so they cannot carry a
mutable reference: two uses could otherwise write to the same constant data.

Use a shared reference (`*T`) in the constant, or keep the mutable access in
runtime code.",
};

/// A reference produced by evaluation escapes its temporary storage.
pub const E4013: ErrorCode = ErrorCode {
    code: "E4013",
    title: "constant reference escapes evaluation",
    explanation: "\
A reference produced while evaluating a `const` or `static` may point at
temporary storage created by the interpreter. Once evaluation ends, that storage
no longer exists, so the reference would dangle.

Store the referent in a `static`, which has program lifetime, or return a value
instead of a reference.",
};

/// A constant context reads a mutable static.
pub const E4014: ErrorCode = ErrorCode {
    code: "E4014",
    title: "constant context reads a mutable static",
    explanation: "\
Reading a `static mut` is an unsafe operation whose value can change between
compilation and execution. A constant must have one value fixed at compile time,
so its initializer cannot observe mutable global storage.

Use an immutable `static`, pass the value as a parameter, or read the mutable
static at runtime inside `unsafe`.",
};

/// A constant context writes to a static.
pub const E4015: ErrorCode = ErrorCode {
    code: "E4015",
    title: "constant context writes to a static",
    explanation: "\
A constant initializer cannot change global state: the write would happen during
compilation, not when the program runs, and the result would depend on
evaluation order.

Move the write to runtime code, and use `static mut` with an `unsafe` block if
mutable global storage is really intended.",
};

/// A constant context uses dynamic dispatch.
pub const E4016: ErrorCode = ErrorCode {
    code: "E4016",
    title: "constant context uses dynamic dispatch",
    explanation: "\
A constant must be built from a call target known at compile time. Dynamic
dispatch reads a function pointer from a vtable that only exists at runtime, so
the evaluator cannot follow it.

Call a concrete function, or use a const function whose calls resolve
statically.",
};

/// A constant context uses a custom iteration or indexing protocol.
pub const E4017: ErrorCode = ErrorCode {
    code: "E4017",
    title: "constant context uses a custom protocol",
    explanation: "\
`for` loops, `[]`, and `*` may resolve through user-defined `IntoIterator`,
`Iterator`, `Index`, `IndexMut`, `Deref`, or `DerefMut` protocols whose bodies
are ordinary functions. Constant evaluation cannot run those bodies at compile
time unless they are const, and the protocol contract does not require it.

Use a built-in array, slice, reference, or raw pointer in the constant, or
compute the value in a `const func` without custom protocols.",
};

/// A `const func` calls a non-const function.
pub const E4018: ErrorCode = ErrorCode {
    code: "E4018",
    title: "const function calls a non-const function",
    explanation: "\
A `const func` may run at compile time and at runtime. To keep that promise,
every function it calls must also be `const func`; otherwise a call during
constant evaluation would need runtime state.

Mark the callee `const func`, or move the non-const call out of the `const
func` and into an ordinary function.",
};

/// A `const func` uses a mutable raw pointer.
pub const E4019: ErrorCode = ErrorCode {
    code: "E4019",
    title: "const function uses a mutable raw pointer",
    explanation: "\
Compile-time evaluation has no mutable memory for a `*mut T` to point at. A
`const func` that mentions one could not be interpreted, so the restriction is
checked in the signature and the body before any call is evaluated.

Use a shared reference, or move the pointer work into a non-const function.",
};

/// A `const func` accesses a mutable static.
pub const E4020: ErrorCode = ErrorCode {
    code: "E4020",
    title: "const function accesses a mutable static",
    explanation: "\
A `const func` may execute during compilation, when mutable global storage has
no defined state and cannot be written. Allowing the access would make the
constant depend on when it was evaluated.

Read only immutable statics from a `const func`, and perform mutable-global
access in runtime functions inside `unsafe`.",
};

/// A `const func` uses dynamic dispatch or a trait-bound call.
pub const E4021: ErrorCode = ErrorCode {
    code: "E4021",
    title: "const function uses dynamic dispatch",
    explanation: "\
Calls inside a `const func` must be resolvable before the program runs. Dynamic
dispatch needs a vtable built at runtime, and trait-bound calls need a concrete
implementation that the evaluator cannot select.

Call a concrete function, or make the type argument concrete so a static call is
possible.",
};

/// A constant context uses an intrinsic outside the whitelist.
pub const E4022: ErrorCode = ErrorCode {
    code: "E4022",
    title: "intrinsic is not available in a constant",
    explanation: "\
Seal's intrinsic methods have a fixed list of operations that constant
evaluation implements. An intrinsic outside that list would need runtime
behavior, allocation, or an environment that the evaluator does not provide.

Use an operation from the constant whitelist, or compute the value at runtime.",
};

/// A constant reference is out of bounds or invalid.
pub const E4023: ErrorCode = ErrorCode {
    code: "E4023",
    title: "invalid reference in a constant",
    explanation: "\
A reference inside a constant must name an allocation that exists in the
evaluated program: a static, a promoted value, or a string. A reference produced
by arithmetic or by an index outside every allocation has no valid target.

Build the reference from an existing allocation, or use an index inside its
bounds.",
};

/// A trait-object constant cannot build its vtable.
pub const E4024: ErrorCode = ErrorCode {
    code: "E4024",
    title: "trait-object constant has no vtable",
    explanation: "\
A `*dyn Trait` constant needs a vtable describing the concrete implementation.
The evaluator records the concrete type and trait, and monomorphization must
collect the matching table; a missing or malformed implementation leaves the
constant without dispatch data.

Make sure the concrete type implements the trait, and that the implementation is
reachable from the constant.",
};

/// A constant value is too large.
pub const E4025: ErrorCode = ErrorCode {
    code: "E4025",
    title: "constant value is too large",
    explanation: "\
Every constant has a maximum representable size so a program cannot exhaust
memory at compile time or produce an object the target cannot address. The limit
counts the whole value, including nested aggregates and referenced allocations.

Reduce the constant's size, split it into several items, or construct it at
runtime.",
};

/// A const or static initializer reads a mutable static.
pub const E4026: ErrorCode = ErrorCode {
    code: "E4026",
    title: "initializer reads a mutable static",
    explanation: "\
A `const` or `static` initializer is computed once, before the program runs.
Reading a `static mut` there would capture a value that does not yet have a
defined state and can change later.

Use an immutable static in the initializer, or read the mutable static at
runtime.",
};

/// A compile-time call panicked or had non-concrete type arguments.
pub const E4027: ErrorCode = ErrorCode {
    code: "E4027",
    title: "constant evaluation could not complete the call",
    explanation: "\
Constant evaluation reports this code when a `const func` call cannot be
completed: either the interpreted body reached a panic path, or a compile-time
call supplied type arguments that are still generic. Both cases mean the value
cannot be produced from the information available while compiling.

Make the type arguments concrete, or avoid the failing operation in the
compile-time path. The message states which of the two cases applied.",
};

/// Dropping a value whose type declares a destructor during constant evaluation.
pub const E4028: ErrorCode = ErrorCode {
    code: "E4028",
    title: "a destructor cannot run at compile time",
    explanation: "\
Constant evaluation only runs the fixed set of operations the compiler models.
Dropping a value whose type declares a destructor would run user code, which is
outside that set, so a compile-time path that needs to drop such a value is
rejected.

Avoid owning values with destructors in constants: build the value at run time
instead. Dropping a value whose type has no destructor is always allowed,
because it does nothing at run time either.",
};

/// A constant creates a raw view.
pub const E4036: ErrorCode = ErrorCode {
    code: "E4036",
    title: "a raw view cannot appear in a constant",
    explanation: "\
`raw_view(pointer)` returns a reference under a runtime unsafe contract. A
constant has no runtime allocation or caller that can keep the pointee alive,
so it cannot carry the liveness, initialization, and aliasing obligations that
every use of the view requires.\n\nStore the raw pointer in the constant and call `raw_view` in a runtime function
where the allocation and its contract are available. The pointer value itself
remains legal in a constant.",
};

/// A constant evaluation cycle runs through an associated constant instance.
pub const E4038: ErrorCode = ErrorCode {
    code: "E4038",
    title: "constant evaluation cycle through an associated constant instance",
    explanation: "\
A constant is evaluated before the program runs, and every constant it reads is
evaluated first. Two constants that read each other therefore never produce a
value: each one waits for the other.\n\nAn associated constant adds one more way to close the cycle, because the value
depends on the implementation's arguments: `impl<T> Bits for T` declaring
`const MASK: u32 = Bits::MASK;` reads itself for every `T`. The cycle is reported
with the instances in traversal order, so the implementation whose value closes
the loop is visible.\n\nBreak the cycle by giving one of the constants a value that does not read the
other.",
};

/// Constant evaluation reads a union field that is not active.
pub const E4037: ErrorCode = ErrorCode {
    code: "E4037",
    title: "constant reads an inactive union field",
    explanation: "\
A constant is evaluated to bytes. A union has no tag in memory, so the evaluator
knows which field is active only from the construction that produced the value.
Reading any other field would reinterpret bytes that were never initialized with
that field's type, and `unsafe` cannot make compile-time bytes defined: the
constant would carry a value the program never wrote.\n\nConstruct the constant with the field you read active, or compute the value at
run time where the access can go through an `unsafe` block.",
};

/// The declaration is not a valid supermacro.
///
/// A supermacro is a free function with exactly one parameter, no receiver, and
/// no generic parameters. Everything else — a method, a closure, a trait item, a
/// struct, a nested function, a second parameter — cannot be called with the
/// macro invocation syntax, so it is rejected at the definition instead of
/// producing a call that would never expand.
pub const E2300: ErrorCode = ErrorCode {
    code: "E2300",
    title: "invalid supermacro declaration",
    explanation: "\
A supermacro is a free function with exactly one parameter, no receiver, and no
generic parameters. The compiler also accepts `public`, `internal`, `private`,
`@cfg`, `@deprecated`, and doc comments, because those describe where the
definition is visible rather than what it does.\n\nDeclare it at file scope as `func name(input: T) -> Outcome<M>`, with one
parameter and no type parameters. A helper that needs to be generic can be an
ordinary function called by the macro body.",
};

/// The supermacro contract is invalid.
///
/// The contract is what the compiler needs to run the macro: an input type it can
/// build, a mode it can produce, and — for the attribute and derive forms — the
/// exact input type that form receives. A contract that does not hold would fail
/// at the first invocation, so it is rejected at the definition.
pub const E2301: ErrorCode = ErrorCode {
    code: "E2301",
    title: "invalid supermacro contract",
    explanation: "\
The compiler builds the macro's input and checks its output position, so both
ends of the signature must be known at the definition. The parameter type must
implement `MacroInput`; the return type must be `Outcome<M>` for a mode `M` the
compiler knows; an attribute form must take `AttributeInput`; a derive form must
take `DeriveInput` and return `Outcome<Items>`.\n\nFix the signature to match the form. Modes are `Expr`, `Item`, `Stmt`, `Ty`, and
`Pat`; a bang macro returns one of them, while the attribute and derive forms
return `Outcome<Items>` because they produce declarations.",
};

/// A `@supermacro` argument is invalid.
///
/// The attribute's arguments describe the macro's authority and limits: the API
/// version, the capabilities, the budget, the form, and the helper attributes.
/// A name the compiler does not know, a duplicate, a budget outside the allowed
/// range, or a helper without a form that can use it is rejected at the
/// definition.
pub const E2302: ErrorCode = ErrorCode {
    code: "E2302",
    title: "invalid supermacro attribute argument",
    explanation: "\
The `@supermacro(...)` arguments are the macro's declared authority: `api`,
`capabilities`, `budget`, `form`, and `helper`. The compiler validates each one
at the definition, because a misspelled capability would otherwise grant nothing
and a malformed budget would silently fall back to the default.\n\nCheck the spelling against the capability table, keep each argument once, use a
budget within the language ceiling, write `helper(...)` only with a non-bang
form, and make each helper an identifier that is neither a built-in attribute
nor a macro in scope.",
};

/// The macro body calls a host operation it did not declare.
///
/// Capabilities are declared so a review can see what a macro may do without
/// reading its body, and so a package policy can deny one. The compiler checks
/// every host call in the body against the declaration when the definition is
/// compiled, before any invocation can run.
pub const E2303: ErrorCode = ErrorCode {
    code: "E2303",
    title: "host operation used without its capability",
    explanation: "\
Host operations are grouped by capability: token access, spans, semantic
queries, configuration, source reads, and so on. A macro declares the groups it
uses, which is what makes its authority reviewable and deniable. A call whose
capability is missing would run with more authority than the declaration shows,
so the definition is rejected at the call site.\n\nAdd the capability to `@supermacro(capabilities(...))`, or remove the call. The
diagnostic names both the operation and the declaration it should have appeared
in.",
};

/// The requested API version is not provided by the installed standard library.
///
/// An API version selects a frozen module of the supermacro surface. The version
/// is checked against the standard library the build actually uses, so a macro
/// cannot be compiled against a surface that is not installed.
pub const E2307: ErrorCode = ErrorCode {
    code: "E2307",
    title: "supermacro API version is not provided",
    explanation: "\
`@supermacro(api = 1)` selects `std::supermacro::api1`, a frozen copy of the
surface. The version is resolved against the installed standard library when the
definition is compiled, so the macro and the surface it was written against are
checked together instead of drifting apart at the first invocation.\n\nUse a version the installed standard library provides, or upgrade the toolchain
that supplies it. Removing the argument selects the current surface.",
};

/// A foreign symbol is forbidden, or `@host` appears outside the standard library.
///
/// The host boundary accepts exactly the allocator symbols the runtime defines
/// and the operation declarations of the standard library. A foreign symbol
/// would be a link-time surprise inside the compiler, and a `@host` declaration
/// outside the standard library would let a package invent an operation the
/// compiler never implements.
pub const E2308: ErrorCode = ErrorCode {
    code: "E2308",
    title: "forbidden foreign symbol or host declaration",
    explanation: "\
A macro body may call `extern \"c\"` functions only when they are one of the four
allocator symbols the compiler installs (`seal_alloc`, `seal_dealloc`,
`seal_realloc`, `seal_alloc_zeroed`); those are how `Box`, `Vec`, and `String`
work unchanged. Any other symbol is rejected at the definition, because the
compiler cannot provide it and will not link one.\n\nLikewise, `@host` declarations belong to `std::supermacro::raw` and nowhere else:
the set of operations is part of the compiler, not of a package. Call the
standard library helpers instead of declaring a new operation.",
};

/// The macro body uses an operation that is not deterministic.
///
/// Expansion must be a pure function of the source, the target, `cfg`,
/// `config`, and the declared `source` reads. A clock, thread, terminal,
/// process, or environment read would make two builds of the same program
/// produce different code.
pub const E2309: ErrorCode = ErrorCode {
    code: "E2309",
    title: "nondeterministic operation in a macro body",
    explanation: "\
A macro definition must expand to a pure function: the same source, target, `cfg`, `config`, and
declared reads must produce the same tokens. Reading the clock, a thread
identifier, the terminal, the process environment, or a random source would
break that promise and make a build depend on when and where it ran.\n\nUse the `config` and `env` helpers, which read declared values and become part of
the expansion fingerprint, or pass the value in as a macro argument. A macro that
needs the time is a run-time feature, not a compile-time one.",
};

/// The invocation's position does not match the macro's mode.
///
/// A macro's mode comes from its return type: `Outcome<Expr>` produces an
/// expression, `Outcome<Item>` an item, and so on. The compiler compares it with
/// the position of the call before running the macro, so a mismatch is a single
/// diagnostic rather than a confusing parse error afterwards.
pub const E2311: ErrorCode = ErrorCode {
    code: "E2311",
    title: "invocation position does not match the macro's mode",
    explanation: "\
The mode is read from the return type: `Outcome<Expr>` is an expression macro,
`Outcome<Item>` an item macro, and `Outcome<Stmt>`, `Outcome<Ty>`, and
`Outcome<Pat>` are the remaining modes. A call is only valid in the position its
mode produces, and the check happens at the invocation before the macro runs, so
the macro never executes with an output it cannot place.\n\nMove the call to a position the mode supports, or change the return type to the
mode the call site needs. The diagnostic names both positions.",
};

/// The typed input does not parse, or tokens remain after it.
///
/// When a macro's parameter has a type that implements `MacroInput`, the compiler
/// parses the argument tokens through that type's implementation, using the real
/// parser. A failure, or tokens left over after a successful parse, is reported
/// at the invocation.
pub const E2312: ErrorCode = ErrorCode {
    code: "E2312",
    title: "typed macro input does not parse",
    explanation: "\
A macro can declare the shape it accepts by giving its parameter a type that
implements `MacroInput`. The compiler then parses the invocation's tokens with
the language's own parser rather than making the macro re-match them, and it
requires the whole argument group to be consumed: leftover tokens mean the
invocation means more than the macro understood.\n\nFix the invocation to match the declared input, or extend the input type to
accept the shape. The diagnostic carries the parser's expectation at the first
token that did not fit.",
};

/// A supermacro is used as a value, or `quote!` appears outside a macro body.
///
/// A macro definition is callable only by expansion: it has no run-time body to
/// call, no function pointer, and no value. The same rule keeps `quote!` inside
/// macro bodies, where the tokens it builds belong to the expansion.
pub const E2314: ErrorCode = ErrorCode {
    code: "E2314",
    title: "supermacro used as a value",
    explanation: "\
A `@supermacro` definition is a compiler-time object: it is compiled to MIR so
the compiler can execute it during expansion, but it is never part of the
program. Referring to it as a value, storing it, or taking a function pointer
from it would require a run-time body that does not exist. The check runs at the
invocation, before the call is lowered.\n\nInvoke it with `name!(...)`, `@name(...)`, or `@derive(name)`. The same code also
reports `quote!` outside a macro body, because the template it builds is only
meaningful while an expansion is running.",
};

/// Recursive expansion with the same macro and input.
///
/// A macro that expands into a call to itself with the same tokens would never
/// terminate. The compiler detects it on the syntactic ancestor chain before any
/// query runs, which is why it is reported separately from a cycle that crosses
/// queries (`E2360`).
pub const E2315: ErrorCode = ErrorCode {
    code: "E2315",
    title: "recursive expansion with the same input",
    explanation: "\
A macro whose output calls itself with the same tokens is a non-terminating
expansion: each copy produces the next one. The compiler compares the definition
and the argument fingerprint of every call with its ancestors inside the current
expansion, and reports the repetition before any new query starts.\n\nMake the recursive call consume part of its input, so a call like `name!(rest)`
shrinks the argument fingerprint, or restructure the macro to iterate with a loop. A cycle that crosses
queries — two definitions, two items, or a query that needs the running
expansion — is reported as E2360 instead.",
};

/// The invocation form does not match the form the macro declares.
///
/// There are three surfaces: `name!(...)`, `@name(...)` on an item, and
/// `@derive(name)`. A macro declares one form, and a call through another is
/// rejected at the invocation with both forms named.
pub const E2316: ErrorCode = ErrorCode {
    code: "E2316",
    title: "invocation form mismatch",
    explanation: "\
A macro declares how it is invoked. A bang macro is called as `name!(...)`, an
attribute macro as `@name(...)` on an item, and a derive as `@derive(name)` in a
derive group. The three forms build different inputs — raw tokens, an annotated
item, or an item with helper attributes — so calling a macro through another
form would hand it data it never declared.\n\nUse the form the definition declares, or change the definition's `form = ...`
argument. The diagnostic names the declared form and the form written at the
invocation.",
};

/// An attribute or derive is applied to a target it does not support.
///
/// A custom attribute annotates an item, because the pass that runs it works on
/// items; a derive applies to a struct, enum, or union, because it generates
/// implementations for a type. A field, variant, parameter, statement,
/// expression, or macro definition cannot carry either.
pub const E2317: ErrorCode = ErrorCode {
    code: "E2317",
    title: "attribute or derive on an unsupported target",
    explanation: "\
An attribute macro replaces the item it annotates, and a derive appends
implementations after the type it names. Both need an item the compiler can
place: a field, a variant, a parameter, a statement, an expression, or a macro
definition is not one, and a derive needs a struct, enum, or union because only a
type can receive an implementation. The check runs at the invocation, so the macro
never executes on a target it cannot replace or extend.\n\nMove the annotation to the item that declares the field or the type, or use
`@derive(Name)` on the type that owns them. Helper attributes
are the mechanism for member-level metadata; see E2319.",
};

/// More than one custom expanding attribute annotates one item.
///
/// An item has one slot for the attribute pass: the custom attribute is applied
/// to the item, and its output is the item the next stage sees. Two of them
/// would each expect to be the only one that owns the target.
pub const E2318: ErrorCode = ErrorCode {
    code: "E2318",
    title: "more than one custom attribute on one item",
    explanation: "\
An item carries exactly one custom expanding attribute. That attribute owns the
target: its output replaces the item, and the derive group and the inert
attributes then apply to the result. The check runs at the invocation, before
any macro executes. A second expanding attribute would need its
own replacement, and there is no defined order in which two replacements compose.\n\nCombine the two behaviors into one macro, or move one of them to a derive: a
`@derive(A, B)` group appends instead of replacing, and it composes.",
};

/// A helper attribute is written where its declaration does not cover it.
///
/// A helper declared as `helper(skip, rename)` belongs on a member — a field or a
/// variant. A helper declared as `helper(@rename_all)` belongs on the annotated
/// item. Writing one in the other position would put metadata where the macro
/// does not read it.
pub const E2319: ErrorCode = ErrorCode {
    code: "E2319",
    title: "helper attribute in the wrong position",
    explanation: "\
A helper attribute is declared for a position: `helper(skip, rename)` claims
those names on the target's fields and variants, while `helper(@rename_all)`
claims them on the annotated item itself. The pass removes and exposes a helper
only where its declaration covers it, so a helper written in the other position
would silently do nothing.\n\nWrite the helper on the position its declaration names, or change the
declaration to claim the other position. The diagnostic shows the declaration
that owns the name.",
};

/// The macro panicked during expansion.
///
/// A panic in a macro body is a diagnostic, not a compiler crash: the VM stops
/// the expansion, reports the panic message and the macro frames that led to it,
/// and the compilation continues with a failed expansion.
pub const E2320: ErrorCode = ErrorCode {
    code: "E2320",
    title: "the macro panicked",
    explanation: "\
A macro body is ordinary Seal code, so a panic inside it is a panic inside the
compiler's interpreter during execution. The VM catches it, reports the panic value with the
frames that led to it — each with the macro source span — and treats the
expansion as failed. The compiler itself does not unwind, and the rest of the
crate is still checked.\n\nHandle the error in the macro and return `Outcome::fail` with a diagnostic, so
the user sees a message about the invocation instead of a panic. If the panic
comes from code the macro called, that code is the place to fix.",
};

/// The step budget was exhausted during expansion.
///
/// Steps are the interpreter's unit of work. The default is ten million per
/// expansion chain and the language ceiling is one hundred million; a macro can
/// raise its budget up to the ceiling with `budget(steps = ...)`.
pub const E2321: ErrorCode = ErrorCode {
    code: "E2321",
    title: "step budget exhausted",
    explanation: "\
During execution, every operation the macro body performs costs steps: a statement, a call, a
field access, a comparison. The budget bounds the work one expansion chain may
do, so a mistake in a macro cannot turn a build into an unbounded computation.
The default is generous for real macros; reaching it usually means a loop whose
termination condition is wrong.\n\nInspect the macro for a loop that does not make progress, or raise the budget
with `@supermacro(budget(steps = ...))` up to the language ceiling. The
capability does not change the host's own limits.",
};

/// The heap budget was exhausted during expansion.
///
/// Each expansion chain has a heap budget for the values it builds. The default is
/// 256 MiB and the ceiling is 1 GiB; the arena refuses an allocation that would
/// exceed the chain's budget instead of exhausting the compiler process.
pub const E2322: ErrorCode = ErrorCode {
    code: "E2322",
    title: "heap budget exhausted",
    explanation: "\
During execution, a macro runs inside a bounded arena: `Box`, `Vec`, `String`, and any allocator
built on the four allocator symbols allocate from it, and the chain that asked
for the expansion is charged for what it holds. The default budget is 256 MiB
per chain and the ceiling is 1 GiB, raised with `budget(heap_bytes = ...)`.\n\nBuilding a large intermediate value — a token stream for every field, a map for
every name — is the usual cause. Process the input incrementally, or raise the
budget if the macro genuinely needs the space. This code is about the logical
charge of one chain; a machine that cannot provide the memory at all is E2335.",
};

/// The VM call depth was exhausted during expansion.
///
/// The interpreter bounds the number of active frames, so a recursive macro
/// helper cannot exhaust the compiler's own stack. The limit is part of the
/// language, not of the machine.
pub const E2323: ErrorCode = ErrorCode {
    code: "E2323",
    title: "VM call depth exhausted",
    explanation: "\
During execution, calls in a macro body run on the compiler's interpreter, which bounds how many
frames can be active at once. The limit exists so recursion inside a macro
becomes a diagnostic instead of a stack overflow in the compiler process, and it
is the same on every machine.\n\nRewrite the recursion as a loop over an explicit `Vec` work list. Recursion whose
input shrinks is still bounded by the same limit, so a large input may need the
iterative form even when the recursion terminates.",
};

/// The emitted-token budget was exhausted during expansion.
///
/// One expansion chain may emit at most one million tokens. The limit bounds the
/// amount of code a macro can generate, so a mistake in a repetition cannot
/// produce an unbounded program.
pub const E2324: ErrorCode = ErrorCode {
    code: "E2324",
    title: "emitted-token budget exhausted",
    explanation: "\
During execution, the tokens an expansion produces are parsed and lowered like source code, so
producing them costs time and memory. A chain may emit one million tokens; the
limit is checked before the tokens are added, so the expansion stops with a
diagnostic instead of producing a partial program.\n\nCheck the repetition that produces the tokens: a nested `#(...)*` over the wrong
collection, or a quote template repeated per token instead of per field, is the
usual cause. Reduce what the macro emits, not the budget; the limit is a
language constant with no attribute to raise it.",
};

/// The host-call budget was exhausted during expansion.
///
/// Calls into the compiler's token, span, syntax, and query operations are
/// counted. The limit is one million per expansion chain, which is far above a
/// real macro's needs and low enough that a loop calling into the host cannot run
/// forever.
pub const E2325: ErrorCode = ErrorCode {
    code: "E2325",
    title: "host-call budget exhausted",
    explanation: "\
During execution, every operation that crosses from the macro into the compiler — reading a token,
asking for a layout, recording a diagnostic — is a host call, and the chain pays
for each one. The budget exists because those calls are where a macro can
multiply work: a loop that asks the host for one token at a time can be far more
expensive than the same loop over a local stream.\n\nBatch the accesses: read the `TokenStream` once, index it locally, and query the
compiler for the facts you need instead of per token. One million calls per chain
is the language limit.",
};

/// The nested-expansion limit, the per-chain expansion count, or the watchdog.
///
/// A chain of expansions is bounded in depth and in size: 128 nested levels and
/// 4 096 expansions per chain. The same code also reports the CI watchdog, which
/// is a tool guard on wall-clock time, not a language rule.
pub const E2326: ErrorCode = ErrorCode {
    code: "E2326",
    title: "expansion chain limit exceeded",
    explanation: "\
During execution, a chain of expansions is bounded in two dimensions: nesting depth (128) and the
number of expansions in one chain (4 096). Both limits are per chain, so a macro
cannot avoid them by spreading work across siblings, and both are language
constants that do not depend on the machine.\n\nThe same code reports the CI watchdog: a build that exceeds the configured wall
clock is aborted with this diagnostic, with a note that the guard is a tool
limit rather than a language rule, and that the same program may compile on a
faster machine. A direct self-expansion with the same input is `E2315`; reduce
the chain, or reduce the work per expansion.",
};

/// A handle from a finished expansion was used.
///
/// Handles name objects inside one invocation: tokens, streams, syntax nodes,
/// declarations. They are valid only while that invocation runs, and the table is
/// dropped when it finishes, so a handle cannot silently refer to another
/// expansion's object.
pub const E2327: ErrorCode = ErrorCode {
    code: "E2327",
    title: "handle used after its expansion finished",
    explanation: "\
Tokens, streams, syntax nodes, and declarations cross the host boundary as
handles into a per-invocation table. The table is part of the invocation: when
the macro returns, its handles stop being meaningful, and a later expansion that
reused the number would otherwise read an unrelated object. The kernel checks
the generation stored with each slot and reports a stale handle instead.\n\nKeep handles local to the invocation that received them. A value that must
outlive the invocation is tokens, not a handle: return `TokenStream` values in
the expansion's output, which the driver copies before the table is dropped.",
};

/// A handle is invalid, an operation is unknown, or a grant was forged.
///
/// The kernel validates every handle index, every operation name and arity, and
/// the grant that authorizes a capability. A failure here means the boundary was
/// crossed with a value the compiler did not produce.
pub const E2328: ErrorCode = ErrorCode {
    code: "E2328",
    title: "invalid handle, operation, or grant",
    explanation: "\
The host boundary is a checked interface, not a loose collection of pointers.
Every handle is an index into a table the compiler owns, every operation has a
name, an arity, and argument kinds the compiler knows, and every capability is
backed by a grant the invocation received. A value that does not fit one of those
shapes is rejected at the boundary.\n\nPass only handles the API returned to you, call only declared operations, and do
not construct grants yourself; a `Span` or a `TokenStream` from the API is a
handle, a number you made up is not. This code is the kernel's defense in depth: a
normal macro should never be able to produce it.",
};

/// The macro performed an operation the interpreter does not support.
///
/// The VM is a deterministic interpreter, not a native process. An invalid
/// memory access, an unsupported intrinsic, or a broken internal invariant is a
/// runtime-checked fault with a backtrace; it is never undefined behavior.
pub const E2329: ErrorCode = ErrorCode {
    code: "E2329",
    title: "VM fault",
    explanation: "\
During execution, pointers inside a macro are handles into the VM's arena, and every dereference,
slice, and write is checked against the region's bounds, alignment, and
liveness. An access that would be undefined behavior in a native program is
instead a fault with the frame that performed it, so a buggy macro cannot corrupt
the compiler.\n\nIf the fault is an out-of-bounds `Vec` index or a use-after-free access, fix the
macro. If the
message says an operation is unsupported, it is a gap in the interpreter and
should be reported with the backtrace; the compiler never skips an operation
silently.",
};

/// The emitted tokens do not parse in the invocation's grammar.
///
/// The driver parses an expansion's output with the same parser that reads source
/// code, in the grammar of the macro's mode. A failure is reported at the token
/// that broke the grammar, with the parser's own expectation.
pub const E2330: ErrorCode = ErrorCode {
    code: "E2330",
    title: "emitted tokens do not parse",
    explanation: "\
During emission, an expansion produces tokens, not an abstract syntax tree: after the macro
returns, the driver parses them exactly as it would parse source code, in the
grammar of the macro's mode (`Expr`, `Item`, `Stmt`, `Ty`, or `Pat`). Emitting a
statement where an expression is required, or a half-written item, fails here
rather than becoming a malformed tree.\n\nCheck what `quote!` produced and what the splices contain. Building a fragment by
concatenating strings is the usual source of a stray comma or an unbalanced
delimiter; the parser's diagnostic points at the token that did not fit.",
};

/// The expansion emits a declaration the position forbids.
///
/// A macro may generate items, implementations, and macros inside the invoking
/// module, but not a module declaration, another `@supermacro` definition, or an
/// implementation outside the declaring package. Each would change a structure
/// the compiler builds before expansion.
pub const E2331: ErrorCode = ErrorCode {
    code: "E2331",
    title: "expansion emits a forbidden declaration",
    explanation: "\
During emission, the module tree, the macro table, and the set of implementable
types are already built, before bodies are lowered, so a generated declaration that would change one of
them cannot be placed. Three cases are rejected: a generated `module`, because
the module tree has no id for it; a generated `@supermacro`, because the
definition pass has already run; and an `impl` outside the declaring package,
because coherence is not global.\n\nGenerate items, implementations of types in this package, and ordinary macros
inside the invoking module. Declare the module in source and generate its items
from the call.",
};

/// A generated top-level name duplicates another name.
///
/// The expansion's declarations are committed to the invoking module, where they
/// meet the source items and the declarations of other expansions. A duplicate
/// would make one definition shadow the other depending on order, so it is
/// reported at the token that produced the name.
pub const E2332: ErrorCode = ErrorCode {
    code: "E2332",
    title: "generated name duplicates another name",
    explanation: "\
During emission, generated items are ordinary items once committed: they join their module's
namespace next to the source items and the items other expansions produced. Two
definitions with one name in one namespace would make the meaning depend on
which was committed first, so the compiler rejects the duplicate and points at
the token that produced it.\n\nMake the name unique, derive it from a capture with `#name` so each invocation
produces its own name, or let hygiene hide it: a name written literally in a template is
private to the expansion and cannot collide with the caller's items.",
};

/// A generated public name is not caller-visible.
///
/// A name introduced literally by a template belongs to the expansion's scopes,
/// so code outside the macro cannot spell it. A `public` or `internal` generated
/// declaration with such a name is unreachable from its own module.
pub const E2333: ErrorCode = ErrorCode {
    code: "E2333",
    title: "a generated public name is not caller-visible",
    explanation: "\
During emission, hygiene cuts both ways: a name written literally in a `quote!` template carries
the macro's definition scopes and an introduction scope, so it is invisible
alongside the call. That is what keeps generated helpers private. But an item
declared `public` or `internal` is meant to be reached from outside, and a
hygienic name defeats its own visibility.\n\nBuild the name from a capture (`#name`) or with the caller's context, so the
declaration can be spelled where it is visible, or make the declaration private
to the expansion.",
};

/// A derive group has no unique target after the attribute pass.
///
/// Each derive in a group binds to the item it was written on, identified by the
/// item's span. If the custom attribute removed the item, rebuilt it from parts,
/// or emitted it twice, no single target carries every derive, and the compiler
/// reports the group instead of silently skipping a derive.
pub const E2334: ErrorCode = ErrorCode {
    code: "E2334",
    title: "derive group has no unique target",
    explanation: "\
During emission, a derive group applies to the item after the custom attribute has run. Each
derive binds to that item by its span, so the group survives an attribute that
edited the item in place. It does not survive an attribute that removed the
item, rebuilt it from parts (a new span), or emitted it twice: there is then no
single target every derive belongs to, and quietly dropping one would hide the
mistake.\n\nKeep the target's identity stable: re-emit it once (`Decl` printing is
byte-identical), unchanged except for what the attribute was asked to do. If the attribute must remove the item, remove the
derive group with it instead of leaving derives behind.",
};

/// The compiler could not provide the physical memory for an expansion.
///
/// This is a tool guard, not a language rule. The macro asked for a logical heap
/// its budget allows; the machine, under the current concurrency, could not
/// provide that much memory even for one chain.
pub const E2335: ErrorCode = ErrorCode {
    code: "E2335",
    title: "the compiler could not provide memory for an expansion",
    explanation: "\
Heap accounting separates three quantities: the logical charge of one chain,
the physical memory of the compiler process, and the bytes retained by cached
expansions. The language bounds the first (E2322). This code reports the
environment: even a single chain could not be given the memory its declared
budget allows, because the machine or its limit does not have it.\n\nThis is a tool guard, not a language rule: the same program is accepted on a
machine with enough memory, and the diagnostic says so. Free memory, reduce the
compiler's concurrency, or raise `M_phys`. It is never reported as
E2322, which means the macro asked for more than the language allows.",
};

/// An invocation does not match the macro's declared call-site signature.
///
/// A `@supermacro` declaration may state the shape of a call with
/// `signature(...)`. The compiler matches the tokens a call passes against that
/// list before the macro runs, so a call that writes a different shape is
/// refused at the token that broke it, and nothing is evaluated.
pub const E2336: ErrorCode = ErrorCode {
    code: "E2336",
    title: "the invocation does not match the declared signature",
    explanation: "\
A macro may declare its call-site signature, and the declaration is the
contract: `signature(message: str, args: expr*)` states that a call writes one
string literal and then any number of expressions. The check reads tokens only
- it does not parse an expression, resolve a type, or run the macro - so an
invocation that does not match is refused before the body starts and costs
nothing.\n\nA parameter written with `*` accepts zero or more comma-separated values of its
kind, and `?` accepts zero or one. The diagnostic names the parameter and the
shape it expects, points at the token that broke the shape, and repeats the
declared signature. Fix the call, or - when the declaration is the side that is
wrong - change the signature on the macro's declaration.",
};

/// A syntax context was used after its session ended.
///
/// A context is interned in the session that created it: the scopes, the marks,
/// and the definition sites live in one compilation. A context that outlives its
/// session would point into a table that no longer exists.
pub const E2340: ErrorCode = ErrorCode {
    code: "E2340",
    title: "syntax context used after its session ended",
    explanation: "\
Hygiene needs a table: a context is an interned set of scopes, and the scopes
refer to definition sites, marks, and source files of one compilation. A context
that outlives the session that created it names entries that no longer exist, so
the resolver checks the session and refuses it instead of resolving to whatever
reused the index.\n\nBuild contexts from the running invocation (`context_call_site`,
`context_fresh`, `token_context`, and the other `context.*` operations), and
rebuild anything cached across sessions. Expansion reports, virtual documents,
and IDE data keep the reported id and the token text, not a live context handle.",
};

/// Two bindings are equally good candidates for one reference.
///
/// Resolution keeps the bindings whose introduction scopes are a subset of the
/// reference's scopes and takes the maximal ones. A single maximal binding wins;
/// two bindings with equal scopes shadow by rib order; two maximal but
/// incomparable bindings are ambiguous.
pub const E2341: ErrorCode = ErrorCode {
    code: "E2341",
    title: "ambiguous reference between two bindings",
    explanation: "\
In hygiene, a name resolves against the scopes a reference can see. When more than one
binding matches, the compiler keeps the maximal ones — the bindings whose scopes
contain every other candidate's — and uses the innermost. Two candidates with the
same scopes are ordinary shadowing: the later binding in the same rib wins. Two
maximal candidates whose scope sets are incomparable are genuinely ambiguous,
because neither is more specific.\n\nImport or qualify one of them (`use ... as ...`), or rename one binding. The diagnostic lists both
declarations and the reference that could not choose between them.",
};

/// Two syntax contexts from different definition sites were joined.
///
/// A context names the scopes a token resolves in. Joining contexts that share a
/// definition site is how a macro builds a temporary that both a template name
/// and a captured name can read. Joining contexts from different definition
/// sites would make one unqualified name reach two modules, and a joined token
/// has no qualification left to disambiguate it.
pub const E2342: ErrorCode = ErrorCode {
    code: "E2342",
    title: "contexts from different definition sites cannot be joined",
    explanation: "\
Hygiene needs one definition-site family per join. A context carries the scopes of
the definition it was built beside. Two contexts
with the same definition sites describe bindings in one module; their join is a
single context, and a reference carrying it sees the union of their scopes. Two
contexts with different definition sites describe bindings in different modules,
so their join would make an unqualified name match a binding in each module with
no way to choose.\n\nJoin contexts built from the same macro invocation, or import the name instead
of joining across invocations. The diagnostic points at the `join` call.",
};

/// The invoking package's policy denies a capability the macro declares.
///
/// A macro declares the capabilities it uses, and the invoking package decides
/// what it grants. Registry dependencies are denied by default; a workspace
/// package grants what its `[macro-policy]` allows.
pub const E2350: ErrorCode = ErrorCode {
    code: "E2350",
    title: "capability denied by package policy",
    explanation: "\
Capabilities are declared by the macro and granted by the package that invokes
it. The default is least authority: a workspace package grants the declared
capabilities it lists, and a registry dependency is denied unless the workspace
opts in. A denial stops the invocation before the VM runs, so a denied macro
performs no work.\n\nGrant the capability in the invoking package's `[macro-policy]`, or stop using
the macro that needs it. The diagnostic names the capability and the policy line
that denied it, and `seal macros audit` shows the whole surface.",
};

/// The kernel denied a capability at dispatch.
///
/// Every host call re-checks the grant against the current policy, so an
/// expansion cached under an earlier policy cannot keep an authority the package
/// has since removed. This is the second of the two capability checks.
pub const E2351: ErrorCode = ErrorCode {
    code: "E2351",
    title: "capability denied at dispatch",
    explanation: "\
The kernel checks capabilities twice: when the definition is compiled, so a missing
declaration is a definition error, and again when a host operation is dispatched,
so a cached expansion cannot outlive a policy change. A denial here means the
grant the invocation received does not cover the operation it is calling.\n\nGrant the capability in `[macro-policy]`, or remove the call. Reaching this code
from a macro that declares the capability correctly is an inconsistency in the
policy the compiler applied and should be reported with the invocation.",
};

/// A definition or a query would need an expansion that is already running.
///
/// Cycle detection is a path, not a check over a pair: a definition is compiled
/// together with the bodies it calls, so a body that invokes the definition
/// closes the path at the definition; a query carries its ancestor chain, so a
/// question whose answer needs an expansion already running is caught before the
/// worker blocks. A cycle is reported with both ends named, never answered
/// partially.
pub const E2360: ErrorCode = ErrorCode {
    code: "E2360",
    title: "an expansion cycle",
    explanation: "\
An expansion can ask for work whose answer needs another expansion, and that
expansion can ask for the first. A definition is compiled with the bodies of the
functions, methods, and helpers it calls, so a helper that invokes the definition
that reached it closes a cycle; a query carries the chain of expansions it
depends on, and the compiler checks the wait-for graph before a worker blocks on
another. Either way the cycle is reported with both ends named.\n\nNo partial answer is produced: the expansion that closes the cycle fails and the
others report their own result. Break the cycle by removing the dependency
between the two items, by moving the helper out of the code the definition calls,
or by passing the information as an argument instead of asking the compiler for
it. A direct self-expansion with the same input is `E2315`; this code covers
every cycle that crosses a definition unit or a query.",
};

/// A query needs a phase that has not run yet.
///
/// Expansion runs during lowering, before type checking, MIR, and later phases.
/// A macro that asks for a fact those phases produce cannot be answered at that
/// point, and the compiler says so instead of returning a placeholder.
pub const E2361: ErrorCode = ErrorCode {
    code: "E2361",
    title: "query needs a phase that has not run",
    explanation: "\
A macro expands while the package is being lowered, so declarations, signatures,
and aggregates exist, but anything later — inferred expression types, MIR,
layouts that depend on monomorphization, borrow information — does not yet. A
query for such a fact has no answer at expansion time.\n\nRestructure the macro to ask for facts that exist at its phase — `fields_of`
and `layout_of` are available, inferred expression types are not — or move the
work to a part of the program that runs later. If the query is for something the
design says expansion can see, the phase order is wrong and should be reported
with the query name.",
};

/// A query's target does not exist or is ambiguous.
///
/// The query names a definition the macro received or a path it wrote. A target
/// that was removed, renamed, or resolves to more than one definition cannot
/// answer, and the diagnostic lists the candidates when there are several.
pub const E2362: ErrorCode = ErrorCode {
    code: "E2362",
    title: "query target does not exist or is ambiguous",
    explanation: "\
A semantic query answers about a definition or a path: its type, its layout, its
fields, its methods, whether a type implements a trait. The target must name one
definition the current package can see. When it names none — removed, renamed, or
never there — or more than one — a path a glob import made ambiguous — there is
no single answer.\n\nPass the `Def` handle the API gave you instead of reconstructing a path, or
qualify the path so it names one definition. The diagnostic lists the candidates
it found when the target is ambiguous.",
};

/// Every registered code, in allocation order.
pub static ALL: &[ErrorCode] = &[
    E0001, E0002, E0003, E0004, E0005, E0006, E0007, E0008, E0009, E0010, E0011, E0012, E0013,
    E1001, E1002, E1003, E1004, E1005, E1006, E1007, E1008, E1009, E1010, E1011, E1012, E1013,
    E1014, E1015, E1016, E1017, E1018, E1019, E1020, E1021, E1022, E1023, E2001, E2002, E2003,
    E2004, E2005, E2006, E2007, E2008, E2009, E2010, E2011, E2012, E2013, E2014, E2015, E2016,
    E2017, E2018, E2019, E2020, E2021, E2022, E2023, E2024, E2025, E2026, E2027, E2028, E2029,
    E2030, E2031, E2032, E2033, E2034, E2035, E2036, E2037, E2038, E2039, E2040, E2041, E2042,
    E2043, E2044, E2045, E2046, E2047, E2048, E2049, E2050, E2051, E2052, E2053, E2054, E2055,
    E2056, E2057, E2058, E2059, E2060, E2061, E2062, E2063, E2064, E2065, E2066, E2067, E2068,
    E2069, E2070, E2071, E2072, E2073, E2074, E2075, E2076, E2077, E2078, E2079, E2080, E2081,
    E2082, E2083, E2084, E2085, E2086, E2087, E2088, E2089, E2090, E2091, E2092, E2093, E2094,
    E2095, E2096, E2097, E2098, E2099, E2100, E2101, E2102, E2103, E2104, E2105, E2106, E2107,
    E2108, E2109, E2110, E2111, E2112, E2114, E2115, E2116, E2117, E2118, E2119, E2120, E2121,
    E2122, E2123, E2124, E2125, E2126, E2127, E2128, E2200, E2201, E2202, E2203, E2204, E2205,
    E2206, E2207, E2208, E2209, E2210, E2220, E2221, E2222, E2223, E2224, E2225, E2226, E2228,
    E2240, E2241, E2242, E2243, E2300, E2301, E2302, E2303, E2307, E2308, E2309, E2311, E2312,
    E2314, E2315, E2316, E2317, E2318, E2319, E2320, E2321, E2322, E2323, E2324, E2325, E2326,
    E2327, E2328, E2329, E2330, E2331, E2332, E2333, E2334, E2335, E2340, E2341, E2342, E2350,
    E2351, E2360, E2361, E2362, E3001, E3002, E3003, E3004, E3005, E3006, E3007, E3008, E3009,
    E3010, E3011, E3012, E3013, E3014, E3015, E3016, E3017, E3018, E3019, E3020, E3021, E3022,
    E3023, E3024, E3025, E3026, E3027, E3028, E3029, E3030, E3031, E3032, E3033, E3034, E3035,
    E3036, E3037, E3038, E3039, E3040, E3041, E3042, E3043, E3044, E3045, E3046, E3047, E3048,
    E3049, E3050, E3051, E3052, E3053, E3054, E3055, E3056, E3057, E3058, E3059, E3060, E3062,
    E3063, E3064, E3065, E3066, E3067, E3068, E3069, E3070, E3071, E3072, E3073, E3074, E3075,
    E3076, E3077, E3078, E3080, E3081, E3082, E3083, E3084, E3085, E3086, E3087, E3088, E3089,
    E3090, E3091, E3092, E3093, E3094, E3095, E3096, E3097, E3098, E3099, E3100, E3101, E3102,
    E3103, E3104, E3105, E3106, E3107, E3108, E3109, E3110, E3111, E3112, E3113, E3114, E3115,
    E3116, E3117, E3118, E3119, E3120, E3121, E3122, E3123, E3124, E3125, E3126, E3127, E3128,
    E3129, E3130, E3131, E3132, E3133, E3134, E3135, E3136, E3137, E3138, E3139, E3140, E3141,
    E3142, E3143, E3144, E3145, E3146, E3147, E3148, E3149, E3150, E3151, E3152, E3153, E3154,
    E3155, E3156, E3157, E3158, E3159, E3160, E3161, E3162, E3163, E3164, E3165, E4001, E4002,
    E4003, E4004, E4005, E4006, E4007, E4008, E4009, E4010, E4011, E4012, E4013, E4014, E4015,
    E4016, E4017, E4018, E4019, E4020, E4021, E4022, E4023, E4024, E4025, E4026, E4027, E4028,
    E4030, E4031, E4032, E4033, E4034, E4035, E4036, E4037, E4038, E5001, E5002, E5003, E5004,
    E5005, E5006, E5007, E5008, E5009, E5010, E5011, E5012, E5013, E5014, E5015, E5016, E5017,
    E5018, E5019, E5020, E5021, E5022, E6001, E6002, E6003, E6004, E6005, E7001, E7002, E7003,
    E7004, E7005, E7006, E7007, E7008, E7009, E8001, E8002, E8003, E8004, E8005, E8006, E8007,
    E8008, E8009, E8010, E8011, E8012, E8013, E8014, E8020, E8021, E8022, E8023, E8024, E8025,
    E8026, E8027, E8028, E8029, E8030, E8031, E8032, E8033, E8034, E8035, E8036, E8037, E8038,
    E8039, E8040, E8041, E8042, E8043, E8044, E8045, E8046, E8047, E8060, E8061, E8062, E8070,
    E8080, E8081, E8082, E8083, E8084, E8085, E8086, E8087, E8088, E8089, E8090, E8091, E8092,
    E8093, E8094, E8095, E8096, E8097, E8098, E8099, E8100, E8101, E8102, E8103, E8104, E8105,
    E8106, E8107, E8108, E8109, E8110, E8111, E8112, E8120, E8121, E8122, E8123, E8124, E8125,
    E8126, E8127, E8128, E8129, E8130, E8131, E8132, E8133, E8134, E8135, E8136, E8137, E8138,
    E8139, E8140, E8141, E9001, E9002,
];

/// Looks up a code by its text, for example `E0001`.
pub fn lookup(code: &str) -> Option<&'static ErrorCode> {
    ALL.iter().find(|entry| entry.code == code)
}

/// Renders the `sealc explain` output for a code.
pub fn explain(code: &str) -> Option<String> {
    let entry = lookup(code)?;
    Some(format!(
        "{code}: {}\n\n{}\n",
        entry.title(),
        entry.explanation()
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{
        ALL, E0001, E0002, E0003, E0012, E1001, E1009, E2119, E2120, E2121, E2122, E2123, E9001,
        E9002, explain, lookup,
    };

    #[test]
    fn codes_are_unique_and_well_formed() {
        let mut seen = BTreeSet::new();
        for entry in ALL {
            let code = entry.code();
            assert!(seen.insert(code), "duplicate code {code}");
            assert_eq!(code.len(), 5, "code {code} must have five characters");
            assert!(
                code.starts_with('E'),
                "error codes start with E, got {code}"
            );
            assert!(
                code[1..]
                    .chars()
                    .all(|character| character.is_ascii_digit()),
                "code {code} must end with four digits"
            );
            assert!(!entry.title().is_empty(), "code {code} has no title");
            assert!(
                entry.explanation().len() > 40,
                "code {code} needs a real explanation"
            );
            // The registry's format contract must match the diagnostics crate.
            assert_eq!(entry.diag_code().as_str(), code);
        }
    }

    #[test]
    fn attribute_codes_explain_the_contract() {
        for code in [E2119, E2120, E2121, E2122, E2123] {
            let explanation = explain(code.code()).expect("the attribute code is registered");
            assert!(explanation.contains("attribute"), "code {}", code.code());
        }
        assert!(E2122.explanation().contains("twice"));
        assert!(E2123.title().contains("conflicting"));
    }

    #[test]
    fn lookup_finds_registered_codes() {
        assert_eq!(
            lookup("E0001").map(|entry| entry.title()),
            Some(E0001.title())
        );
        assert_eq!(
            lookup("E9002").map(|entry| entry.title()),
            Some(E9002.title())
        );
        assert!(lookup("E0000").is_none());
        assert!(lookup("e0001").is_none());
    }

    #[test]
    fn explain_renders_title_and_body() {
        let output = explain("E0003").expect("code exists");
        assert!(output.starts_with("E0003: could not read source file"));
        assert!(output.contains("permission"));
        assert!(explain("E7777").is_none());
    }

    #[test]
    fn type_alias_codes_explain_their_contract() {
        let cases = [
            ("E2095", &["transparent", "never terminate", "pointer"][..]),
            ("E2096", &["bound", "generic struct", "rejects"][..]),
            ("E2097", &["constructor", "fields", "nominal"][..]),
            (
                "E3107",
                &["public alias", "outside the package", "internal"][..],
            ),
        ];
        for (code, fragments) in cases {
            let entry = lookup(code).expect("the code is registered");
            for fragment in fragments {
                assert!(
                    entry.explanation().contains(fragment),
                    "{code} explanation is missing {fragment:?}"
                );
            }
        }
    }

    #[test]
    fn sized_codes_explain_the_bound_contract() {
        let cases = [
            ("E2098", &["?Sized", "twice", "stronger requirement"][..]),
            (
                "E2099",
                &["generic type parameter", "?Copy", "Sized<T>"][..],
            ),
            (
                "E3108",
                &["relaxed parameter", "thin", "concrete argument"][..],
            ),
        ];
        for (code, fragments) in cases {
            let entry = lookup(code).expect("the code is registered");
            for fragment in fragments {
                assert!(
                    entry.explanation().contains(fragment),
                    "{code} explanation is missing {fragment:?}"
                );
            }
        }
    }

    #[test]
    fn union_codes_explain_the_active_field_contract() {
        let cases = [
            ("E1015", &["C union", "pointer", "untagged"][..]),
            ("E2110", &["no fields", "largest field", "at least one"][..]),
            (
                "E2111",
                &["same offset", "exactly one field", "active field"][..],
            ),
            (
                "E2112",
                &["no tag", "destructor", "`Copy`", "own `Drop`"][..],
            ),
            (
                "E2114",
                &["implements `Drop`", "whole union", "`unsafe`"][..],
            ),
            (
                "E2115",
                &["exactly one named field", "positional form", "`..`"][..],
            ),
            (
                "E3110",
                &["active field", "`unsafe { ... }`", "uninitialized"][..],
            ),
            ("E4037", &["no tag", "`unsafe`", "constant"][..]),
        ];
        for (code, fragments) in cases {
            let entry = lookup(code).expect("the union code is registered");
            for fragment in fragments {
                assert!(
                    entry.explanation().contains(fragment),
                    "{code} explanation is missing {fragment:?}"
                );
            }
        }
    }

    #[test]
    fn the_dropless_wrapper_code_explains_the_rule() {
        let entry = lookup("E2116").expect("the dropless-wrapper code is registered");
        for fragment in ["ManuallyDrop", "never run", "into_inner"] {
            assert!(
                entry.explanation().contains(fragment),
                "E2116 explanation is missing {fragment:?}"
            );
        }
    }

    #[test]
    fn owned_view_codes_explain_the_owner_contract() {
        let cases = [
            (
                "E3106",
                &[
                    "initialized owner place",
                    "checked reference dereference",
                    "raw dereference",
                ][..],
            ),
            ("E4035", &["runtime function", "loan"][..]),
            ("E5004", &["owned_view", "local"][..]),
        ];
        for (code, fragments) in cases {
            let entry = lookup(code).expect("the code is registered");
            for fragment in fragments {
                assert!(
                    entry.explanation().contains(fragment),
                    "{code} explanation is missing {fragment:?}"
                );
            }
        }
    }

    #[test]
    fn raw_view_codes_explain_the_contract() {
        let cases = [
            (
                "E3109",
                &["raw pointer", "without attaching an owner loan", "non-null"][..],
            ),
            ("E4036", &["runtime unsafe contract", "raw pointer"][..]),
        ];
        for (code, fragments) in cases {
            let entry = lookup(code).expect("the code is registered");
            for fragment in fragments {
                assert!(
                    entry.explanation().contains(fragment),
                    "{code} explanation is missing {fragment:?}"
                );
            }
        }
    }

    #[test]
    fn trait_object_codes_have_explanations() {
        for (code, fragment) in [
            ("E2065", "needs a finite vtable"),
            ("E3046", "cannot choose between several"),
            ("E3047", "reference kind is preserved"),
            ("E3048", "primitive numeric types only"),
            ("E3049", "no numeric-bound trait"),
            ("E7005", "missing entry"),
            ("E7006", "vtable collection limit"),
        ] {
            let entry = lookup(code).expect("trait-object code is registered");
            assert!(
                entry.explanation().contains(fragment),
                "{code} explanation is missing {fragment:?}"
            );
        }
    }

    #[test]
    fn protocol_codes_have_explanations() {
        for (code, fragment) in [
            ("E3021", "custom `Index"),
            ("E3035", "directly uses the fallback"),
            ("E3050", "does not guess"),
            ("E3051", "cannot call"),
            ("E3052", "does not choose one"),
            ("E3053", "does not guess"),
            ("E3054", "does not grant write access"),
            ("E3055", "remains unresolved"),
        ] {
            let entry = lookup(code).expect("protocol code is registered");
            assert!(
                entry.explanation().contains(fragment),
                "{code} explanation is missing {fragment:?}"
            );
        }
    }

    #[test]
    fn global_data_codes_have_explanations() {
        for (code, fragment) in [
            ("E1012", "always states its type"),
            ("E1013", "modifier of `static`"),
            (
                "E1014",
                "may also be a declaration statement inside a block",
            ),
            ("E2068", "bindings share one value namespace"),
            ("E3056", "one allocation whose size"),
            ("E3057", "inlined wherever it is used"),
            ("E3058", "move storage that other code"),
            ("E3059", "Only `static mut` is writable"),
            ("E3060", "exactly one value for the whole program"),
            ("E3062", "no mutable memory to hand out"),
            ("E3063", "inside an `unsafe { ... }` block"),
            ("E3064", "not a requirement a generic function can ask for"),
            ("E3065", "not part of the callable interface"),
            ("E3066", "selected from the concrete declaration"),
            ("E3067", "at most one destructor"),
            ("E3068", "duplicated by assignment"),
            ("E3069", "no scope to leave"),
            ("E3070", "records that the programmer"),
            ("E3071", "no call site where that contract"),
            ("E3072", "outside any `unsafe` block"),
            ("E3073", "no Seal caller exists"),
            ("E3074", "explicit `as` cast"),
            ("E3075", "carries a static permission"),
            ("E3076", "whole type declaration"),
            ("E3077", "every field of every variant"),
            ("E3078", "no methods"),
            ("E4001", "fallback that names the item"),
            ("E4002", "dividing by zero"),
            ("E4003", "remainder operation is undefined"),
            ("E4004", "no representable result"),
            ("E4005", "outside that range has no element"),
            ("E4006", "must not be reversed"),
            ("E4007", "edges of the cycle"),
            ("E4008", "step budget"),
            ("E4009", "call-depth budget"),
            ("E4010", "bounded budget"),
            ("E4011", "must be marked `const func`"),
            ("E4012", "may be merged with identical values"),
            ("E4013", "that storage no longer exists"),
            ("E4014", "cannot observe mutable global storage"),
            ("E4015", "depend on evaluation order"),
            ("E4016", "vtable that only exists at runtime"),
            ("E4017", "protocol contract does not require it"),
            ("E4018", "every function it calls must also be `const func`"),
            ("E4019", "no mutable memory for a `*mut T`"),
            ("E4020", "when mutable global storage has no defined state"),
            ("E4021", "vtable built at runtime"),
            ("E4022", "fixed list of operations"),
            ("E4023", "must name an allocation that exists"),
            ("E4024", "monomorphization must collect"),
            ("E4025", "maximum representable size"),
            ("E4026", "does not yet have a defined state"),
            ("E4027", "which of the two cases"),
            ("E4028", "has no destructor is always allowed"),
            ("E4030", "chosen when the program is linked"),
            ("E4031", "immutable value tree"),
            ("E4032", "names an allocation whose bytes are known"),
            ("E5011", "cannot see across the call"),
            ("E5012", "reborrow the static where it is needed"),
            ("E5013", "directly or transitively"),
            ("E6004", "as an LLVM global"),
            ("E7007", "rather than emitting a null vtable"),
        ] {
            let entry = lookup(code).expect("global-data code is registered");
            let explanation = entry
                .explanation()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                explanation.contains(fragment),
                "{code} explanation is missing {fragment:?}"
            );
        }
    }

    #[test]
    fn codes_are_grouped_by_phase() {
        for code in [E0001, E0002, E0003, E0012] {
            assert_eq!(code.code()[1..2].parse::<u8>().expect("digit"), 0);
        }
        assert_eq!(E9001.code()[1..2].parse::<u8>().expect("digit"), 9);
        assert_eq!(E9002.code()[1..2].parse::<u8>().expect("digit"), 9);
    }

    #[test]
    fn parser_codes_are_contiguous() {
        let codes: Vec<&str> = ALL
            .iter()
            .map(|entry| entry.code())
            .filter(|code| code.starts_with("E10"))
            .collect();
        assert_eq!(
            codes,
            [
                "E1001", "E1002", "E1003", "E1004", "E1005", "E1006", "E1007", "E1008", "E1009",
                "E1010", "E1011", "E1012", "E1013", "E1014", "E1015", "E1016", "E1017", "E1018",
                "E1019", "E1020", "E1021", "E1022", "E1023",
            ]
        );
        assert_eq!(E1001.code()[1..2].parse::<u8>().expect("digit"), 1);
        assert_eq!(E1009.code()[1..2].parse::<u8>().expect("digit"), 1);
    }

    #[test]
    fn default_type_parameter_codes_explain_the_contract() {
        let entry = lookup("E3119").expect("the code is registered");
        for fragment in [
            "type default",
            "const default",
            "once any type or const parameter has a default",
            "every later",
            "Self",
            "break the cycle",
        ] {
            assert!(
                entry.explanation().contains(fragment),
                "E3119 explanation is missing {fragment:?}"
            );
        }

        let entry = lookup("E3120").expect("the code is registered");
        for fragment in ["?Sized", "Copy", "trait bound", "Self"] {
            assert!(
                entry.explanation().contains(fragment),
                "E3120 explanation is missing {fragment:?}"
            );
        }

        let entry = lookup("E3121").expect("the code is registered");
        for fragment in [
            "public surface",
            "consumer",
            "private or internal",
            "visibility",
        ] {
            assert!(
                entry.explanation().contains(fragment),
                "E3121 explanation is missing {fragment:?}"
            );
        }
    }

    #[test]
    fn const_method_codes_explain_the_contract() {
        let entry = lookup("E1016").expect("the code is registered");
        for fragment in [
            "inherent method",
            "trait",
            "constant evaluation",
            "Remove `const`",
        ] {
            assert!(
                entry.explanation().contains(fragment),
                "E1016 explanation is missing {fragment:?}"
            );
        }
    }

    #[test]
    fn name_resolution_codes_are_allocated_in_order() {
        let codes: Vec<&str> = ALL
            .iter()
            .map(|entry| entry.code())
            .filter(|code| code.starts_with("E2"))
            .collect();
        assert_eq!(
            codes,
            [
                "E2001", "E2002", "E2003", "E2004", "E2005", "E2006", "E2007", "E2008", "E2009",
                "E2010", "E2011", "E2012", "E2013", "E2014", "E2015", "E2016", "E2017", "E2018",
                "E2019", "E2020", "E2021", "E2022", "E2023", "E2024", "E2025", "E2026", "E2027",
                "E2028", "E2029", "E2030", "E2031", "E2032", "E2033", "E2034", "E2035", "E2036",
                "E2037", "E2038", "E2039", "E2040", "E2041", "E2042", "E2043", "E2044", "E2045",
                "E2046", "E2047", "E2048", "E2049", "E2050", "E2051", "E2052", "E2053", "E2054",
                "E2055", "E2056", "E2057", "E2058", "E2059", "E2060", "E2061", "E2062", "E2063",
                "E2064", "E2065", "E2066", "E2067", "E2068", "E2069", "E2070", "E2071", "E2072",
                "E2073", "E2074", "E2075", "E2076", "E2077", "E2078", "E2079", "E2080", "E2081",
                "E2082", "E2083", "E2084", "E2085", "E2086", "E2087", "E2088", "E2089", "E2090",
                "E2091", "E2092", "E2093", "E2094", "E2095", "E2096", "E2097", "E2098", "E2099",
                "E2100", "E2101", "E2102", "E2103", "E2104", "E2105", "E2106", "E2107", "E2108",
                "E2109", "E2110", "E2111", "E2112", "E2114", "E2115", "E2116", "E2117", "E2118",
                "E2119", "E2120", "E2121", "E2122", "E2123", "E2124", "E2125", "E2126", "E2127",
                "E2128", "E2200", "E2201", "E2202", "E2203", "E2204", "E2205", "E2206", "E2207",
                "E2208", "E2209", "E2210", "E2220", "E2221", "E2222", "E2223", "E2224", "E2225",
                "E2226", "E2228", "E2240", "E2241", "E2242", "E2243", "E2300", "E2301", "E2302",
                "E2303", "E2307", "E2308", "E2309", "E2311", "E2312", "E2314", "E2315", "E2316",
                "E2317", "E2318", "E2319", "E2320", "E2321", "E2322", "E2323", "E2324", "E2325",
                "E2326", "E2327", "E2328", "E2329", "E2330", "E2331", "E2332", "E2333", "E2334",
                "E2335", "E2340", "E2341", "E2342", "E2350", "E2351", "E2360", "E2361", "E2362",
            ]
        );
        // Module, API, and prelude codes are allocated in order. Codes are
        // never reused, so a later diagnostic receives the next free number.
    }

    #[test]
    fn type_checking_codes_are_contiguous() {
        let codes: Vec<&str> = ALL
            .iter()
            .map(|entry| entry.code())
            .filter(|code| code.starts_with("E3"))
            .collect();
        assert_eq!(
            codes,
            [
                "E3001", "E3002", "E3003", "E3004", "E3005", "E3006", "E3007", "E3008", "E3009",
                "E3010", "E3011", "E3012", "E3013", "E3014", "E3015", "E3016", "E3017", "E3018",
                "E3019", "E3020", "E3021", "E3022", "E3023", "E3024", "E3025", "E3026", "E3027",
                "E3028", "E3029", "E3030", "E3031", "E3032", "E3033", "E3034", "E3035", "E3036",
                "E3037", "E3038", "E3039", "E3040", "E3041", "E3042", "E3043", "E3044", "E3045",
                "E3046", "E3047", "E3048", "E3049", "E3050", "E3051", "E3052", "E3053", "E3054",
                "E3055", "E3056", "E3057", "E3058", "E3059", "E3060", "E3062", "E3063", "E3064",
                "E3065", "E3066", "E3067", "E3068", "E3069", "E3070", "E3071", "E3072", "E3073",
                "E3074", "E3075", "E3076", "E3077", "E3078", "E3080", "E3081", "E3082", "E3083",
                "E3084", "E3085", "E3086", "E3087", "E3088", "E3089", "E3090", "E3091", "E3092",
                "E3093", "E3094", "E3095", "E3096", "E3097", "E3098", "E3099", "E3100", "E3101",
                "E3102", "E3103", "E3104", "E3105", "E3106", "E3107", "E3108", "E3109", "E3110",
                "E3111", "E3112", "E3113", "E3114", "E3115", "E3116", "E3117", "E3118", "E3119",
                "E3120", "E3121", "E3122", "E3123", "E3124", "E3125", "E3126", "E3127", "E3128",
                "E3129", "E3130", "E3131", "E3132", "E3133", "E3134", "E3135", "E3136", "E3137",
                "E3138", "E3139", "E3140", "E3141", "E3142", "E3143", "E3144", "E3145", "E3146",
                "E3147", "E3148", "E3149", "E3150", "E3151", "E3152", "E3153", "E3154", "E3155",
                "E3156", "E3157", "E3158", "E3159", "E3160", "E3161", "E3162", "E3163", "E3164",
                "E3165",
            ]
        );
        // `E3061` stays unallocated: codes are never reused, so a gap is
        // cheaper than giving an unrelated diagnostic a number out of order.
        // The FFI block reserves `E3079` for a later phase.
        // Every acquired-region code is now allocated; only `E3079` remains a
        // gap.
    }

    #[test]
    fn ownership_codes_are_contiguous() {
        let codes: Vec<&str> = ALL
            .iter()
            .map(|entry| entry.code())
            .filter(|code| code.starts_with("E50"))
            .collect();
        assert_eq!(
            codes,
            [
                "E5001", "E5002", "E5003", "E5004", "E5005", "E5006", "E5007", "E5008", "E5009",
                "E5010", "E5011", "E5012", "E5013", "E5014", "E5015", "E5016", "E5017", "E5018",
                "E5019", "E5020", "E5021", "E5022"
            ]
        );
    }

    #[test]
    fn codegen_codes_are_contiguous() {
        let codes: Vec<&str> = ALL
            .iter()
            .map(|entry| entry.code())
            .filter(|code| code.starts_with("E60"))
            .collect();
        assert_eq!(codes, ["E6001", "E6002", "E6003", "E6004", "E6005"]);
    }

    #[test]
    fn mono_codes_are_contiguous() {
        let codes: Vec<&str> = ALL
            .iter()
            .map(|entry| entry.code())
            .filter(|code| code.starts_with("E70"))
            .collect();
        assert_eq!(
            codes,
            [
                "E7001", "E7002", "E7003", "E7004", "E7005", "E7006", "E7007", "E7008", "E7009"
            ]
        );
    }

    #[test]
    fn lexer_codes_are_contiguous() {
        let codes: Vec<&str> = ALL
            .iter()
            .map(|entry| entry.code())
            .filter(|code| code.starts_with("E00"))
            .collect();
        assert_eq!(
            codes,
            [
                "E0001", "E0002", "E0003", "E0004", "E0005", "E0006", "E0007", "E0008", "E0009",
                "E0010", "E0011", "E0012", "E0013",
            ]
        );
    }
}

#[cfg(test)]
mod explain {
    use crate::{ALL, explain, lookup};

    /// Every code the declarative macro surface can emit.
    const MACRO_CODES: &[&str] = &[
        "E1018", "E1019", "E1020", "E2200", "E2201", "E2202", "E2203", "E2204", "E2205", "E2206",
        "E2207", "E2208", "E2209", "E2210", "E2220", "E2221", "E2222", "E2223", "E2224", "E2225",
        "E2226", "E2228", "E2240", "E2241", "E2242", "E2243", "E2300", "E2301", "E2302", "E2303",
        "E2307", "E2308", "E2309", "E2311", "E2312", "E2314", "E2315", "E2316", "E2317", "E2318",
        "E2319", "E2320", "E2321", "E2322", "E2323", "E2324", "E2325", "E2326", "E2327", "E2328",
        "E2329", "E2330", "E2331", "E2332", "E2333", "E2334", "E2335", "E2340", "E2341", "E2342",
        "E2350", "E2351", "E2360", "E2361", "E2362",
    ];

    #[test]
    fn every_macro_code_has_an_entry() {
        for code in MACRO_CODES {
            let text = explain(code).unwrap_or_else(|| panic!("{code} has no entry"));
            assert!(
                text.len() > 120,
                "{code} needs a real explanation, got {text}"
            );
            assert!(text.contains('`'), "{code} shows no example");
            let paragraphs: Vec<&str> = text.trim_end().split("\n\n").collect();
            assert!(
                paragraphs.len() >= 3,
                "{code} separates the title, the cause, and the fix: {text}"
            );
            let fix = paragraphs.last().copied().unwrap_or_default();
            assert!(
                fix.split_whitespace().count() >= 6,
                "{code} states a fix in a whole sentence: {fix}"
            );
        }
    }

    #[test]
    fn e2222_entry_has_an_example() {
        let text = explain("E2222").expect("the code is registered");
        assert!(
            text.contains("`($a:expr, $b:expr) => ...`"),
            "the entry shows a matcher and a call: {text}"
        );
        assert!(
            text.contains("`add(1)`"),
            "the entry shows the rejected call: {text}"
        );
    }

    #[test]
    fn e2243_entry_explains_the_workaround() {
        let text = explain("E2243").expect("the code is registered");
        assert!(
            text.contains("Declare the module in source"),
            "the entry names the fix: {text}"
        );
        assert!(
            text.contains("the items in the invoking module"),
            "the entry offers the alternative: {text}"
        );
        assert!(
            text.contains("`module child;`"),
            "the entry shows what a template cannot spell: {text}"
        );
    }

    #[test]
    fn the_e2_range_is_allocated_in_order() {
        let codes: Vec<&str> = ALL.iter().map(|entry| entry.code()).collect();
        let mut sorted = codes.clone();
        sorted.sort_unstable();
        assert_eq!(codes, sorted, "`ALL` stays sorted by code");

        let e2: Vec<&str> = codes
            .iter()
            .copied()
            .filter(|code| code.starts_with("E2"))
            .collect();
        for code in MACRO_CODES.iter().filter(|code| code.starts_with("E2")) {
            assert!(
                e2.contains(code),
                "{code} is registered inside the E2 range"
            );
        }
    }

    /// Codes the design leaves unassigned, so a future meaning gets a new one.
    const RESERVED_SUPERMACRO_CODES: &[&str] = &["E2304", "E2305", "E2306", "E2310", "E2313"];

    /// One stage word per code, as the design's table names it.
    const SUPERMACRO_STAGES: &[(&str, &str)] = &[
        ("E2300", "definition"),
        ("E2301", "definition"),
        ("E2302", "definition"),
        ("E2303", "definition"),
        ("E2307", "definition"),
        ("E2308", "definition"),
        ("E2309", "definition"),
        ("E2311", "invocation"),
        ("E2312", "invocation"),
        ("E2314", "invocation"),
        ("E2315", "expansion"),
        ("E2316", "invocation"),
        ("E2317", "invocation"),
        ("E2318", "invocation"),
        ("E2319", "attribute"),
        ("E2320", "execution"),
        ("E2321", "execution"),
        ("E2322", "execution"),
        ("E2323", "execution"),
        ("E2324", "execution"),
        ("E2325", "execution"),
        ("E2326", "execution"),
        ("E2327", "kernel"),
        ("E2328", "kernel"),
        ("E2329", "execution"),
        ("E2330", "emission"),
        ("E2331", "emission"),
        ("E2332", "emission"),
        ("E2333", "emission"),
        ("E2334", "emission"),
        ("E2335", "environment"),
        ("E2340", "hygiene"),
        ("E2341", "hygiene"),
        ("E2342", "hygiene"),
        ("E2350", "policy"),
        ("E2351", "kernel"),
        ("E2360", "query"),
        ("E2361", "query"),
        ("E2362", "query"),
    ];

    /// Every registered supermacro code, in allocation order.
    fn supermacro_codes() -> Vec<&'static super::ErrorCode> {
        ALL.iter()
            .filter(|entry| entry.code().starts_with("E23"))
            .collect()
    }

    #[test]
    fn reserved_supermacro_codes_are_absent() {
        for code in RESERVED_SUPERMACRO_CODES {
            assert!(lookup(code).is_none(), "{code} must stay reserved");
        }
        for number in 2370..=2399 {
            let code = format!("E{number}");
            assert!(lookup(&code).is_none(), "{code} must stay reserved");
        }
    }

    #[test]
    fn every_supermacro_code_has_a_two_paragraph_explanation() {
        let codes = supermacro_codes();
        assert_eq!(codes.len(), 39, "the supermacro block assigns 39 codes");
        for entry in codes {
            let explanation = entry.explanation();
            let paragraphs: Vec<&str> = explanation.trim_end().split("\n\n").collect();
            assert!(
                paragraphs.len() >= 2,
                "{} explains both the cause and the fix",
                entry.code()
            );
            assert!(
                explanation.len() > 200,
                "{} needs a real explanation, got {} characters",
                entry.code(),
                explanation.len()
            );
        }
    }

    #[test]
    fn every_supermacro_code_names_its_stage() {
        assert_eq!(SUPERMACRO_STAGES.len(), 39, "every code has one stage");
        for (code, stage) in SUPERMACRO_STAGES {
            let entry = lookup(code).unwrap_or_else(|| panic!("{code} is registered"));
            assert!(
                entry.explanation().to_lowercase().contains(stage),
                "{code} must name its stage ({stage})"
            );
        }
    }

    #[test]
    fn e2335_is_documented_as_a_tool_guard() {
        let text = explain("E2335").expect("the code is registered");
        assert!(text.contains("tool guard"), "{text}");
        assert!(text.contains("not a language rule"), "{text}");
        assert!(
            text.contains("E2322"),
            "the code contrasts itself with E2322"
        );
    }

    #[test]
    fn e2326_names_both_the_chain_limit_and_the_watchdog() {
        let text = explain("E2326").expect("the code is registered");
        assert!(text.contains("128"), "the nesting depth is named: {text}");
        assert!(
            text.contains("4 096"),
            "the per-chain count is named: {text}"
        );
        assert!(text.contains("watchdog"), "the watchdog is named: {text}");
    }

    #[test]
    fn e2316_title_is_form_mismatch() {
        let entry = lookup("E2316").expect("the code is registered");
        assert_eq!(entry.title(), "invocation form mismatch");
        assert!(entry.explanation().contains("form"));
    }

    #[test]
    fn explain_returns_the_long_form_for_every_supermacro_code() {
        for entry in supermacro_codes() {
            let text = explain(entry.code()).unwrap_or_else(|| panic!("{} exists", entry.code()));
            assert!(
                text.starts_with(&format!("{}: {}", entry.code(), entry.title())),
                "{} renders its title first: {text}",
                entry.code()
            );
            assert!(text.len() > entry.explanation().len());
        }
    }

    #[test]
    fn all_is_sorted_and_starts_with_e0001() {
        assert_eq!(ALL[0].code(), "E0001");
        for pair in ALL.windows(2) {
            assert!(
                pair[0].code() < pair[1].code(),
                "{} must come before {}",
                pair[0].code(),
                pair[1].code()
            );
        }
    }
}

//! The comment kinds a token reports.
//!
//! Comments are trivia: the lexer keeps them out of the token stream, so a
//! macro sees them only through [`Cursor::trivia`](supermacro::cursor::Cursor::trivia),
//! which returns one token per comment in source order. A comment token reports
//! one of the tags below from `Token::kind`, and its text is the comment exactly
//! as written — including the delimiters — so a doc-comment reader can decide
//! what to keep without re-lexing anything.
//!
//! The tags are functions rather than constants because a macro body cannot read
//! a constant item: the interpreter runs the body's unit and does not load
//! constant programs. The numbers are the boundary contract — the compiler
//! appends them after every lexical token kind and a test pins them — so adding
//! a token kind never renumbers a comment.

module supermacro::comment;

/// Returns the tag of a `// ...` comment.
public func line() -> usize { 100 }

/// Returns the tag of a `/* ... */` comment, nested blocks included.
public func block() -> usize { 101 }

/// Returns the tag of a `/// ...` doc comment.
public func outer_line_doc() -> usize { 102 }

/// Returns the tag of a `//! ...` doc comment.
public func inner_line_doc() -> usize { 103 }

/// Returns the tag of a `/** ... */` doc comment.
public func outer_block_doc() -> usize { 104 }

/// Returns the tag of a `/*! ... */` doc comment.
public func inner_block_doc() -> usize { 105 }

/// Returns whether `kind` is a comment tag.
public func is_comment(kind: usize) -> bool {
  kind >= line() && kind <= inner_block_doc()
}

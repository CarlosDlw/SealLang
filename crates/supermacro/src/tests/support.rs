//! Shared fixtures for the kernel tests.
//!
//! Every test builds one kernel over its own source map and interner, because a
//! kernel owns tables that belong to exactly one invocation. The standard
//! library's declarations are read from the real `raw.sl`, so the parity tests
//! compare the compiler's table with the file a build actually installs instead
//! of with a copy that could drift.

use std::sync::Arc;

use seal_attributes::{AttributeTarget, LowerContext};
use seal_lexer::TokenKind;
use seal_span::{FileName, SourceMap, Span};
use seal_symbol::Interner;

use crate::capability::Grants;
use crate::error::HostError;
use crate::kernel::Kernel;
use crate::value::HostValue;

/// One compiled fixture: the source map and interner a kernel borrows.
pub(crate) struct Fixture {
    pub(crate) interner: Interner,
    pub(crate) source_map: Arc<SourceMap>,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        Self {
            interner: Interner::new(),
            source_map: Arc::new(SourceMap::new()),
        }
    }

    /// Creates a kernel with the default grant.
    pub(crate) fn kernel(&self) -> Kernel<'_> {
        Kernel::new(
            Arc::clone(&self.source_map),
            &self.interner,
            Grants::always(),
        )
    }

    /// Creates a kernel with the grant the test asks for.
    pub(crate) fn kernel_with(&self, grants: Grants) -> Kernel<'_> {
        Kernel::new(Arc::clone(&self.source_map), &self.interner, grants)
    }
}

/// Calls an operation at the fixture's call span.
pub(crate) fn call(
    kernel: &mut Kernel<'_>,
    op: &str,
    args: &[HostValue],
) -> Result<HostValue, HostError> {
    kernel.call(op, args, Span::default())
}

/// Calls an operation and returns the word it answered with.
pub(crate) fn word(kernel: &mut Kernel<'_>, op: &str, args: &[HostValue]) -> u64 {
    match call(kernel, op, args) {
        Ok(HostValue::Usize(word)) => word,
        other => panic!("`{op}` did not return a handle: {other:?}"),
    }
}

/// Calls an operation and returns the integer it answered with.
pub(crate) fn integer(kernel: &mut Kernel<'_>, op: &str, args: &[HostValue]) -> u64 {
    match call(kernel, op, args) {
        Ok(HostValue::Usize(value)) => value,
        other => panic!("`{op}` did not return an integer: {other:?}"),
    }
}

/// Calls an operation and returns the text it answered with.
pub(crate) fn text(kernel: &mut Kernel<'_>, op: &str, args: &[HostValue]) -> String {
    match call(kernel, op, args) {
        Ok(HostValue::Text(text)) => text,
        other => panic!("`{op}` did not return text: {other:?}"),
    }
}

/// Calls an operation and returns the boolean it answered with.
pub(crate) fn boolean(kernel: &mut Kernel<'_>, op: &str, args: &[HostValue]) -> bool {
    match call(kernel, op, args) {
        Ok(HostValue::Bool(value)) => value,
        other => panic!("`{op}` did not return a boolean: {other:?}"),
    }
}

/// Renders a stream through the canonical printer, without the final newline.
///
/// The printer is the language's formatter, so it decides the spacing: a test
/// compares what a macro would emit, not the source as it happened to be typed.
pub(crate) fn printed(kernel: &mut Kernel<'_>, stream: u64) -> String {
    text(kernel, "token.to_text", &[HostValue::Usize(stream)])
        .trim_end()
        .to_owned()
}

/// Lexes `source` and returns the stream handle.
pub(crate) fn lex(kernel: &mut Kernel<'_>, source: &str) -> u64 {
    word(kernel, "token.lex", &[HostValue::Text(source.to_owned())])
}

/// Lexes `source` and returns the stream's token words.
pub(crate) fn tokens(kernel: &mut Kernel<'_>, source: &str) -> Vec<u64> {
    let stream = lex(kernel, source);
    let length = integer(kernel, "token.len", &[HostValue::Usize(stream)]);
    (0..length)
        .map(|index| {
            word(
                kernel,
                "token.at",
                &[HostValue::Usize(stream), HostValue::Usize(index)],
            )
        })
        .collect()
}

/// The kind an operation declares for one argument or result.
///
/// The standard library writes handles as `usize`, because a handle is an opaque
/// word at the boundary; the table names the table the word belongs to. The
/// mapping below is what makes the two descriptions comparable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Declared {
    /// `usize`, or a handle that crosses as one.
    Usize,
    /// `i128`.
    Int,
    /// `u128`.
    UInt,
    /// `bool`.
    Bool,
    /// `char`.
    Char,
    /// `*str`.
    Text,
}

impl Declared {
    /// Reads a declared type from the parsed source.
    pub(crate) fn of(ast: &seal_ast::Ast, id: seal_ast::TypeId) -> Self {
        match &ast.ty(id).kind {
            seal_ast::TypeKind::Primitive(seal_ast::PrimitiveType::Usize) => Self::Usize,
            seal_ast::TypeKind::Primitive(seal_ast::PrimitiveType::I128) => Self::Int,
            seal_ast::TypeKind::Primitive(seal_ast::PrimitiveType::U128) => Self::UInt,
            seal_ast::TypeKind::Primitive(seal_ast::PrimitiveType::Bool) => Self::Bool,
            seal_ast::TypeKind::Primitive(seal_ast::PrimitiveType::Char) => Self::Char,
            seal_ast::TypeKind::Pointer { pointee, .. }
                if matches!(
                    ast.ty(*pointee).kind,
                    seal_ast::TypeKind::Primitive(seal_ast::PrimitiveType::Str)
                ) =>
            {
                Self::Text
            }
            other => panic!("`raw.sl` declares a type the boundary does not carry: {other:?}"),
        }
    }
}

/// One `@host` declaration as written in `raw.sl`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Declaration {
    /// The operation name.
    pub(crate) op: String,
    /// The parameter kinds, in source order.
    pub(crate) params: Vec<Declared>,
    /// The result kind.
    pub(crate) ret: Declared,
}

impl Declaration {
    /// Returns whether a table argument kind crosses as this declared kind.
    pub(crate) fn accepts(declared: Declared, kind: crate::op::ArgKind) -> bool {
        match declared {
            Declared::Usize => matches!(
                kind,
                crate::op::ArgKind::Usize
                    | crate::op::ArgKind::Stream
                    | crate::op::ArgKind::Token
                    | crate::op::ArgKind::Span
                    | crate::op::ArgKind::Cursor
                    | crate::op::ArgKind::Diagnostic
                    | crate::op::ArgKind::Syntax
                    | crate::op::ArgKind::SyntaxList
                    | crate::op::ArgKind::Builder
                    | crate::op::ArgKind::Type
                    | crate::op::ArgKind::Query
                    | crate::op::ArgKind::Def
                    | crate::op::ArgKind::DefList
            ),
            Declared::Int => kind == crate::op::ArgKind::Int,
            Declared::UInt => kind == crate::op::ArgKind::UInt,
            Declared::Bool => kind == crate::op::ArgKind::Bool,
            Declared::Char => kind == crate::op::ArgKind::Char,
            Declared::Text => kind == crate::op::ArgKind::Text,
        }
    }
}

/// Parses the standard library's host declarations.
///
/// The file is parsed, not scanned: a declaration that stops parsing is a
/// standard library that does not build, and the parity test should say so
/// instead of comparing against text.
pub(crate) fn declarations() -> Vec<Declaration> {
    use seal_ast::ItemKind;

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../stdlib/std/src/supermacro/raw.sl");
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read `{}`: {error}", path.display()));
    let source_map = Arc::new(SourceMap::new());
    let name = FileName::virtual_name("<raw>");
    let file = source_map
        .add_file(name, source)
        .expect("the declaration file is registerable");
    let file = source_map.file(file).expect("the source map keeps it");
    let interner = Interner::new();
    let diagnostics = seal_diagnostics::DiagCtxt::new(
        Box::new(seal_diagnostics::SilentEmitter::new()),
        Arc::clone(&source_map),
    );
    let lexed = seal_lexer::lex(&file, &diagnostics, &interner);
    let ast = seal_parser::parse(&lexed, &diagnostics, &interner);
    assert!(
        !diagnostics.has_errors(),
        "the host-declaration file does not parse"
    );

    let mut declarations = Vec::new();
    for item in ast.program().items() {
        let item = ast.item(*item);
        let ItemKind::Func(function) = &item.kind else {
            continue;
        };
        let validation = seal_attributes::validate(
            &item.attributes,
            AttributeTarget::FreeFunction,
            &LowerContext::new(&interner),
        );
        assert!(
            validation.errors.is_empty(),
            "`{}` has an invalid attribute: {:?}",
            interner.resolve(function.name),
            validation.errors
        );
        let Some(op) = validation
            .attributes
            .iter()
            .find_map(|attribute| match attribute.kind {
                seal_attributes::AttributeKind::Host(op) => Some(op),
                _ => None,
            })
        else {
            continue;
        };
        let params = function
            .params
            .iter()
            .map(|param| Declared::of(&ast, ast.param(*param).ty))
            .collect();
        let ret = match function.ret {
            Some(ty) => Declared::of(&ast, ty),
            // A host operation returning nothing is a call with no value, and
            // the table has no such entry in this slice.
            None => panic!("`{}` declares no return type", interner.resolve(op)),
        };
        declarations.push(Declaration {
            op: interner.resolve(op).to_owned(),
            params,
            ret,
        });
    }
    declarations
}

/// Returns a token kind's spelling, for tests that lex one token.
pub(crate) fn spelling(kind: TokenKind) -> &'static str {
    match kind {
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
        TokenKind::Dollar => "$",
        TokenKind::Hash => "#",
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
        other => panic!("`{other:?}` has no single spelling a test can lex"),
    }
}

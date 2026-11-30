//! Cursor classification and the replacement range.
//!
//! The classifier uses the significant token before the caret and, when one
//! exists, the innermost recovered syntax node. It never requires a clean
//! parse: a token scan supplies the context for unfinished imports, attributes,
//! item prefixes, and broken expressions.

use seal_ast::{Ast, ExprKind, ItemKind, PatternKind, VariantPatternFields};
use seal_ide_db::{Namespace, Parse, RootDatabase};
use seal_lexer::{Lexed, Token, TokenKind};
use seal_span::Span;
use seal_vfs::TextRange;

/// The syntactic position of the caret.
///
/// The pattern, macro-name, and struct-field variants are the Phase 2 and 3
/// surface; the Phase 1 classifier does not construct them yet.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CursorContext {
    /// A value position.
    Expression(ExpressionPosition),
    /// A type annotation, return type, or generic argument.
    Type(TypePosition),
    /// A pattern.
    Pattern(PatternPosition),
    /// A member access after `.`.
    Member {
        /// The receiver expression, when it could be found.
        receiver: TextRange,
    },
    /// A path after `::`.
    Path(PathContext),
    /// A `use` path.
    UsePath(UseContext),
    /// An attribute or its arguments.
    Attribute(AttributeContext),
    /// A macro name.
    MacroName,
    /// A struct-literal field.
    StructField(StructFieldContext),
    /// A declaration parameter.
    Parameter(ParameterContext),
    /// The body of a struct, union, or enum declaration.
    AggregateBody(AggregateBodyContext),
    /// The start of an item.
    ItemPrefix(ItemPrefixContext),
    /// A position where no identifier can be inserted.
    Suppressed,
}

/// A value position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ExpressionPosition {
    /// Whether the expression starts a statement.
    pub(crate) statement_start: bool,
}

/// A type position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TypePosition {
    /// Whether the type is the argument of `dyn`.
    pub(crate) dyn_trait: bool,
}

/// A pattern position.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PatternPosition {
    /// Whether the pattern is a `match` arm.
    pub(crate) match_arm: bool,
    /// The scrutinee or initializer expression, when the pattern has one.
    pub(crate) scrutinee: Option<TextRange>,
    /// Whether the caret is at a named field of a struct or variant pattern.
    pub(crate) fields: bool,
    /// The field names already written in that pattern.
    pub(crate) written: Vec<String>,
    /// The variant written before the field list, when there is one.
    pub(crate) variant: Option<String>,
}

/// What a path after `::` is expected to produce.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathContext {
    /// A path whose base is a type name.
    Associated {
        /// The range of the base type name.
        base: TextRange,
        /// Whether the source stopped after the first `:` of the separator.
        missing_separator: bool,
    },
    /// A path whose base could not be classified.
    Unknown,
}

/// The part of a `use` item the caret is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UseContext {
    /// The first segment.
    Start,
    /// A segment after `::`.
    Segments,
    /// A `{...}` group.
    Group,
}

/// The part of an attribute the caret is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttributeContext {
    /// The attribute name.
    Name,
    /// The argument list.
    Arguments,
}

/// A struct-literal field position.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct StructFieldContext {
    /// The fields already written.
    pub(crate) written: Vec<String>,
    /// The range of the struct or enum type name.
    pub(crate) owner: Option<TextRange>,
    /// The variant written before the field list, when there is one.
    pub(crate) variant: Option<String>,
}

/// A declaration parameter position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ParameterContext {
    /// Whether the enclosing declaration is a method.
    pub(crate) method: bool,
}

/// The kind of aggregate whose body contains the caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AggregateKind {
    /// A struct.
    Struct,
    /// A union.
    Union,
    /// An enum.
    Enum,
}

/// An aggregate body position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AggregateBodyContext {
    /// The aggregate being declared.
    pub(crate) kind: AggregateKind,
}

/// The item container at the caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemContainer {
    /// The file's top level.
    TopLevel,
    /// An `impl` body.
    Impl,
    /// A `trait` body.
    Trait,
    /// An `extern` body.
    Extern,
}

/// An item-prefix position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ItemPrefixContext {
    /// The container the item is being declared in.
    pub(crate) container: ItemContainer,
}

/// The caret, its context, prefix, and replacement range.
pub(crate) struct Cursor<'a> {
    pub(crate) context: CursorContext,
    pub(crate) prefix: &'a str,
    pub(crate) replace: TextRange,
}

/// Classifies the caret at `offset`.
pub(crate) fn classify<'a>(
    db: &RootDatabase,
    file: seal_vfs::FileId,
    parse: &Parse,
    lexed: &Lexed,
    text: &'a str,
    offset: u32,
) -> Cursor<'a> {
    let offset = offset.min(parse.text_len);
    let (prefix, mut replace, token_index) = prefix_at(lexed, text, offset);
    if suppressed(lexed, text, offset) {
        return Cursor {
            context: CursorContext::Suppressed,
            prefix,
            replace,
        };
    }
    let previous_index = previous_token_index(lexed, offset, token_index);
    let previous = previous_index.map(|index| &lexed.tokens[index]);
    let ast = &parse.ast;

    if in_attribute(lexed, offset, previous) {
        let context = AttributeContext::Arguments;
        return Cursor {
            context: CursorContext::Attribute(context),
            prefix,
            replace,
        };
    }
    if in_use_item(ast, offset) || unfinished_use(text, offset) {
        let context = use_context(lexed, offset, previous);
        return Cursor {
            context: CursorContext::UsePath(context),
            prefix,
            replace,
        };
    }
    if previous.is_some_and(|token| token.kind == TokenKind::At) {
        return Cursor {
            context: CursorContext::Attribute(AttributeContext::Name),
            prefix,
            replace,
        };
    }
    if previous.is_some_and(|token| token.kind == TokenKind::ColonColon) {
        let base = path_base(lexed, previous_index.unwrap_or(0));
        let context = base.map_or(PathContext::Unknown, |base| PathContext::Associated {
            base,
            missing_separator: false,
        });
        return Cursor {
            context: CursorContext::Path(context),
            prefix,
            replace,
        };
    }
    if previous.is_some_and(|token| token.kind == TokenKind::Colon) {
        if literal_field_value(ast, lexed, previous_index) {
            return Cursor {
                context: CursorContext::Expression(ExpressionPosition {
                    statement_start: false,
                }),
                prefix,
                replace,
            };
        }
        if !declaration_colon(ast, lexed, offset, previous_index)
            && let Some(base) = incomplete_path(db, file, lexed, text, offset, previous_index)
        {
            replace = TextRange::new(
                lexed.tokens[previous_index.unwrap_or(0)].span.lo().to_u32(),
                replace.end,
            );
            return Cursor {
                context: CursorContext::Path(PathContext::Associated {
                    base,
                    missing_separator: true,
                }),
                prefix,
                replace,
            };
        }
    }
    if previous.is_some_and(|token| token.kind == TokenKind::Dot) {
        return Cursor {
            context: CursorContext::Member {
                receiver: previous_index
                    .and_then(|index| receiver_before(ast, lexed, index))
                    .unwrap_or_else(|| TextRange::empty(offset)),
            },
            prefix,
            replace,
        };
    }
    if is_macro_name(lexed, offset) {
        return Cursor {
            context: CursorContext::MacroName,
            prefix,
            replace,
        };
    }
    if let Some(pattern) = pattern_context(ast, offset, previous, text) {
        return Cursor {
            context: CursorContext::Pattern(pattern),
            prefix,
            replace,
        };
    }
    if let Some(field) = struct_field(ast, lexed, offset, previous, text) {
        return Cursor {
            context: CursorContext::StructField(field),
            prefix,
            replace,
        };
    }
    if previous.is_some_and(starts_type) {
        return Cursor {
            context: CursorContext::Type(TypePosition::default()),
            prefix,
            replace,
        };
    }
    if let Some(position) = type_at(ast, offset) {
        return Cursor {
            context: CursorContext::Type(position),
            prefix,
            replace,
        };
    }
    if let Some(parameter) = parameter_at(ast, lexed, offset) {
        return Cursor {
            context: CursorContext::Parameter(parameter),
            prefix,
            replace,
        };
    }
    if let Some(aggregate) = aggregate_at(ast, lexed, offset) {
        return Cursor {
            context: CursorContext::AggregateBody(aggregate),
            prefix,
            replace,
        };
    }
    if let Some(prefix_context) = item_prefix(ast, lexed, text, offset, previous) {
        return Cursor {
            context: CursorContext::ItemPrefix(prefix_context),
            prefix,
            replace,
        };
    }
    if in_signature(ast, offset) {
        return Cursor {
            context: CursorContext::Suppressed,
            prefix,
            replace,
        };
    }
    Cursor {
        context: CursorContext::Expression(ExpressionPosition {
            statement_start: statement_start(ast, lexed, offset, previous),
        }),
        prefix,
        replace,
    }
}

/// Returns the prefix and the range an accepted item replaces.
fn prefix_at<'a>(lexed: &Lexed, text: &'a str, offset: u32) -> (&'a str, TextRange, Option<usize>) {
    let covering = lexed.tokens.iter().enumerate().rfind(|(_, token)| {
        token.kind != TokenKind::Eof
            && token.span.lo().to_u32() < offset
            && offset <= token.span.hi().to_u32()
    });
    let Some((index, token)) = covering else {
        return ("", TextRange::empty(offset), None);
    };
    if is_word(token.kind) {
        let start = token.span.lo().to_u32();
        let prefix = text.get(start as usize..offset as usize).unwrap_or("");
        (prefix, range(token.span), Some(index))
    } else {
        ("", TextRange::empty(offset), None)
    }
}

/// Returns the index of the token before the prefix.
fn previous_token_index(lexed: &Lexed, offset: u32, prefix_token: Option<usize>) -> Option<usize> {
    let end = prefix_token.unwrap_or_else(|| {
        lexed
            .tokens
            .iter()
            .position(|token| token.span.lo().to_u32() >= offset)
            .unwrap_or(lexed.tokens.len())
    });
    lexed.tokens[..end]
        .iter()
        .rposition(|token| token.kind != TokenKind::Eof)
}

/// Returns whether the token is an identifier or a keyword.
fn is_word(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Ident(_)
            | TokenKind::Func
            | TokenKind::Struct
            | TokenKind::Enum
            | TokenKind::Impl
            | TokenKind::Trait
            | TokenKind::Dyn
            | TokenKind::For
            | TokenKind::In
            | TokenKind::If
            | TokenKind::Else
            | TokenKind::Let
            | TokenKind::Move
            | TokenKind::Mut
            | TokenKind::While
            | TokenKind::Match
            | TokenKind::Break
            | TokenKind::Continue
            | TokenKind::Return
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Where
            | TokenKind::As
            | TokenKind::Const
            | TokenKind::Static
            | TokenKind::Unsafe
    )
}

/// Returns whether completion must answer nothing at `offset`.
fn suppressed(lexed: &Lexed, text: &str, offset: u32) -> bool {
    for trivia in &lexed.trivia {
        let start = trivia.span.lo().to_u32();
        let end = trivia.span.hi().to_u32();
        if start < offset && offset <= end {
            return true;
        }
    }
    for token in &lexed.tokens {
        let start = token.span.lo().to_u32();
        let end = token.span.hi().to_u32();
        match token.kind {
            TokenKind::Str(_) | TokenKind::CStr(_) => {
                if (start < offset && offset < end)
                    || (offset == end && !closed_literal(text, token.span))
                {
                    return true;
                }
            }
            TokenKind::Char(_) => {
                if (start < offset && offset < end)
                    || (offset == end && !closed_literal(text, token.span))
                {
                    return true;
                }
            }
            TokenKind::Int { .. } | TokenKind::Float { .. } | TokenKind::Error => {
                if start < offset && offset <= end {
                    return true;
                }
            }
            TokenKind::Eof => {}
            kind if !is_word(kind) && start < offset && offset < end => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Returns whether a literal token is closed by its own delimiter.
fn closed_literal(text: &str, span: Span) -> bool {
    let start = span.lo().to_usize();
    let end = span.hi().to_usize();
    let Some(literal) = text.get(start..end) else {
        return false;
    };
    let literal = literal.trim_end_matches(['c', 'b']);
    literal.len() >= 2
        && ((literal.starts_with('"') && literal.ends_with('"'))
            || (literal.starts_with('\'') && literal.ends_with('\'')))
}

/// Returns whether the token starts a type that is still being written.
fn starts_type(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Colon | TokenKind::Arrow | TokenKind::As | TokenKind::Dyn
    )
}

/// Returns whether the caret follows the `!` of a macro call.
///
/// A prefix `!` is the logical-not operator, not a macro delimiter; only a
/// `!` written after an identifier path starts a macro name.
fn is_macro_name(lexed: &Lexed, offset: u32) -> bool {
    let bang = lexed
        .tokens
        .iter()
        .rposition(|token| token.kind == TokenKind::Bang && token.span.hi().to_u32() <= offset);
    let Some(bang) = bang else {
        return false;
    };
    lexed.tokens[..bang]
        .iter()
        .rev()
        .find(|token| token.kind != TokenKind::Eof)
        .is_some_and(|token| matches!(token.kind, TokenKind::Ident(_)))
}

/// Returns the pattern position when the caret is inside a pattern.
///
/// The pattern arena covers every pattern the parser recovered. The keyword
/// check catches the empty pattern that starts a `let`, `if let`, `while let`,
/// or `for` before the parser can build a node.
fn pattern_context(
    ast: &Ast,
    offset: u32,
    previous: Option<&Token>,
    text: &str,
) -> Option<PatternPosition> {
    let pattern = ast
        .pattern_arena()
        .iter()
        .filter(|pattern| contains(pattern.span, offset))
        .min_by_key(|pattern| pattern.span.len());
    let empty_match_arm = pattern.is_none()
        && previous.is_some_and(|token| token.kind == TokenKind::LBrace)
        && pattern_scrutinee(ast, offset).1.is_some();
    if pattern.is_none()
        && !empty_match_arm
        && !previous.is_some_and(|token| matches!(token.kind, TokenKind::Let | TokenKind::For))
    {
        return None;
    }
    let (match_arm, scrutinee) = pattern_scrutinee(ast, offset);
    let mut position = PatternPosition {
        match_arm,
        scrutinee,
        ..PatternPosition::default()
    };
    let Some(pattern) = pattern else {
        return Some(position);
    };
    if !matches!(
        previous.map(|token| token.kind),
        Some(TokenKind::LBrace | TokenKind::Comma)
    ) {
        return Some(position);
    }
    let (written, variant) = match &pattern.kind {
        PatternKind::Struct { fields, .. } => (
            fields
                .iter()
                .map(|field| slice(text, field.name_span))
                .collect(),
            None,
        ),
        PatternKind::Variant {
            name_span,
            fields: VariantPatternFields::Named { fields, .. },
            ..
        } => (
            fields
                .iter()
                .map(|field| slice(text, field.name_span))
                .collect(),
            Some(slice(text, *name_span)),
        ),
        _ => return Some(position),
    };
    position.fields = true;
    position.written = written;
    position.variant = variant;
    Some(position)
}

/// Returns whether the pattern is a match arm and its scrutinee.
fn pattern_scrutinee(ast: &Ast, offset: u32) -> (bool, Option<TextRange>) {
    let mut best: Option<(u32, bool, TextRange)> = None;
    for expression in ast.expr_arena().iter() {
        let (applicable, match_arm, scrutinee) = match &expression.kind {
            ExprKind::Match { scrutinee, arms } => (
                contains(expression.span, offset),
                arms.iter().any(|arm| contains(arm.span, offset)),
                *scrutinee,
            ),
            ExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                ..
            } => (
                contains(ast.pattern(*pattern).span, offset)
                    || (contains(expression.span, offset)
                        && offset < ast.block(*then_branch).span.lo().to_u32()),
                false,
                *scrutinee,
            ),
            _ => continue,
        };
        if !applicable {
            continue;
        }
        let len = expression.span.len();
        if best.is_none_or(|(best, _, _)| len < best) {
            best = Some((len, match_arm, range(ast.expr(scrutinee).span)));
        }
    }
    for statement in ast.stmt_arena().iter() {
        if let seal_ast::StmtKind::WhileLet {
            pattern,
            scrutinee,
            body,
        } = &statement.kind
        {
            let applicable = contains(ast.pattern(*pattern).span, offset)
                || (contains(statement.span, offset)
                    && offset < ast.block(*body).span.lo().to_u32());
            if applicable {
                let len = statement.span.len();
                if best.is_none_or(|(best, _, _)| len < best) {
                    best = Some((len, false, range(ast.expr(*scrutinee).span)));
                }
            }
        }
    }
    best.map_or((false, None), |(_, arm, scrutinee)| (arm, Some(scrutinee)))
}

/// Returns the struct-literal field position when the caret starts a field.
fn struct_field(
    ast: &Ast,
    lexed: &Lexed,
    offset: u32,
    previous: Option<&Token>,
    text: &str,
) -> Option<StructFieldContext> {
    if !matches!(
        previous.map(|token| token.kind),
        Some(TokenKind::LBrace | TokenKind::Comma)
    ) {
        return None;
    }
    let expression = ast
        .expr_arena()
        .iter()
        .filter(|expression| {
            matches!(
                expression.kind,
                ExprKind::Struct { .. } | ExprKind::StructMulti { .. } | ExprKind::Variant { .. }
            ) && contains(expression.span, offset)
        })
        .min_by_key(|expression| expression.span.len())?;
    let open = lexed.tokens.iter().find(|token| {
        token.kind == TokenKind::LBrace
            && token.span.lo().to_u32() >= expression.span.lo().to_u32()
            && token.span.hi().to_u32() < offset
    })?;
    if offset >= expression.span.hi().to_u32() {
        return None;
    }
    let (written, owner, variant) = match &expression.kind {
        ExprKind::Struct {
            name_span, fields, ..
        } => (
            fields
                .iter()
                .map(|field| slice(text, field.name_span))
                .collect(),
            Some(range(*name_span)),
            None,
        ),
        ExprKind::StructMulti {
            root_span, fields, ..
        } => (
            fields
                .iter()
                .map(|field| slice(text, field.name_span))
                .collect(),
            Some(range(*root_span)),
            None,
        ),
        ExprKind::Variant {
            type_span,
            name_span,
            fields,
            ..
        } => (
            fields
                .iter()
                .map(|field| slice(text, field.name_span))
                .collect(),
            Some(range(*type_span)),
            Some(slice(text, *name_span)),
        ),
        _ => return None,
    };
    let _ = open;
    Some(StructFieldContext {
        written,
        owner,
        variant,
    })
}

/// Returns whether the caret is at a struct-literal field value.
///
/// The colon must follow the field name that starts the current field, and the
/// enclosing expression must be a struct or variant literal. A colon in a type
/// annotation or a declaration has no such literal.
fn literal_field_value(ast: &Ast, lexed: &Lexed, colon_index: Option<usize>) -> bool {
    let Some(colon_index) = colon_index else {
        return false;
    };
    let Some(colon) = lexed.tokens.get(colon_index) else {
        return false;
    };
    if colon.kind != TokenKind::Colon {
        return false;
    }
    let Some(ident_index) = colon_index.checked_sub(1) else {
        return false;
    };
    let Some(ident) = lexed.tokens.get(ident_index) else {
        return false;
    };
    if !is_word(ident.kind) {
        return false;
    }
    let Some(before) = ident_index
        .checked_sub(1)
        .and_then(|index| lexed.tokens.get(index))
    else {
        return false;
    };
    if !matches!(before.kind, TokenKind::LBrace | TokenKind::Comma) {
        return false;
    }
    ast.expr_arena().iter().any(|expression| {
        matches!(
            expression.kind,
            ExprKind::Struct { .. } | ExprKind::StructMulti { .. } | ExprKind::Variant { .. }
        ) && expression.span.lo().to_u32() <= ident.span.lo().to_u32()
            && colon.span.hi().to_u32() <= expression.span.hi().to_u32()
    })
}

/// Returns whether the colon belongs to a declaration's type annotation.
///
/// A binding, parameter, or aggregate field may share its name with a visible
/// type; the type namespace resolution alone must not turn its annotation into
/// a path.
fn declaration_colon(ast: &Ast, lexed: &Lexed, offset: u32, colon_index: Option<usize>) -> bool {
    if aggregate_at(ast, lexed, offset).is_some() || parameter_at(ast, lexed, offset).is_some() {
        return true;
    }
    let Some(ident_index) = colon_index.and_then(|index| index.checked_sub(1)) else {
        return false;
    };
    let Some(before) = ident_index
        .checked_sub(1)
        .and_then(|index| lexed.tokens.get(index))
    else {
        return false;
    };
    matches!(
        before.kind,
        TokenKind::Let | TokenKind::Mut | TokenKind::Const | TokenKind::Static
    )
}

/// Returns the base of a path whose second `:` was not written yet.
///
/// A single `:` after an identifier that names a visible type is a written
/// prefix of `::`, not a type annotation. A pending prefix, punctuation, or a
/// statement boundary disqualifies it.
fn incomplete_path(
    db: &RootDatabase,
    file: seal_vfs::FileId,
    lexed: &Lexed,
    text: &str,
    offset: u32,
    previous_index: Option<usize>,
) -> Option<TextRange> {
    let colon_index = previous_index?;
    let colon = lexed.tokens.get(colon_index)?;
    if colon.kind != TokenKind::Colon {
        return None;
    }
    let ident = colon_index
        .checked_sub(1)
        .and_then(|index| lexed.tokens.get(index))?;
    if !matches!(ident.kind, TokenKind::Ident(_)) {
        return None;
    }
    if ident.span.hi().to_u32() != colon.span.lo().to_u32() {
        return None;
    }
    let between = text.get(colon.span.hi().to_usize()..offset as usize)?;
    if between.contains(['\n', ';', '{', '}']) {
        return None;
    }
    let name = text.get(ident.span.lo().to_usize()..ident.span.hi().to_usize())?;
    if name.is_empty() {
        return None;
    }
    super::members::resolve_named_item(db, file, name, Namespace::Type)
        .or_else(|| super::members::resolve_named_item(db, file, name, Namespace::Trait))?;
    Some(range(ident.span))
}

/// Returns the base name immediately before a `::` token.
fn path_base(lexed: &Lexed, colon_index: usize) -> Option<TextRange> {
    lexed.tokens[..colon_index]
        .iter()
        .rev()
        .find(|token| is_word(token.kind))
        .map(|token| range(token.span))
}

/// Returns the receiver expression ending at the dot at `dot_index`.
fn receiver_before(ast: &Ast, lexed: &Lexed, dot_index: usize) -> Option<TextRange> {
    let dot = lexed.tokens.get(dot_index)?;
    let dot_start = dot.span.lo().to_u32();
    let mut best: Option<TextRange> = None;
    for expression in ast.expr_arena().iter() {
        if expression.span.hi().to_u32() > dot_start {
            continue;
        }
        let candidate = range(expression.span);
        let separated = lexed.tokens.iter().any(|token| {
            token.kind != TokenKind::Eof
                && token.span.lo().to_u32() >= candidate.end
                && token.span.hi().to_u32() <= dot_start
        });
        if separated {
            continue;
        }
        if best.is_none_or(|best| {
            candidate.end > best.end || (candidate.end == best.end && candidate.start < best.start)
        }) {
            best = Some(candidate);
        }
    }
    best.or_else(|| receiver_from_tokens(lexed, dot_index))
}

/// Returns a receiver range from tokens when the expression arena has none.
fn receiver_from_tokens(lexed: &Lexed, dot_index: usize) -> Option<TextRange> {
    let mut index = dot_index.checked_sub(1)?;
    while lexed.tokens.get(index)?.kind == TokenKind::Eof {
        index = index.checked_sub(1)?;
    }
    let last = &lexed.tokens[index];
    if matches!(
        last.kind,
        TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace
    ) {
        let open = matching_open(lexed, index)?;
        let mut start = open;
        if start > 0 && is_word(lexed.tokens[start - 1].kind) {
            start -= 1;
        }
        return Some(TextRange::new(
            lexed.tokens[start].span.lo().to_u32(),
            last.span.hi().to_u32(),
        ));
    }
    if matches!(
        last.kind,
        TokenKind::Float { .. }
            | TokenKind::Int { .. }
            | TokenKind::Str(_)
            | TokenKind::CStr(_)
            | TokenKind::Char(_)
    ) {
        return Some(range(last.span));
    }
    if is_word(last.kind) {
        let mut start = index;
        while start >= 2
            && lexed.tokens[start - 1].kind == TokenKind::ColonColon
            && is_word(lexed.tokens[start - 2].kind)
        {
            start -= 2;
        }
        return Some(TextRange::new(
            lexed.tokens[start].span.lo().to_u32(),
            last.span.hi().to_u32(),
        ));
    }
    None
}

/// Returns the index of the opening delimiter matching `close`.
fn matching_open(lexed: &Lexed, close: usize) -> Option<usize> {
    let close_kind = lexed.tokens[close].kind;
    let open_kind = match close_kind {
        TokenKind::RParen => TokenKind::LParen,
        TokenKind::RBracket => TokenKind::LBracket,
        TokenKind::RBrace => TokenKind::LBrace,
        _ => return None,
    };
    let mut depth = 0usize;
    for index in (0..=close).rev() {
        let kind = lexed.tokens[index].kind;
        if kind == close_kind {
            depth += 1;
        } else if kind == open_kind {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

/// Returns a symbol's source text.
fn slice(text: &str, span: Span) -> String {
    text.get(span.lo().to_usize()..span.hi().to_usize())
        .unwrap_or("")
        .to_owned()
}

/// Returns whether the caret is inside an attribute form.
fn in_attribute(lexed: &Lexed, offset: u32, previous: Option<&Token>) -> bool {
    if previous.is_some_and(|token| token.kind == TokenKind::At) {
        return true;
    }
    let mut depth = 0usize;
    for token in lexed.tokens.iter().rev() {
        if token.span.lo().to_u32() >= offset {
            continue;
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket => depth += 1,
            TokenKind::RParen | TokenKind::RBracket => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return false;
                }
            }
            TokenKind::At => return true,
            TokenKind::Semicolon | TokenKind::LBrace | TokenKind::RBrace if depth == 0 => {
                return false;
            }
            _ => {}
        }
    }
    false
}

/// Returns whether the caret is inside a `use` item.
fn in_use_item(ast: &Ast, offset: u32) -> bool {
    ast.program().items().iter().any(|id| {
        matches!(ast.item(*id).kind, ItemKind::Use(_)) && contains(ast.item(*id).span, offset)
    })
}

/// Returns whether the current line starts with an unfinished `use`.
fn unfinished_use(text: &str, offset: u32) -> bool {
    let start = line_start(text, offset);
    let line = text.get(start..offset as usize).unwrap_or("").trim_start();
    if !(line == "use" || line.starts_with("use ")) {
        return false;
    }
    !line.contains(';')
}

/// Classifies the current `use` component.
fn use_context(lexed: &Lexed, offset: u32, previous: Option<&Token>) -> UseContext {
    if previous.is_some_and(|token| token.kind == TokenKind::LBrace) {
        return UseContext::Group;
    }
    if previous.is_some_and(|token| token.kind == TokenKind::ColonColon) {
        return UseContext::Segments;
    }
    let mut seen_colon = false;
    for token in lexed.tokens.iter().rev() {
        if token.span.lo().to_u32() >= offset {
            continue;
        }
        match token.kind {
            TokenKind::ColonColon => seen_colon = true,
            TokenKind::LBrace => return UseContext::Group,
            TokenKind::Semicolon | TokenKind::RBrace => break,
            _ => {}
        }
    }
    if seen_colon {
        UseContext::Segments
    } else {
        UseContext::Start
    }
}

/// Returns the type position when a type node covers the caret.
fn type_at(ast: &Ast, offset: u32) -> Option<TypePosition> {
    let mut found: Option<(u32, TypePosition)> = None;
    for (id, _) in ast.type_arena().iter_enumerated() {
        let span = ast.ty(id).span;
        if span.lo().to_u32() <= offset && offset <= span.hi().to_u32() {
            let len = span.len();
            if found.is_none_or(|(best, _)| len < best) {
                found = Some((len, TypePosition::default()));
            }
        }
    }
    found.map(|(_, position)| position)
}

/// Returns the parameter context when the caret is in a declaration list.
fn parameter_at(ast: &Ast, lexed: &Lexed, offset: u32) -> Option<ParameterContext> {
    for (_, item) in ast.item_arena().iter_enumerated() {
        let (name_span, body_start, method) = match &item.kind {
            ItemKind::Func(function) => (
                function.name_span,
                ast.block(function.body).span.lo().to_u32(),
                false,
            ),
            ItemKind::TraitMethod(method_decl) => (
                method_decl.name_span,
                method_decl.body.map_or(item.span.hi().to_u32(), |body| {
                    ast.block(body).span.lo().to_u32()
                }),
                true,
            ),
            _ => continue,
        };
        if offset < name_span.hi().to_u32() || offset >= body_start {
            continue;
        }
        let Some(open) = lexed.tokens.iter().find(|token| {
            token.kind == TokenKind::LParen
                && token.span.lo().to_u32() >= name_span.hi().to_u32()
                && token.span.lo().to_u32() < body_start
        }) else {
            continue;
        };
        let open_at = open.span.lo().to_u32();
        if offset <= open_at {
            continue;
        }
        let mut depth = 0usize;
        for token in &lexed.tokens {
            if token.span.lo().to_u32() < open_at {
                continue;
            }
            match token.kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        if offset <= token.span.lo().to_u32() {
                            let method = method
                                || ast.item_arena().iter_enumerated().any(|(outer, _)| {
                                    matches!(ast.item(outer).kind, ItemKind::Impl(_))
                                        && contains(ast.item(outer).span, offset)
                                });
                            return Some(ParameterContext { method });
                        }
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// Returns the aggregate body context.
fn aggregate_at(ast: &Ast, lexed: &Lexed, offset: u32) -> Option<AggregateBodyContext> {
    let mut best: Option<(u32, AggregateBodyContext)> = None;
    for (_, item) in ast.item_arena().iter_enumerated() {
        if !contains(item.span, offset) {
            continue;
        }
        let kind = match item.kind {
            ItemKind::Struct(_) => AggregateKind::Struct,
            ItemKind::Union(_) => AggregateKind::Union,
            ItemKind::Enum(_) => AggregateKind::Enum,
            _ => continue,
        };
        let Some(open) = lexed.tokens.iter().find(|token| {
            token.kind == TokenKind::LBrace
                && token.span.lo().to_u32() >= item.span.lo().to_u32()
                && token.span.lo().to_u32() < offset
        }) else {
            continue;
        };
        if offset < open.span.hi().to_u32() || offset >= item.span.hi().to_u32() {
            continue;
        }
        let len = item.span.len();
        if best.is_none_or(|(best, _)| len < best) {
            best = Some((len, AggregateBodyContext { kind }));
        }
    }
    best.map(|(_, context)| context)
}

/// Returns the item-prefix context.
fn item_prefix(
    ast: &Ast,
    lexed: &Lexed,
    text: &str,
    offset: u32,
    previous: Option<&Token>,
) -> Option<ItemPrefixContext> {
    let containing = smallest_item(ast, offset);
    if containing.is_some_and(|id| {
        matches!(
            ast.item(id).kind,
            ItemKind::Func(_) | ItemKind::TraitMethod(_)
        ) && item_body_contains(ast, id, offset)
    }) {
        return None;
    }
    let container = match containing.map(|id| &ast.item(id).kind) {
        Some(ItemKind::Impl(_)) => ItemContainer::Impl,
        Some(ItemKind::Trait(_)) => ItemContainer::Trait,
        Some(ItemKind::ExternBlock(_)) => ItemContainer::Extern,
        Some(ItemKind::Error) | None => ItemContainer::TopLevel,
        Some(_) => return None,
    };
    let depth = brace_depth(lexed, offset);
    if depth > 0 && matches!(container, ItemContainer::TopLevel) {
        return None;
    }
    let start = line_start(text, offset);
    let mut before = text.get(start..offset as usize).unwrap_or("").to_owned();
    while before
        .chars()
        .last()
        .is_some_and(seal_unicode::is_ident_continue)
    {
        before.pop();
    }
    if modifier_prefix(&before) || boundary_after(previous) {
        Some(ItemPrefixContext { container })
    } else {
        None
    }
}

/// Returns whether the text before the caret contains only item modifiers.
fn modifier_prefix(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return true;
    }
    let mut saw_word = false;
    for word in text.split_whitespace() {
        let allowed = matches!(
            word,
            "public" | "internal" | "private" | "unsafe" | "const" | "test" | "bench"
        );
        if allowed {
            saw_word = true;
            continue;
        }
        if word.starts_with('@') {
            saw_word = true;
            continue;
        }
        return false;
    }
    saw_word
}

/// Returns whether the token before the caret ends an item.
fn boundary_after(previous: Option<&Token>) -> bool {
    previous.is_some_and(|token| {
        matches!(
            token.kind,
            TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof
        )
    })
}

/// Returns whether the caret is inside a function signature.
fn in_signature(ast: &Ast, offset: u32) -> bool {
    let Some(id) = smallest_item(ast, offset) else {
        return false;
    };
    match &ast.item(id).kind {
        ItemKind::Func(function) => offset < ast.block(function.body).span.lo().to_u32(),
        ItemKind::TraitMethod(method) => method
            .body
            .is_none_or(|body| offset < ast.block(body).span.lo().to_u32()),
        _ => false,
    }
}

/// Returns the smallest item strictly containing `offset`.
fn smallest_item(ast: &Ast, offset: u32) -> Option<seal_ast::ItemId> {
    let mut best: Option<(u32, seal_ast::ItemId)> = None;
    for (id, item) in ast.item_arena().iter_enumerated() {
        let span = item.span;
        if !strictly_contains(span, offset) {
            continue;
        }
        if best.is_none_or(|(len, _)| span.len() < len) {
            best = Some((span.len(), id));
        }
    }
    best.map(|(_, id)| id)
}

/// Returns whether an item's body contains the caret.
fn item_body_contains(ast: &Ast, id: seal_ast::ItemId, offset: u32) -> bool {
    match &ast.item(id).kind {
        ItemKind::Func(function) => contains(ast.block(function.body).span, offset),
        ItemKind::TraitMethod(method) => method
            .body
            .is_some_and(|body| contains(ast.block(body).span, offset)),
        _ => false,
    }
}

/// Returns whether the expression starts a statement.
fn statement_start(ast: &Ast, _lexed: &Lexed, _offset: u32, previous: Option<&Token>) -> bool {
    let _ = ast;
    previous.is_none_or(|token| {
        matches!(
            token.kind,
            TokenKind::Semicolon
                | TokenKind::LBrace
                | TokenKind::RBrace
                | TokenKind::FatArrow
                | TokenKind::Return
        )
    })
}

/// Returns the brace depth before `offset`.
fn brace_depth(lexed: &Lexed, offset: u32) -> usize {
    let mut depth = 0usize;
    for token in &lexed.tokens {
        if token.span.hi().to_u32() > offset || token.kind == TokenKind::Eof {
            break;
        }
        match token.kind {
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

/// Returns the byte offset where the line containing `offset` starts.
fn line_start(text: &str, offset: u32) -> usize {
    text.get(..offset as usize)
        .and_then(|prefix| prefix.rfind('\n').map(|index| index + 1))
        .unwrap_or(0)
}

/// Returns whether `offset` is strictly inside a span.
fn strictly_contains(span: Span, offset: u32) -> bool {
    span.lo().to_u32() <= offset && offset < span.hi().to_u32()
}

/// Returns whether `offset` is inside a span, including its end.
fn contains(span: Span, offset: u32) -> bool {
    span.lo().to_u32() <= offset && offset <= span.hi().to_u32()
}

/// Converts a span to a VFS range.
fn range(span: Span) -> TextRange {
    TextRange::new(span.lo().to_u32(), span.hi().to_u32())
}

#[cfg(test)]
mod tests {
    use super::{AggregateKind, CursorContext, PathContext, classify};
    use crate::lex;
    use seal_ide_db::RootDatabase;
    use seal_vfs::{FileId, VfsPath};

    fn parse(source: &str) -> (RootDatabase, FileId) {
        let mut db = RootDatabase::new();
        let path = VfsPath::parse("/ws/main.sl").expect("path");
        let mut batch = seal_vfs::ChangeBatch::new();
        batch.push(seal_vfs::Change::SetOverlay {
            path,
            text: std::sync::Arc::from(source),
            version: 1,
        });
        let change = seal_vfs::Vfs::new().apply(&batch);
        let file = change.changed[0].id;
        db.set_file_text(file, std::sync::Arc::from(source));
        (db, file)
    }

    fn context(source: &str, offset: usize) -> CursorContext {
        let (db, file) = parse(source);
        let parse = db.parse(file).expect("parse");
        let lexed = lex::lex(&db, file, source).expect("lex");
        classify(&db, file, &parse, &lexed, source, offset as u32).context
    }

    #[test]
    fn an_expression_start_is_an_expression() {
        let source = "func main() {  }";
        let offset = source.find(" {  }").expect("body") + 3;
        assert!(matches!(
            context(source, offset),
            CursorContext::Expression(_)
        ));
    }

    #[test]
    fn a_type_annotation_is_a_type() {
        let source = "func main() { let value: Poi }";
        let offset = source.find("Poi").expect("type") + 3;
        assert!(matches!(context(source, offset), CursorContext::Type(_)));
    }

    #[test]
    fn a_path_after_colons_is_associated() {
        let source = "use app::";
        assert!(matches!(
            context(source, source.len()),
            CursorContext::UsePath(_)
        ));
        let source = "func main() { app:: }";
        let offset = source.find("app::").expect("path") + 5;
        assert!(matches!(
            context(source, offset),
            CursorContext::Path(PathContext::Associated { .. })
        ));
    }

    #[test]
    fn a_member_access_is_a_member() {
        let source = "func main() { value. }";
        let offset = source.find("value.").expect("member") + 6;
        assert!(matches!(
            context(source, offset),
            CursorContext::Member { .. }
        ));
    }

    #[test]
    fn a_string_or_comment_is_suppressed() {
        let source = "func main() { let value = \"text\"; }";
        let offset = source.find("text").expect("string") + 2;
        assert_eq!(context(source, offset), CursorContext::Suppressed);
        let source = "// comment\nfunc main() {}";
        let offset = source.find("comment").expect("comment") + 2;
        assert_eq!(context(source, offset), CursorContext::Suppressed);
    }

    #[test]
    fn an_item_start_is_an_item_prefix() {
        let source = "func main() {}\n";
        assert!(matches!(
            context(source, source.len()),
            CursorContext::ItemPrefix(_)
        ));
    }

    #[test]
    fn an_aggregate_body_keeps_its_kind() {
        let source = "struct Point { x: i32 }\n";
        let offset = source.find('{').expect("body") + 1;
        assert_eq!(
            context(source, offset),
            CursorContext::AggregateBody(super::AggregateBodyContext {
                kind: AggregateKind::Struct
            })
        );
    }
}

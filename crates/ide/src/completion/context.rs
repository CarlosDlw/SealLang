//! Cursor classification and the replacement range.
//!
//! The classifier uses the significant token before the caret and, when one
//! exists, the innermost recovered syntax node. It never requires a clean
//! parse: a token scan supplies the context for unfinished imports, attributes,
//! item prefixes, and broken expressions.

use seal_ast::{Ast, ExprKind, ForSource, ItemKind, PatternKind, VariantPatternFields};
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
    /// A `{name}` hole of a `format` literal.
    FormatHole(FormatHoleContext),
    /// A region name after a quote.
    ///
    /// The caret follows the quote that starts a region, so the only names that
    /// belong here are the ones the scope declares.
    Region,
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
    /// Whether the caret follows the block of an `if` without an `else`.
    pub(crate) after_if: bool,
    /// Whether the caret follows the pattern of a `for` header.
    pub(crate) after_for: bool,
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
    /// The scrutinee, initializer, or declared type when the position has one.
    pub(crate) scrutinee: Option<TextRange>,
    /// Whether the caret is at a named field of a struct or variant pattern.
    pub(crate) fields: bool,
    /// The field names already written in that pattern.
    pub(crate) written: Vec<String>,
    /// The variant written before the field list, when there is one.
    pub(crate) variant: Option<String>,
    /// Whether the pattern introduces bindings in a `let`, parameter, or
    /// closure-parameter position.
    pub(crate) bindings: bool,
}

/// The namespaces a path position accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PathWanted {
    /// Values: functions, constants, statics, and variants.
    pub(crate) values: bool,
    /// Types and traits.
    pub(crate) types: bool,
    /// Macros, which only `use` paths import.
    pub(crate) macros: bool,
    /// Pattern positions accept variants only.
    pub(crate) variants_only: bool,
}

impl PathWanted {
    /// Both namespaces, as an expression or a `use` path accepts.
    pub(crate) const ALL: Self = Self {
        values: true,
        types: true,
        macros: true,
        variants_only: false,
    };
    /// Values only.
    pub(crate) const VALUES: Self = Self {
        values: true,
        types: false,
        macros: false,
        variants_only: false,
    };
    /// Types and traits only.
    pub(crate) const TYPES: Self = Self {
        values: false,
        types: true,
        macros: false,
        variants_only: false,
    };
    /// Variants only, as a pattern accepts.
    pub(crate) const PATTERN: Self = Self {
        values: true,
        types: false,
        macros: false,
        variants_only: true,
    };

    /// Returns the namespaces a module path accepts, given this answer.
    ///
    /// A module path in an expression position is not a value yet: `app::Point`
    /// becomes one through the associated item or the struct literal written
    /// after it, so a type name is a legal head of that continuation. Offering
    /// only values there would leave `std::log::Terminal::new()` impossible to
    /// type, since the struct would never be suggested. A type position keeps
    /// its own answer, and a pattern stays restricted to variants.
    pub(crate) fn as_module_path(self) -> Self {
        Self {
            values: self.values,
            types: self.types || self.values,
            macros: self.macros,
            variants_only: self.variants_only,
        }
    }
}

/// What a path after `::` is expected to produce.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PathContext {
    /// A path whose base is a module path, resolved from the first segment.
    Module {
        /// The segments written before the caret, outermost first.
        segments: Vec<String>,
        /// The namespaces the position accepts.
        wanted: PathWanted,
    },
    /// A path whose base is a type name.
    Associated {
        /// The range of the base type name.
        base: TextRange,
        /// Whether the source stopped after the first `:` of the separator.
        missing_separator: bool,
        /// The namespaces the position accepts.
        wanted: PathWanted,
    },
}

/// The part of a `use` item the caret is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UseContext {
    /// The first segment.
    Start,
    /// A segment after `::`.
    Segments {
        /// The module prefix written before the caret.
        prefix: Vec<String>,
    },
    /// A `{...}` group.
    Group {
        /// The module prefix written before the group.
        prefix: Vec<String>,
    },
}

/// Which catalog a configuration string belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CfgValueKind {
    /// A Cargo-style feature name.
    Feature,
    /// An environment variable name.
    Env,
    /// A target operating system.
    Os,
    /// A target architecture.
    Arch,
    /// A target environment.
    TargetEnv,
    /// A target pointer width.
    PointerWidth,
}

/// The part of an attribute the caret is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AttributeContext {
    /// The attribute name after the `@` at this offset.
    Name {
        /// The start offset of the `@` token.
        at: u32,
    },
    /// The argument list, where no catalog applies.
    Arguments,
    /// A `cfg(...)` condition key.
    CfgAtom,
    /// The key after `target.` in a `cfg(...)` condition.
    CfgTargetKey,
    /// A string literal in a `cfg(...)` condition.
    CfgValue(CfgValueKind),
    /// A named argument of `deprecated(...)`.
    DeprecatedArgument,
    /// A derive name in `@derive(...)`.
    Derive {
        /// The derive names already written before the caret.
        written: Vec<String>,
    },
    /// A top-level argument key of `@supermacro(...)`.
    SupermacroArgument,
    /// A capability name in `capabilities(...)`.
    SupermacroCapabilities {
        /// The capability names already written in the same call.
        written: Vec<String>,
    },
    /// A budget key in `budget(...)`.
    SupermacroBudget,
    /// A form name after `form =`.
    SupermacroForm,
    /// The helper syntax in `helper(...)`.
    SupermacroHelper,
    /// The kind of a `signature(...)` entry, after its `:`.
    SupermacroSignatureKind,
    /// The cardinality marker of a `signature(...)` entry, after its kind.
    SupermacroSignatureMarker,
}

/// A `{name}` hole of a `format` literal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FormatHoleContext {
    /// The `field` labels the call writes, in source order.
    pub(crate) fields: Vec<String>,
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
    let previous_index = previous_token_index(lexed, offset, token_index);
    let previous = previous_index.map(|index| &lexed.tokens[index]);
    let ast = &parse.ast;

    if let Some(context) = attribute_context(lexed, text, offset, previous) {
        // A marker is written after the kind the caret is inside, so the kind's
        // own prefix must not filter the markers out.
        let (prefix, replace) = match context {
            AttributeContext::SupermacroSignatureMarker => ("", TextRange::empty(offset)),
            _ => (prefix, replace),
        };
        return Cursor {
            context: CursorContext::Attribute(context),
            prefix,
            replace,
        };
    }
    // A `format` hole is inside a string literal, which is otherwise a place
    // where nothing can be inserted, so it is classified before that rule.
    // A region is written with a leading quote and no closing one, so the
    // prefix alone decides. It is classified before the rules that suppress a
    // position: the opening quote is not an identifier.
    let quote_before = text
        .get(..offset as usize)
        .is_some_and(|before| before.ends_with('\''));
    if quote_before || prefix.starts_with('\'') {
        return Cursor {
            context: CursorContext::Region,
            prefix,
            replace,
        };
    }
    if let Some(hole) = format_hole(db, file, lexed, text, offset) {
        return Cursor {
            context: CursorContext::FormatHole(hole),
            prefix,
            replace,
        };
    }
    if suppressed(lexed, text, offset) {
        return Cursor {
            context: CursorContext::Suppressed,
            prefix,
            replace,
        };
    }
    if in_use_item(ast, offset) || unfinished_use(text, offset) {
        if suppressed_use_alias(lexed, text, offset) {
            return Cursor {
                context: CursorContext::Suppressed,
                prefix,
                replace,
            };
        }
        let context = use_context(lexed, text, offset, previous);
        return Cursor {
            context: CursorContext::UsePath(context),
            prefix,
            replace,
        };
    }
    if previous.is_some_and(|token| token.kind == TokenKind::ColonColon) {
        let index = previous_index.unwrap_or(0);
        let (segments, start) = path_segments(lexed, text, index);
        let base = path_base(lexed, index);
        let wanted_start = base.map_or(start, |base| base.start);
        let wanted = match qualified_trait_start(lexed, index) {
            Some(open) if preceded_by_type_token(lexed, open) => PathWanted::TYPES,
            Some(_) => PathWanted::VALUES,
            None => path_wanted(
                ast,
                lexed,
                previous_index,
                offset,
                wanted_start,
                previous,
                text,
            ),
        };
        let associated = base.is_some_and(|base| {
            let name = text
                .get(base.start as usize..base.end as usize)
                .unwrap_or_default();
            if name == "Self"
                || super::scope::generic_param_in_scope(db, ast, offset, name)
                // A primitive has no declaration, so `i32::default()` is an
                // associated path even though the name resolves to nothing.
                || super::members::primitive_or_intrinsic(name)
                || super::members::resolve_named_item_at(
                    db,
                    file,
                    name,
                    Namespace::Type,
                    offset,
                )
                .is_some()
                || super::members::resolve_named_item_at(
                    db,
                    file,
                    name,
                    Namespace::Trait,
                    offset,
                )
                .is_some()
                || super::paths::qualified_path(text, base).is_some_and(|segments| {
                    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
                    super::paths::resolve_type_path(db, file, Some(offset), &segments).is_some()
                })
            {
                return true;
            }
            // Without a project there is no module tree to consult, so a
            // capitalized base is the only available signal for a type.
            db.project().is_none() && name.starts_with(char::is_uppercase)
        });
        let context = match (associated, base) {
            (true, Some(base)) => PathContext::Associated {
                base,
                missing_separator: false,
                wanted,
            },
            _ => PathContext::Module { segments, wanted },
        };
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
                    ..ExpressionPosition::default()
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
            let wanted = path_wanted(
                ast,
                lexed,
                previous_index,
                offset,
                base.start,
                previous,
                text,
            );
            return Cursor {
                context: CursorContext::Path(PathContext::Associated {
                    base,
                    missing_separator: true,
                    wanted,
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
                    .and_then(|index| receiver_range(lexed, Some(ast), index, text))
                    .unwrap_or_else(|| TextRange::empty(offset)),
            },
            prefix,
            replace,
        };
    }
    if in_where_clause(ast, offset, text) {
        return Cursor {
            context: CursorContext::Type(TypePosition::default()),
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
    if let Some(pattern) = pattern_context(ast, lexed, previous_index, offset, previous, text) {
        return Cursor {
            context: CursorContext::Pattern(pattern),
            prefix,
            replace,
        };
    }
    if closure_parameter_at(ast, lexed, offset) {
        return Cursor {
            context: CursorContext::Pattern(PatternPosition {
                bindings: true,
                ..PatternPosition::default()
            }),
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
    if in_type_alias_value(lexed, text, offset) {
        return Cursor {
            context: CursorContext::Type(TypePosition::default()),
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
    if previous.is_some_and(|token| token.kind == TokenKind::Colon)
        && crate::macros::context(db, file, offset)
            .is_some_and(|context| context.region == crate::macros::MacroRegion::Signature)
    {
        return Cursor {
            context: CursorContext::Type(TypePosition::default()),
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
        if crate::macros::context(db, file, offset)
            .is_some_and(|context| context.region == crate::macros::MacroRegion::Signature)
        {
            return Cursor {
                context: CursorContext::Type(TypePosition::default()),
                prefix,
                replace,
            };
        }
        return Cursor {
            context: CursorContext::Suppressed,
            prefix,
            replace,
        };
    }
    // Inside a macro call the declaration decides what the caret writes: a `ty`
    // entry takes a type, a `pat` entry a pattern, and every other kind a value.
    // The syntactic contexts above still win, so a member access or a path
    // inside an argument keeps its own completion.
    if let Some(kind) = crate::signature::kind_at(db, file, offset) {
        let context = match kind {
            seal_attributes::SignatureKind::Ty => CursorContext::Type(TypePosition::default()),
            seal_attributes::SignatureKind::Pat => {
                CursorContext::Pattern(PatternPosition::default())
            }
            _ => CursorContext::Expression(ExpressionPosition {
                statement_start: statement_start(ast, lexed, offset, previous),
                after_if: after_if_block(ast, text, offset),
                after_for: after_for_pattern(lexed, text, offset),
            }),
        };
        return Cursor {
            context,
            prefix,
            replace,
        };
    }
    Cursor {
        context: CursorContext::Expression(ExpressionPosition {
            statement_start: statement_start(ast, lexed, offset, previous),
            after_if: after_if_block(ast, text, offset),
            after_for: after_for_pattern(lexed, text, offset),
        }),
        prefix,
        replace,
    }
}

/// Returns the `format` hole the caret is inside, when there is one.
///
/// A hole is a `{` the literal has not closed yet, and `{{` is an escaped brace
/// rather than a hole. The labels come from the call's own `field` arguments,
/// so the editor offers exactly the names the macro body will look up.
fn format_hole(
    db: &RootDatabase,
    file: seal_vfs::FileId,
    lexed: &Lexed,
    text: &str,
    offset: u32,
) -> Option<FormatHoleContext> {
    let token = lexed.tokens.iter().find(|token| {
        matches!(token.kind, TokenKind::Str(_))
            && token.span.lo().to_u32() < offset
            && offset <= token.span.hi().to_u32()
    })?;
    let written = text.get(token.span.lo().to_usize()..offset as usize)?;
    let mut open = false;
    let mut chars = written.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
            }
            '{' => open = true,
            '}' => open = false,
            _ => {}
        }
    }
    if !open {
        return None;
    }
    if crate::signature::kind_at(db, file, offset)? != seal_attributes::SignatureKind::Format {
        return None;
    }
    Some(FormatHoleContext {
        fields: crate::signature::field_labels(db, file, offset),
    })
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
            TokenKind::Char(_) | TokenKind::Byte(_) => {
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
    let literal = literal.strip_prefix('b').unwrap_or(literal);
    let literal = literal.trim_end_matches(['c', 'b']);
    literal.len() >= 2
        && ((literal.starts_with('"') && literal.ends_with('"'))
            || (literal.starts_with('\'') && literal.ends_with('\'')))
}

/// Returns whether the token starts a type that is still being written.
fn starts_type(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Colon
            | TokenKind::Arrow
            | TokenKind::As
            | TokenKind::Dyn
            | TokenKind::Where
            | TokenKind::Impl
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
    let preceded_by_name = lexed.tokens[..bang]
        .iter()
        .rev()
        .find(|token| token.kind != TokenKind::Eof)
        .is_some_and(|token| matches!(token.kind, TokenKind::Ident(_)));
    if !preceded_by_name {
        return false;
    }
    // Only the name being typed may follow the bang. A bang from an earlier
    // invocation with a completed argument list does not make a later position
    // a macro name.
    let mut words = 0usize;
    for token in &lexed.tokens[bang + 1..] {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        match token.kind {
            TokenKind::Eof => {}
            TokenKind::Ident(_) => {
                words += 1;
                if words > 1 {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// Returns the pattern position when the caret is inside a pattern.
///
/// The pattern arena covers every pattern the parser recovered. The keyword
/// check catches the empty pattern that starts a `let`, `if let`, `while let`,
/// or `for` before the parser can build a node.
fn pattern_context(
    ast: &Ast,
    lexed: &Lexed,
    previous_index: Option<usize>,
    offset: u32,
    previous: Option<&Token>,
    text: &str,
) -> Option<PatternPosition> {
    let pattern = ast
        .pattern_arena()
        .iter()
        .filter(|pattern| contains(pattern.span, offset))
        .min_by_key(|pattern| pattern.span.len());
    let braces = pattern.is_none() && previous.is_some_and(|token| token.kind == TokenKind::LBrace);
    let (match_arm, mut scrutinee) = pattern_scrutinee(ast, offset);
    if braces && scrutinee.is_none() {
        // The match body may still be open, so the parser has no expression
        // node to search. The tokens before the brace still prove which
        // expression the arm matches.
        scrutinee = previous_index.and_then(|index| token_match_scrutinee(lexed, text, index));
    }
    let empty_match_arm = braces && scrutinee.is_some();
    if pattern.is_none()
        && !empty_match_arm
        && !previous.is_some_and(|token| matches!(token.kind, TokenKind::Let | TokenKind::For))
    {
        return None;
    }
    let mut position = PatternPosition {
        match_arm,
        scrutinee,
        bindings: binding_pattern_position(ast, lexed, offset),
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

/// Returns the scrutinee of the `match` whose body starts at `brace_index`.
///
/// This is the token-scan fallback for an unfinished match: without a closing
/// brace the parser may not build the expression, but the `match` keyword and
/// the expression between it and the brace are still in the token stream.
fn token_match_scrutinee(lexed: &Lexed, text: &str, brace_index: usize) -> Option<TextRange> {
    let mut depth = 0usize;
    let mut scrutinee = None;
    for index in (0..brace_index).rev() {
        match lexed.tokens[index].kind {
            TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket => depth += 1,
            TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            TokenKind::Match if depth == 0 => {
                scrutinee = Some(index + 1);
                break;
            }
            TokenKind::Semicolon if depth == 0 => break,
            _ => {}
        }
    }
    let first = scrutinee?;
    let start = lexed.tokens.get(first)?.span.lo().to_u32();
    let end = lexed.tokens[brace_index].span.lo().to_u32();
    let expression = text.get(start as usize..end as usize)?;
    let leading = expression.len() - expression.trim_start().len();
    let trailing = expression.len() - expression.trim_end().len();
    let start = start + leading as u32;
    let end = end.saturating_sub(trailing as u32);
    (start < end).then(|| TextRange::new(start, end))
}

/// Returns whether the pattern is a match arm and its scrutinee.
fn pattern_scrutinee(ast: &Ast, offset: u32) -> (bool, Option<TextRange>) {
    let mut best: Option<(u32, bool, TextRange)> = None;
    let mut consider = |len: u32, match_arm: bool, scrutinee: TextRange| {
        if best.is_none_or(|(best, _, _)| len < best) {
            best = Some((len, match_arm, scrutinee));
        }
    };
    for expression in ast.expr_arena().iter() {
        let (applicable, match_arm, scrutinee) = match &expression.kind {
            ExprKind::Match { scrutinee, arms } => (
                contains(expression.span, offset),
                arms.iter().any(|arm| contains(arm.span, offset)),
                range(ast.expr(*scrutinee).span),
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
                range(ast.expr(*scrutinee).span),
            ),
            ExprKind::Closure { params, .. } => {
                let found = params.iter().find_map(|param| {
                    (contains(ast.pattern(param.pattern).span, offset))
                        .then_some(param.ty)
                        .flatten()
                        .map(|ty| range(ast.ty(ty).span))
                });
                match found {
                    Some(scrutinee) => (true, false, scrutinee),
                    None => continue,
                }
            }
            _ => continue,
        };
        if applicable {
            consider(expression.span.len(), match_arm, scrutinee);
        }
    }
    for statement in ast.stmt_arena().iter() {
        let scrutinee = match &statement.kind {
            seal_ast::StmtKind::WhileLet {
                pattern,
                scrutinee,
                body,
            } => {
                let applicable = contains(ast.pattern(*pattern).span, offset)
                    || (contains(statement.span, offset)
                        && offset < ast.block(*body).span.lo().to_u32());
                applicable.then(|| range(ast.expr(*scrutinee).span))
            }
            seal_ast::StmtKind::Let(binding) => {
                let applicable = contains(statement.span, offset)
                    && binding
                        .init
                        .is_none_or(|init| offset < ast.expr(init).span.lo().to_u32());
                applicable
                    .then(|| {
                        binding
                            .ty
                            .map(|ty| range(ast.ty(ty).span))
                            .or_else(|| binding.init.map(|init| range(ast.expr(init).span)))
                    })
                    .flatten()
            }
            seal_ast::StmtKind::For {
                pattern,
                source: ForSource::Expr(source),
                body,
            } => {
                let applicable = contains(ast.pattern(*pattern).span, offset)
                    || (contains(statement.span, offset)
                        && offset < ast.block(*body).span.lo().to_u32());
                applicable.then(|| range(ast.expr(*source).span))
            }
            _ => None,
        };
        if let Some(scrutinee) = scrutinee {
            consider(statement.span.len(), false, scrutinee);
        }
    }
    for parameter in ast.param_arena().iter() {
        if contains(ast.pattern(parameter.pattern).span, offset) {
            consider(
                parameter.span.len(),
                false,
                range(ast.ty(parameter.ty).span),
            );
        }
    }
    best.map_or((false, None), |(_, arm, scrutinee)| (arm, Some(scrutinee)))
}

/// Returns whether the caret is inside a `let`, parameter, or closure-parameter
/// pattern rather than a match, `if let`, `while let`, or `for` pattern.
fn binding_pattern_position(ast: &Ast, lexed: &Lexed, offset: u32) -> bool {
    for statement in ast.stmt_arena().iter() {
        if let seal_ast::StmtKind::Let(binding) = &statement.kind {
            if contains(statement.span, offset)
                && binding
                    .init
                    .is_none_or(|init| offset < ast.expr(init).span.lo().to_u32())
            {
                return true;
            }
        }
    }
    for parameter in ast.param_arena().iter() {
        if !contains(parameter.span, offset) {
            continue;
        }
        if contains(ast.pattern(parameter.pattern).span, offset)
            || offset < ast.ty(parameter.ty).span.lo().to_u32()
        {
            return true;
        }
    }
    for expression in ast.expr_arena().iter() {
        let ExprKind::Closure { params, .. } = &expression.kind else {
            continue;
        };
        if params.iter().any(|param| {
            contains(ast.pattern(param.pattern).span, offset)
                || param
                    .ty
                    .is_some_and(|ty| offset < ast.ty(ty).span.lo().to_u32())
                    && contains(expression.span, offset)
        }) {
            return true;
        }
    }
    closure_parameter_at(ast, lexed, offset)
}

/// Returns whether the caret is inside an open closure parameter list.
fn closure_parameter_at(ast: &Ast, lexed: &Lexed, offset: u32) -> bool {
    for expression in ast.expr_arena().iter() {
        let ExprKind::Closure { body, .. } = &expression.kind else {
            continue;
        };
        let start = expression.span.lo().to_u32();
        let body_start = ast.expr(*body).span.lo().to_u32();
        if !(start < offset && offset < body_start) {
            continue;
        }
        let mut pipes = lexed.tokens.iter().filter(|token| {
            token.kind == TokenKind::Pipe
                && token.span.lo().to_u32() >= start
                && token.span.lo().to_u32() < body_start
        });
        let Some(open) = pipes.next() else {
            continue;
        };
        if offset <= open.span.hi().to_u32() {
            continue;
        }
        let close = pipes.next();
        if close.is_none_or(|close| offset <= close.span.lo().to_u32()) {
            return true;
        }
    }
    false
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
            root_span,
            segments,
            fields,
            ..
        } => (
            fields
                .iter()
                .map(|field| slice(text, field.name_span))
                .collect(),
            // The type is the last segment (`point::Point`), not the module
            // that owns it, so the field list belongs to the struct.
            Some(
                segments
                    .last()
                    .map_or_else(|| range(*root_span), |segment| range(segment.name_span)),
            ),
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
            // The parser cannot know whether `path::Name { .. }` names a
            // variant or a struct in another module, so the owner spans the
            // whole qualified name. The field list decides which one it is.
            Some(TextRange::new(
                type_span.lo().to_u32(),
                name_span.hi().to_u32(),
            )),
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
    // An angle group sits between the base and the separator in two shapes. A
    // turbofish names arguments, as in `Pair::<u8>::`, so the base is the word
    // before the group; a qualified trait path names the trait inside the group,
    // as in `<Counter as Limit>::`, so the base is the word after `as`.
    let before = colon_index.checked_sub(1)?;
    let group = lexed
        .tokens
        .get(before)
        .is_some_and(|token| matches!(token.kind, TokenKind::Gt | TokenKind::Shr))
        .then(|| angle_group_start(lexed, before))
        .flatten();
    let Some(group_start) = group else {
        return last_word(lexed.tokens[..colon_index].iter().rev());
    };
    let inside = &lexed.tokens[group_start + 1..before];
    let as_position = inside.iter().position(|token| token.kind == TokenKind::As);
    match as_position {
        Some(position) => {
            let mut base = None;
            for token in &inside[position + 1..] {
                match token.kind {
                    TokenKind::Ident(_) => base = Some(range(token.span)),
                    TokenKind::Lt => break,
                    _ => {}
                }
            }
            base
        }
        None => last_word(lexed.tokens[..group_start].iter().rev()),
    }
}

/// Returns the index of the `<` that opens the group closed at `close_index`.
fn angle_group_start(lexed: &Lexed, close_index: usize) -> Option<usize> {
    let mut depth = 0usize;
    for index in (0..=close_index).rev() {
        match lexed.tokens[index].kind {
            TokenKind::Gt => depth += 1,
            TokenKind::Shr => depth += 2,
            TokenKind::Lt => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            TokenKind::Shl => {
                depth = depth.checked_sub(2)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// Returns the range of the first word of `tokens`.
fn last_word<'a>(mut tokens: impl Iterator<Item = &'a seal_lexer::Token>) -> Option<TextRange> {
    tokens
        .find(|token| is_word(token.kind))
        .map(|token| range(token.span))
}

/// Returns the receiver expression ending at the dot at `dot_index`.
///
/// The parsed expression arena answers first, because it carries chains such
/// as `object.field` as one range; the token stream answers when the arena has
/// no expression yet, which is what an incomplete buffer produces.
pub(crate) fn receiver_range(
    lexed: &Lexed,
    ast: Option<&Ast>,
    dot_index: usize,
    text: &str,
) -> Option<TextRange> {
    let token = receiver_from_tokens(lexed, dot_index, text);
    let Some(parsed) = ast.and_then(|ast| expression_ending_at(ast, lexed, dot_index)) else {
        return token;
    };
    // A broken access may be recovered as one expression spanning two lines
    // (`text.` on one line, `values` on the next). When the token scan stops on
    // that line, the recovered node belongs to the previous statement.
    if let Some(token) = token {
        let parsed_slice = text
            .get(parsed.start as usize..parsed.end as usize)
            .unwrap_or_default();
        let token_slice = text
            .get(token.start as usize..token.end as usize)
            .unwrap_or_default();
        if parsed_slice.contains('\n') && !token_slice.contains('\n') && token.start > parsed.start
        {
            return Some(token);
        }
    }
    Some(parsed)
}

/// Returns the largest parsed expression that ends at the dot.
fn expression_ending_at(ast: &Ast, lexed: &Lexed, dot_index: usize) -> Option<TextRange> {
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
    best
}

/// Returns a receiver range from tokens when the expression arena has none.
///
/// The scan walks a whole postfix chain: calls, indexing, `?`, paths and
/// turbofish. It follows a dot only when the dot is not separated from the
/// following segment by a line break, so leading-dot multiline chains work and
/// a broken trailing dot does not glue the next statement on.
fn receiver_from_tokens(lexed: &Lexed, dot_index: usize, text: &str) -> Option<TextRange> {
    let mut end = dot_index.checked_sub(1)?;
    while lexed.tokens.get(end)?.kind == TokenKind::Eof {
        end = end.checked_sub(1)?;
    }
    let start = expression_start_at(lexed, end, text)?;
    let last = &lexed.tokens[end];
    Some(TextRange::new(
        lexed.tokens[start].span.lo().to_u32(),
        last.span.hi().to_u32(),
    ))
}

/// Returns the first token index of the expression ending at `end`.
fn expression_start_at(lexed: &Lexed, end: usize, text: &str) -> Option<usize> {
    let token = lexed.tokens.get(end)?;
    let start = match token.kind {
        TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
            let open = matching_open(lexed, end)?;
            let mut start = open;
            if token.kind == TokenKind::RParen {
                if let Some(callee) = callee_start_before(lexed, open, text) {
                    start = callee;
                }
            } else if token.kind == TokenKind::RBracket
                && open > 0
                && !text
                    .get(
                        lexed.tokens[open - 1].span.hi().to_usize()
                            ..lexed.tokens[open].span.lo().to_usize(),
                    )
                    .is_some_and(|gap| gap.contains('\n'))
            {
                let previous = &lexed.tokens[open - 1];
                if matches!(previous.kind, TokenKind::Ident(_)) {
                    start = qualified_start(lexed, open - 1);
                } else if matches!(previous.kind, TokenKind::RParen | TokenKind::RBracket) {
                    if let Some(previous_start) = expression_start_at(lexed, open - 1, text) {
                        start = previous_start;
                    }
                }
            }
            start
        }
        TokenKind::Float { .. }
        | TokenKind::Int { .. }
        | TokenKind::Str(_)
        | TokenKind::CStr(_)
        | TokenKind::Char(_)
        | TokenKind::Byte(_) => end,
        TokenKind::Question => {
            let mut previous = end.checked_sub(1)?;
            while lexed.tokens.get(previous)?.kind == TokenKind::Eof {
                previous = previous.checked_sub(1)?;
            }
            expression_start_at(lexed, previous, text)?
        }
        kind if is_word(kind) => qualified_start(lexed, end),
        _ => return None,
    };
    if start > 0 && lexed.tokens[start - 1].kind == TokenKind::Dot {
        let dot_index = start - 1;
        let dot = &lexed.tokens[dot_index];
        let gap = text.get(dot.span.hi().to_usize()..lexed.tokens[start].span.lo().to_usize());
        if gap.is_some_and(|gap| !gap.contains('\n')) {
            let mut previous = dot_index.checked_sub(1)?;
            while lexed.tokens.get(previous)?.kind == TokenKind::Eof {
                previous = previous.checked_sub(1)?;
            }
            if let Some(previous_start) = expression_start_at(lexed, previous, text) {
                return Some(previous_start);
            }
        }
    }
    Some(start)
}

/// Returns the start of a call's callee written before its `(`.
///
/// A plain callee may be a qualified path; a turbofish callee ends in an angle
/// group whose opening `<` is preceded by `::` and the callee name.
fn callee_start_before(lexed: &Lexed, open: usize, text: &str) -> Option<usize> {
    let before = open.checked_sub(1)?;
    let token = &lexed.tokens[before];
    if token.kind == TokenKind::Gt {
        let group = angle_group_start(lexed, before)?;
        if group >= 2
            && lexed.tokens[group - 1].kind == TokenKind::ColonColon
            && is_word(lexed.tokens[group - 2].kind)
        {
            return Some(qualified_start(lexed, group - 2));
        }
        return None;
    }
    if is_word(token.kind) {
        if matches!(
            token.kind,
            TokenKind::If
                | TokenKind::While
                | TokenKind::Match
                | TokenKind::For
                | TokenKind::Return
                | TokenKind::Let
        ) {
            return None;
        }
        return Some(qualified_start(lexed, before));
    }
    if matches!(token.kind, TokenKind::RParen | TokenKind::RBracket) {
        return expression_start_at(lexed, before, text);
    }
    None
}

/// Returns the first index of the qualified path that ends at `word`.
///
/// Every segment before a `::` belongs to the same receiver, and a segment may
/// carry a turbofish (`Pair::<i32>::make`), so the walk steps over an angle
/// group when one closes right before the separator.
fn qualified_start(lexed: &Lexed, word: usize) -> usize {
    let mut start = word;
    while start >= 2 && lexed.tokens[start - 1].kind == TokenKind::ColonColon {
        let mut before = start - 2;
        if lexed.tokens[before].kind == TokenKind::Gt {
            let Some(open) = angle_group_start(lexed, before) else {
                break;
            };
            before = open;
        }
        if before >= 2
            && lexed.tokens[before - 1].kind == TokenKind::ColonColon
            && is_word(lexed.tokens[before - 2].kind)
        {
            before -= 2;
        }
        if !is_word(lexed.tokens[before].kind) {
            break;
        }
        start = before;
    }
    start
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

/// Returns whether the caret writes the type of a `type` alias.
///
/// The alias value is a type even though the token before it is `=`, which no
/// other position shares: a `const` or `let` writes a value after `=`. The scan
/// walks back to the nearest `=` at the current nesting level and keeps the
/// answer only when the same declaration opened with the `type` keyword, so a
/// declaration the parser could not finish still classifies correctly.
fn in_type_alias_value(lexed: &Lexed, text: &str, offset: u32) -> bool {
    let mut depth = 0usize;
    let mut saw_equals = false;
    for token in lexed.tokens.iter().rev() {
        if token.span.lo().to_u32() >= offset {
            continue;
        }
        match token.kind {
            TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket => depth += 1,
            TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            TokenKind::Semicolon | TokenKind::Comma if depth == 0 && !saw_equals => return false,
            TokenKind::Eq if depth == 0 => saw_equals = true,
            _ => {}
        }
        if saw_equals
            && matches!(token.kind, TokenKind::Ident(_))
            && text
                .get(token.span.lo().to_usize()..token.span.hi().to_usize())
                .is_some_and(|word| word == "type")
        {
            return true;
        }
    }
    false
}

/// Returns whether the caret is inside a declaration's `where` clause.
///
/// A predicate names a type and the traits it must satisfy, so both the
/// constrained type and each bound are type positions. The clause ends at the
/// last predicate, which keeps the body itself out of this answer.
fn in_where_clause(ast: &Ast, offset: u32, text: &str) -> bool {
    ast.item_arena().iter_enumerated().any(|(_, item)| {
        let clause = match &item.kind {
            ItemKind::Func(function) => &function.where_clause,
            ItemKind::Struct(declaration) => &declaration.where_clause,
            ItemKind::Union(declaration) => &declaration.where_clause,
            ItemKind::Enum(declaration) => &declaration.where_clause,
            ItemKind::Impl(declaration) => &declaration.where_clause,
            ItemKind::Trait(declaration) => &declaration.where_clause,
            ItemKind::TraitMethod(declaration) => &declaration.where_clause,
            ItemKind::TypeAlias(declaration) => &declaration.where_clause,
            _ => return false,
        };
        // An absent clause is anchored at its declaration, so the written
        // keyword is what proves the caret is inside a clause at all.
        let start = clause.span.lo().to_u32();
        let end = clause.span.hi().to_u32();
        text.get(start as usize..end as usize)
            .is_some_and(|clause| clause.trim_start().starts_with("where"))
            && start <= offset
            && offset <= end
    })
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

/// Classifies the current `use` component and its module prefix.
fn use_context(lexed: &Lexed, text: &str, offset: u32, _previous: Option<&Token>) -> UseContext {
    let Some(use_index) = use_start(lexed, text, offset) else {
        return UseContext::Start;
    };
    let mut depth = 0usize;
    let mut open_brace = None;
    let mut last_separator = None;
    for (index, token) in lexed.tokens.iter().enumerate().skip(use_index + 1) {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        match token.kind {
            TokenKind::LBrace => {
                depth += 1;
                if depth == 1 {
                    open_brace = Some(index);
                }
            }
            TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    open_brace = None;
                }
            }
            TokenKind::ColonColon if depth == 0 => last_separator = Some(index),
            _ => {}
        }
    }
    if depth > 0 {
        let end = open_brace.unwrap_or(use_index + 1);
        return UseContext::Group {
            prefix: segments_between(lexed, text, use_index + 1, end),
        };
    }
    match last_separator {
        Some(index) => UseContext::Segments {
            prefix: segments_between(lexed, text, use_index + 1, index),
        },
        None => UseContext::Start,
    }
}

/// Returns the index of the `use` keyword that starts the current item.
fn use_start(lexed: &Lexed, text: &str, offset: u32) -> Option<usize> {
    let mut found = None;
    for (index, token) in lexed.tokens.iter().enumerate() {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        if matches!(token.kind, TokenKind::Ident(_)) && slice(text, token.span) == "use" {
            found = Some(index);
        }
    }
    found
}

/// Returns whether the caret follows the `as` of a `use` alias.
fn suppressed_use_alias(lexed: &Lexed, text: &str, offset: u32) -> bool {
    let Some(use_index) = use_start(lexed, text, offset) else {
        return false;
    };
    lexed.tokens[use_index + 1..]
        .iter()
        .take_while(|token| token.span.lo().to_u32() < offset)
        .any(|token| token.kind == TokenKind::As)
}

/// Collects the path segments written between two token indexes.
fn segments_between(lexed: &Lexed, text: &str, start: usize, end: usize) -> Vec<String> {
    let mut segments = Vec::new();
    for index in start..end {
        let Some(token) = lexed.tokens.get(index) else {
            break;
        };
        if !matches!(token.kind, TokenKind::Ident(_)) {
            continue;
        }
        let followed_by_separator = lexed
            .tokens
            .get(index + 1)
            .is_some_and(|next| next.kind == TokenKind::ColonColon);
        if followed_by_separator {
            segments.push(slice(text, token.span));
        }
    }
    segments
}

/// Collects the path segments that end at the `::` at `colon_index`.
fn path_segments(lexed: &Lexed, text: &str, colon_index: usize) -> (Vec<String>, u32) {
    let mut segments = Vec::new();
    let mut index = colon_index;
    let mut start = lexed
        .tokens
        .get(colon_index)
        .map_or(0, |token| token.span.lo().to_u32());
    while let Some(ident_index) = index.checked_sub(1) {
        let Some(ident) = lexed.tokens.get(ident_index) else {
            break;
        };
        if !matches!(ident.kind, TokenKind::Ident(_)) {
            break;
        }
        segments.push(slice(text, ident.span));
        start = ident.span.lo().to_u32();
        let Some(separator) = ident_index
            .checked_sub(1)
            .and_then(|index| lexed.tokens.get(index))
        else {
            break;
        };
        if separator.kind != TokenKind::ColonColon {
            break;
        }
        index = ident_index - 1;
    }
    segments.reverse();
    (segments, start)
}

/// Returns the `<` that opens a qualified trait path (`<T as Trait>::`).
fn qualified_trait_start(lexed: &Lexed, colon_index: usize) -> Option<u32> {
    let close = colon_index.checked_sub(1)?;
    if !matches!(
        lexed.tokens.get(close)?.kind,
        TokenKind::Gt | TokenKind::Shr
    ) {
        return None;
    }
    let open = angle_group_start(lexed, close)?;
    let inside = &lexed.tokens[open + 1..close];
    if !inside.iter().any(|token| token.kind == TokenKind::As) {
        return None;
    }
    Some(lexed.tokens.get(open)?.span.lo().to_u32())
}

/// Returns the namespaces a path starting at `start` accepts.
fn path_wanted(
    ast: &Ast,
    lexed: &Lexed,
    previous_index: Option<usize>,
    offset: u32,
    start: u32,
    previous: Option<&Token>,
    text: &str,
) -> PathWanted {
    if path_in_struct_literal(ast, start) {
        return PathWanted::ALL;
    }
    if type_at(ast, start).is_some()
        || type_at(ast, offset).is_some()
        || preceded_by_type_token(lexed, start)
    {
        return PathWanted::TYPES;
    }
    if pattern_context(ast, lexed, previous_index, offset, previous, text).is_some() {
        return PathWanted::PATTERN;
    }
    if parameter_at(ast, lexed, offset).is_some() || closure_parameter_at(ast, lexed, offset) {
        return PathWanted::PATTERN;
    }
    PathWanted::VALUES
}

/// Returns whether a type-introducing token precedes the path.
fn preceded_by_type_token(lexed: &Lexed, start: u32) -> bool {
    lexed
        .tokens
        .iter()
        .rev()
        .find(|token| token.span.hi().to_u32() <= start && token.kind != TokenKind::Eof)
        .is_some_and(|token| {
            matches!(
                token.kind,
                TokenKind::Colon
                    | TokenKind::Arrow
                    | TokenKind::As
                    | TokenKind::Dyn
                    | TokenKind::Lt
            )
        })
}

/// Returns whether the path is the type of a struct or variant literal.
fn path_in_struct_literal(ast: &Ast, start: u32) -> bool {
    ast.expr_arena()
        .iter()
        .any(|expression| match &expression.kind {
            ExprKind::Struct { name_span, .. } => contains(*name_span, start),
            ExprKind::StructMulti {
                root_span,
                segments,
                ..
            } => {
                contains(*root_span, start)
                    || segments
                        .iter()
                        .any(|segment| contains(segment.name_span, start))
            }
            ExprKind::Variant {
                type_span,
                name_span,
                ..
            } => contains(*type_span, start) || contains(*name_span, start),
            _ => false,
        })
}

/// Classifies the attribute or argument the caret is in, when there is one.
fn attribute_context(
    lexed: &Lexed,
    text: &str,
    offset: u32,
    previous: Option<&Token>,
) -> Option<AttributeContext> {
    if let Some(token) = previous
        && token.kind == TokenKind::At
    {
        return Some(AttributeContext::Name {
            at: token.span.lo().to_u32(),
        });
    }
    let (name, at_index) = enclosing_attribute(lexed, text, offset)?;
    Some(match name.as_str() {
        "cfg" => cfg_context(lexed, text, offset, previous, at_index),
        "deprecated" => deprecated_context(previous),
        "derive" => derive_context(lexed, text, offset, at_index),
        "supermacro" => supermacro_context(lexed, text, offset, at_index),
        _ => AttributeContext::Arguments,
    })
}

/// Classifies the argument list of `@derive(...)`.
///
/// The attribute takes a comma-separated list of derive paths, so the caret is
/// always in a derive position while it is inside the parentheses. The names
/// already followed by a comma are reported so a duplicate is not suggested;
/// the entry still being edited is the completion prefix, not a written name.
fn derive_context(lexed: &Lexed, text: &str, offset: u32, at_index: usize) -> AttributeContext {
    let Some(open) = lexed
        .tokens
        .get(at_index + 2)
        .filter(|token| token.kind == TokenKind::LParen)
    else {
        return AttributeContext::Arguments;
    };
    if offset <= open.span.lo().to_u32() {
        return AttributeContext::Arguments;
    }
    let mut written = Vec::new();
    let mut depth = 0usize;
    let mut pending = None;
    for token in lexed.tokens.iter().skip(at_index + 3) {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            TokenKind::Comma if depth == 0 => {
                if let Some(name) = pending.take() {
                    written.push(name);
                }
            }
            TokenKind::Ident(_) if depth == 0 => pending = Some(slice(text, token.span)),
            TokenKind::ColonColon if depth == 0 => {}
            _ if depth == 0 => pending = None,
            _ => {}
        }
    }
    AttributeContext::Derive { written }
}

/// Classifies the nested argument calls of `@supermacro(...)`.
///
/// The innermost call open before the caret names the catalog. The scan keeps a
/// delimiter stack, so a caret after a nested call closes back to the argument
/// list instead of staying inside the call that just ended.
fn supermacro_context(lexed: &Lexed, text: &str, offset: u32, at_index: usize) -> AttributeContext {
    let Some(open) = lexed
        .tokens
        .get(at_index + 2)
        .filter(|token| token.kind == TokenKind::LParen)
    else {
        return AttributeContext::Arguments;
    };
    if offset <= open.span.lo().to_u32() {
        return AttributeContext::Arguments;
    }
    let mut stack: Vec<(usize, String)> = Vec::new();
    for (index, token) in lexed.tokens.iter().enumerate().skip(at_index + 2) {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        match token.kind {
            TokenKind::LParen => {
                let name = previous_word(lexed, text, index).unwrap_or_default();
                stack.push((index, name));
            }
            TokenKind::RParen => {
                stack.pop();
            }
            _ => {}
        }
    }
    let Some((call_open, name)) = stack.last() else {
        return AttributeContext::Arguments;
    };
    match name.as_str() {
        "capabilities" => AttributeContext::SupermacroCapabilities {
            written: capability_arguments(lexed, text, *call_open, offset),
        },
        "budget" => AttributeContext::SupermacroBudget,
        "helper" => AttributeContext::SupermacroHelper,
        "signature" => signature_entry_context(lexed, text, *call_open, offset),
        "supermacro" if form_value(lexed, text, *call_open, offset) => {
            AttributeContext::SupermacroForm
        }
        "supermacro" => AttributeContext::SupermacroArgument,
        _ => AttributeContext::Arguments,
    }
}

/// Classifies the caret inside one `signature(...)` entry.
///
/// An entry is `name: kind` with an optional marker, so the caret after the `:`
/// writes a kind and the caret after a kind writes a marker. Anywhere else the
/// caret writes the entry's name, which is the author's own identifier and has
/// no catalog.
fn signature_entry_context(
    lexed: &Lexed,
    text: &str,
    open: usize,
    offset: u32,
) -> AttributeContext {
    let mut depth = 0usize;
    let mut last: Option<usize> = None;
    for (index, token) in lexed.tokens.iter().enumerate().skip(open + 1) {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
            }
            TokenKind::Comma if depth == 0 => last = None,
            _ if depth == 0 => last = Some(index),
            _ => {}
        }
    }
    let Some(last) = last else {
        return AttributeContext::Arguments;
    };
    let token = &lexed.tokens[last];
    if token.kind == TokenKind::Colon {
        return AttributeContext::SupermacroSignatureKind;
    }
    let written = slice(text, token.span);
    if seal_attributes::SignatureKind::parse(&written).is_some() {
        return AttributeContext::SupermacroSignatureMarker;
    }
    AttributeContext::Arguments
}

/// Returns the capability names written before the caret in one call.
fn capability_arguments(lexed: &Lexed, text: &str, open: usize, offset: u32) -> Vec<String> {
    let mut written = Vec::new();
    let mut depth = 0usize;
    let mut expect_value = true;
    for token in lexed.tokens.iter().skip(open + 1) {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
            }
            TokenKind::Comma if depth == 0 => expect_value = true,
            TokenKind::Ident(_) if depth == 0 && expect_value => {
                written.push(slice(text, token.span));
                expect_value = false;
            }
            _ => {}
        }
    }
    written
}

/// Returns whether the caret follows the `=` of `form = ...`.
fn form_value(lexed: &Lexed, text: &str, open: usize, offset: u32) -> bool {
    let mut depth = 0usize;
    let mut equals = None;
    for (index, token) in lexed.tokens.iter().enumerate().skip(open + 1) {
        if token.span.lo().to_u32() >= offset {
            break;
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
            }
            TokenKind::Comma if depth == 0 => equals = None,
            TokenKind::Eq if depth == 0 => equals = Some(index),
            _ => {}
        }
    }
    equals
        .and_then(|index| previous_word(lexed, text, index))
        .is_some_and(|name| name == "form")
}

/// Returns the attribute name that encloses the caret and its `@` index.
fn enclosing_attribute(lexed: &Lexed, text: &str, offset: u32) -> Option<(String, usize)> {
    let mut at = None;
    for (index, token) in lexed.tokens.iter().enumerate().rev() {
        if token.span.lo().to_u32() >= offset {
            continue;
        }
        match token.kind {
            TokenKind::At => {
                at = Some(index);
                break;
            }
            TokenKind::Semicolon | TokenKind::LBrace | TokenKind::RBrace => return None,
            _ => {}
        }
    }
    let at = at?;
    let name = lexed.tokens.get(at + 1)?;
    if !matches!(name.kind, TokenKind::Ident(_)) {
        return None;
    }
    // Without an argument list, the attribute is only `@name`; the following
    // declaration is not inside it. A closing parenthesis ends it too, so a
    // caret after `@cfg(flag)` completes the declaration, not the attribute.
    let Some(open) = lexed
        .tokens
        .get(at + 2)
        .filter(|token| token.kind == TokenKind::LParen)
    else {
        return (offset <= name.span.hi().to_u32()).then(|| (slice(text, name.span), at));
    };
    if offset <= open.span.lo().to_u32() {
        return (offset <= name.span.hi().to_u32()).then(|| (slice(text, name.span), at));
    }
    let mut depth = 0usize;
    for token in &lexed.tokens[at + 2..] {
        match token.kind {
            TokenKind::LParen => depth += 1,
            TokenKind::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    if offset > token.span.hi().to_u32() {
                        return None;
                    }
                    break;
                }
            }
            _ => {}
        }
    }
    Some((slice(text, name.span), at))
}

/// Classifies the part of a `cfg(...)` condition.
fn cfg_context(
    lexed: &Lexed,
    text: &str,
    offset: u32,
    previous: Option<&Token>,
    _at_index: usize,
) -> AttributeContext {
    if let Some(kind) = cfg_string_value(lexed, text, offset) {
        return AttributeContext::CfgValue(kind);
    }
    if let Some(kind) = cfg_scalar_value(lexed, text, offset, previous) {
        return AttributeContext::CfgValue(kind);
    }
    if previous.is_some_and(|token| token.kind == TokenKind::Dot) {
        return AttributeContext::CfgTargetKey;
    }
    if previous.is_some_and(|token| {
        matches!(
            token.kind,
            TokenKind::LParen | TokenKind::Comma | TokenKind::AndAnd | TokenKind::OrOr
        )
    }) {
        return AttributeContext::CfgAtom;
    }
    AttributeContext::Arguments
}

/// Returns which configuration catalog a bare value belongs to.
///
/// Only `target.pointer_width` takes a number, so the comparison before the
/// caret names the catalog on its own.
fn cfg_scalar_value(
    lexed: &Lexed,
    text: &str,
    offset: u32,
    previous: Option<&Token>,
) -> Option<CfgValueKind> {
    let comparison =
        match previous.filter(|token| matches!(token.kind, TokenKind::EqEq | TokenKind::NotEq)) {
            Some(token) => lexed
                .tokens
                .iter()
                .position(|candidate| candidate.span == token.span)?,
            None => {
                let number = lexed.tokens.iter().position(|candidate| {
                    matches!(candidate.kind, TokenKind::Int { .. })
                        && candidate.span.lo().to_u32() < offset
                        && offset <= candidate.span.hi().to_u32()
                })?;
                let before = number.checked_sub(1)?;
                if !matches!(
                    lexed.tokens[before].kind,
                    TokenKind::EqEq | TokenKind::NotEq
                ) {
                    return None;
                }
                before
            }
        };
    let key = previous_word(lexed, text, comparison)?;
    let dot = comparison
        .checked_sub(2)
        .and_then(|index| lexed.tokens.get(index))?;
    let target = previous_word(lexed, text, comparison.checked_sub(2)?)?;
    if dot.kind == TokenKind::Dot && target == "target" && key == "pointer_width" {
        return Some(CfgValueKind::PointerWidth);
    }
    None
}

/// Returns which configuration catalog a string literal belongs to.
fn cfg_string_value(lexed: &Lexed, text: &str, offset: u32) -> Option<CfgValueKind> {
    let index = lexed.tokens.iter().position(|token| {
        matches!(token.kind, TokenKind::Str(_))
            && token.span.lo().to_u32() < offset
            && offset <= token.span.hi().to_u32()
    })?;
    let mut before = index.checked_sub(1)?;
    while before > 0 && lexed.tokens[before].kind == TokenKind::Eof {
        before -= 1;
    }
    let token = lexed.tokens.get(before)?;
    match token.kind {
        TokenKind::LParen => {
            let name = previous_word(lexed, text, before)?;
            match name.as_str() {
                "feature" => Some(CfgValueKind::Feature),
                "env" => Some(CfgValueKind::Env),
                _ => None,
            }
        }
        TokenKind::EqEq | TokenKind::NotEq => {
            let key = previous_word(lexed, text, before)?;
            let dot = before
                .checked_sub(2)
                .and_then(|index| lexed.tokens.get(index))?;
            let target = previous_word(lexed, text, before.checked_sub(2)?)?;
            if dot.kind != TokenKind::Dot || target != "target" {
                return None;
            }
            match key.as_str() {
                "os" => Some(CfgValueKind::Os),
                "arch" => Some(CfgValueKind::Arch),
                "env" => Some(CfgValueKind::TargetEnv),
                "pointer_width" => Some(CfgValueKind::PointerWidth),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Returns the word written immediately before `index`.
fn previous_word(lexed: &Lexed, text: &str, index: usize) -> Option<String> {
    lexed.tokens[..index]
        .iter()
        .rev()
        .find(|token| matches!(token.kind, TokenKind::Ident(_)))
        .map(|token| slice(text, token.span))
}

/// Classifies a `deprecated(...)` named argument.
fn deprecated_context(previous: Option<&Token>) -> AttributeContext {
    if previous.is_some_and(|token| matches!(token.kind, TokenKind::LParen | TokenKind::Comma)) {
        AttributeContext::DeprecatedArgument
    } else {
        AttributeContext::Arguments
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
                function.body.map_or(item.span.hi().to_u32(), |body| {
                    ast.block(body).span.lo().to_u32()
                }),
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
        ItemKind::Func(function) => function
            .body
            .is_none_or(|body| offset < ast.block(body).span.lo().to_u32()),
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
        ItemKind::Func(function) => function
            .body
            .is_some_and(|body| contains(ast.block(body).span, offset)),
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

/// Returns whether the caret follows the block of an `if` without `else`.
fn after_if_block(ast: &Ast, text: &str, offset: u32) -> bool {
    ast.expr_arena()
        .iter()
        .any(|expression| match &expression.kind {
            ExprKind::If {
                then_branch,
                else_branch: None,
                ..
            } => {
                let end = ast.block(*then_branch).span.hi().to_u32();
                end <= offset
                    && text
                        .get(end as usize..offset as usize)
                        .is_some_and(|between| between.trim().is_empty())
            }
            _ => false,
        })
}

/// Returns whether the caret follows the pattern of a `for` header.
fn after_for_pattern(lexed: &Lexed, text: &str, offset: u32) -> bool {
    let start = line_start(text, offset);
    let line = text.get(start..offset as usize).unwrap_or("").trim();
    if !line.starts_with("for ") || line.contains(" in ") {
        return false;
    }
    lexed
        .tokens
        .iter()
        .rev()
        .find(|token| token.span.hi().to_u32() <= offset)
        .is_some_and(|token| {
            matches!(
                token.kind,
                TokenKind::Ident(_) | TokenKind::RParen | TokenKind::RBracket
            )
        })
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
    use super::{AggregateKind, AttributeContext, CursorContext, PathContext, classify};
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
    fn a_path_after_colons_is_associated_or_a_module() {
        let source = "use app::";
        assert!(matches!(
            context(source, source.len()),
            CursorContext::UsePath(_)
        ));
        let source = "func main() { app:: }";
        let offset = source.find("app::").expect("path") + 5;
        assert!(matches!(
            context(source, offset),
            CursorContext::Path(PathContext::Module { .. })
        ));
        let source = "struct Point { x: i32 }\nfunc main() { Point:: }";
        let offset = source.find("Point::").expect("path") + 7;
        assert!(matches!(
            context(source, offset),
            CursorContext::Path(PathContext::Associated { .. })
        ));
    }

    #[test]
    fn a_use_alias_and_a_cfg_value_are_classified() {
        let source = "use app::util as ";
        assert!(matches!(
            context(source, source.len()),
            CursorContext::Suppressed
        ));
        let source = r#"@cfg(target.os == "li") func main() {}"#;
        let offset = source.find("li").expect("value") + 2;
        assert!(matches!(
            context(source, offset),
            CursorContext::Attribute(AttributeContext::CfgValue(_))
        ));
        let source = "@cfg(target.) func main() {}";
        let offset = source.find("target.").expect("key") + 7;
        assert!(matches!(
            context(source, offset),
            CursorContext::Attribute(AttributeContext::CfgTargetKey)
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

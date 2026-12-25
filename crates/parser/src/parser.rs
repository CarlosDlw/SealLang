//! Parser state, token access, diagnostics, and top-level items.

use seal_ast::{
    AssocConstDecl, AssocTypeDecl, Ast, AstBuilder, Attribute, CaptureKind, ConstDecl, EnumDecl,
    ExprId, ExprKind, FieldDeclId, FnDecl, GenericParams, ImplDecl, ItemId, ItemKind, Literal,
    Modifiers, ParamId, PatternKind, StaticDecl, TraitDecl, TraitMethodDecl, TupleFieldDeclId,
    TypeAliasDecl, TypeId, TypeKind, TypePath, UnaryOp, UnionDecl, VariantDeclId, VariantFieldList,
    VariantPatternFields,
};
use seal_diagnostics::{DiagCtxt, ErrorBuilder};
use seal_error_codes as codes;
use seal_error_codes::ErrorCode;
use seal_lexer::{Lexed, Token, TokenKind, Trivia, TriviaKind};
use seal_span::Span;
use seal_symbol::{Interner, Symbol, SyntaxContextId};

/// Which item body an associated type belongs to.
///
/// A trait declares an associated type; an implementation defines it. The
/// parser uses the owner only to choose the diagnostic for the form that does not
/// belong there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AssocOwner {
    /// A `type` item inside a trait body.
    Trait,
    /// A `type` item inside an implementation body.
    Impl,
}

/// The name, type, and initializer of one `const` or `static` declaration.
pub(crate) struct ValueDecl {
    pub(crate) name: Symbol,
    pub(crate) name_span: Span,
    /// The syntax context of the name token.
    pub(crate) name_ctx: seal_symbol::SyntaxContextId,
    pub(crate) ty: TypeId,
    pub(crate) init: ExprId,
}

/// Maximum nesting depth for expressions and types.
///
/// The limit protects the process stack. Valid programs stay far below it; it
/// only matters for generated code or hostile input.
pub(crate) const MAX_DEPTH: usize = 256;

/// One parsing pass over a token stream.
/// Which declaration list a named field belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldContext {
    /// A struct or union field, where visibility and `cfg` are diagnosed by the
    /// owner's rules.
    Named,
    /// An enum variant field, which inherits its variant's visibility and has no
    /// per-field configuration.
    Variant,
}

pub(crate) struct Parser<'a> {
    pub(crate) tokens: &'a [Token],
    pub(crate) trivia: &'a [Trivia],
    pub(crate) trivia_index: usize,
    pub(crate) index: usize,
    /// The number of tokens consumed so far, counting a virtual token from
    /// [`Parser::pending`] like a physical one. Progress checks compare this
    /// counter so splitting `>>` cannot look like a stalled parser.
    pub(crate) consumed: usize,
    /// A virtual token produced by splitting a multi-character token. The lexer
    /// emits `>>`, but a nested generic list needs two `>` tokens in source
    /// order. Nothing else uses virtual tokens.
    pub(crate) pending: Option<Token>,
    pub(crate) previous: Span,
    /// The zero-width span where the stream ends, used when a synthetic `Eof`
    /// token is needed for a stream that does not carry one.
    pub(crate) eof: Span,
    /// The syntax context of the most recently consumed token.
    pub(crate) previous_ctx: SyntaxContextId,
    pub(crate) dcx: &'a DiagCtxt,
    pub(crate) interner: &'a Interner,
    pub(crate) builder: AstBuilder,
    pub(crate) items: Vec<ItemId>,
    pub(crate) depth: usize,
    /// Whether a `{` after a name starts a struct literal. Conditions disable
    /// it so the condition of `if`/`while` cannot swallow the body.
    pub(crate) struct_literal_allowed: bool,
    /// Modifiers collected for the item currently being parsed. Item parsers
    /// consume this field and reset it; nested items parse their own prefix.
    pub(crate) item_modifiers: Modifiers,
    /// Attributes collected for the item currently being parsed at file scope.
    pub(crate) item_attributes: Vec<Attribute>,
    /// Whether the file already declared its module path.
    pub(crate) module_decl: Option<Span>,
    /// Whether any item or import has been parsed, used to reject a late
    /// `module` or an import after the first item.
    pub(crate) saw_any: bool,
    /// Whether a non-import item has been parsed.
    pub(crate) saw_item: bool,
    /// Outer docs collected for the item currently being parsed.
    pub(crate) pending_docs: Option<Span>,
    /// Inner docs collected for the file's module declaration.
    pub(crate) pending_module_docs: Option<Span>,
    /// Tokens that end a fragment at its outermost level. `None` when parsing a
    /// source file; fragment parsing sets it to the capture boundary.
    pub(crate) stop: Option<crate::fragments::StopSet>,
    /// How many delimited constructs enclose the current position. Stop tokens
    /// only apply at zero, so a comma inside `Vec<i32, A>` is not a boundary.
    pub(crate) suspend: usize,
    /// The marker symbols that stand for template holes, with their kinds.
    pub(crate) holes: Vec<(Symbol, CaptureKind)>,
    /// Whether unconsumed tokens after a fragment are an error.
    ///
    /// A probe that measures a self-delimiting capture stops at the end of the
    /// construct and leaves the caller's remaining tokens alone. A template is
    /// validated as a whole, so there the leftover tokens are an error.
    pub(crate) fragment_trailing: bool,
    /// Whether the argument list being parsed is a `@supermacro` list.
    ///
    /// A `signature(...)` value has its own entry grammar, with cardinality
    /// markers that are not attribute values, so the parser recognizes it only
    /// where that grammar applies.
    pub(crate) signature_list: bool,
    /// Whether a single `>` or `>>` closes the generic list being parsed.
    ///
    /// Const expressions in generic argument lists and const defaults share
    /// the angle-bracket delimiter with the surrounding generic list. The flag
    /// makes the expression parser stop at the closer instead of reading it as
    /// a comparison; nested delimiters clear it while they parse.
    pub(crate) generic_close_stop: usize,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(lexed: &'a Lexed, dcx: &'a DiagCtxt, interner: &'a Interner) -> Self {
        let tokens = lexed.tokens.as_slice();
        debug_assert!(
            matches!(tokens.last().map(|token| token.kind), Some(TokenKind::Eof)),
            "parser requires a lexed token stream ending with Eof"
        );
        let previous = tokens.first().map_or(Span::default(), |token| token.span);
        let eof = match tokens.last() {
            Some(token) if matches!(token.kind, TokenKind::Eof) => token.span,
            Some(token) => token.span.split(token.span.len()).1,
            None => Span::default(),
        };
        Self {
            tokens,
            trivia: lexed.trivia.as_slice(),
            trivia_index: 0,
            index: 0,
            consumed: 0,
            pending: None,
            previous,
            eof,
            previous_ctx: SyntaxContextId::ROOT,
            dcx,
            interner,
            builder: AstBuilder::new(),
            items: Vec::new(),
            depth: 0,
            struct_literal_allowed: true,
            item_modifiers: Modifiers::none(),
            item_attributes: Vec::new(),
            module_decl: None,
            saw_any: false,
            saw_item: false,
            pending_docs: None,
            pending_module_docs: None,
            stop: None,
            suspend: 0,
            holes: Vec::new(),
            fragment_trailing: false,
            signature_list: false,
            generic_close_stop: 0,
        }
    }

    /// Allows unconsumed tokens after a fragment probe.
    pub(crate) fn with_trailing(mut self, allowed: bool) -> Self {
        self.fragment_trailing = allowed;
        self
    }

    /// Sets the fragment stop set.
    pub(crate) fn with_stop(mut self, stop: crate::fragments::StopSet) -> Self {
        self.stop = Some(stop);
        self
    }

    /// Sets the template-hole markers this parse accepts.
    pub(crate) fn with_holes(mut self, holes: Vec<(Symbol, CaptureKind)>) -> Self {
        self.holes = holes;
        self
    }

    /// Returns `true` when the current token closes the generic list whose
    /// argument or default is being parsed.
    pub(crate) fn at_generic_expression_close(&self) -> bool {
        self.generic_close_stop > 0 && matches!(self.current_kind(), TokenKind::Gt | TokenKind::Shr)
    }

    /// Returns `true` when the current token ends the fragment.
    ///
    /// Stop tokens are only checked at the outermost level of the fragment.
    /// Every delimited construct raises `suspend`, so its contents are parsed as
    /// ordinary syntax rather than being cut at the first matching token.
    pub(crate) fn stopped(&self) -> bool {
        if self.suspend > 0 {
            return false;
        }
        match &self.stop {
            Some(stop) => stop.contains(self.current_kind()),
            None => false,
        }
    }

    /// Returns the capture kind of a hole marker, if `symbol` is one.
    pub(crate) fn hole_kind(&self, symbol: Symbol) -> Option<CaptureKind> {
        self.holes
            .iter()
            .find_map(|(marker, kind)| (*marker == symbol).then_some(*kind))
    }

    /// Reports `E2207` unless `symbol` is a hole whose kind is legal here.
    ///
    /// `allowed` lists the kinds the position accepts; `tt` is accepted
    /// everywhere because its splice is reparsed after emission.
    pub(crate) fn check_hole(&self, symbol: Symbol, span: Span, allowed: &[CaptureKind]) -> bool {
        let Some(kind) = self.hole_kind(symbol) else {
            return true;
        };
        if kind == CaptureKind::Tt || allowed.contains(&kind) {
            return true;
        }
        self.error(
            codes::E2207,
            span,
            format!("a `{}` hole cannot be used here", kind.as_str()),
        )
        .help(format!(
            "this position accepts {}, or `tt`",
            allowed
                .iter()
                .map(|kind| format!("`{}`", kind.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        ))
        .emit();
        false
    }

    /// Collects the outer doc comments that precede the next token.
    ///
    /// Trivia is consumed in source order. A non-documentation comment after a
    /// documentation block ends the attachment, so a comment between docs and a
    /// declaration does not silently donate the docs to that declaration.
    pub(crate) fn take_docs(&mut self) -> Option<Span> {
        let limit = self.current_span().lo();
        let mut docs: Option<Span> = None;
        while let Some(trivia) = self.trivia.get(self.trivia_index) {
            if trivia.span.hi() > limit {
                break;
            }
            self.trivia_index += 1;
            match trivia.kind {
                TriviaKind::OuterLineDoc | TriviaKind::OuterBlockDoc => {
                    docs = Some(match docs {
                        Some(span) => span.cover(trivia.span),
                        None => trivia.span,
                    });
                }
                TriviaKind::LineComment | TriviaKind::BlockComment => docs = None,
                TriviaKind::InnerLineDoc | TriviaKind::InnerBlockDoc => {}
            }
        }
        docs
    }

    /// Skips trivia that belongs to an item that was just parsed, so comments
    /// inside a body cannot attach to the following declaration.
    pub(crate) fn skip_trivia_through(&mut self, end: Span) {
        while let Some(trivia) = self.trivia.get(self.trivia_index) {
            if trivia.span.hi() > end.hi() {
                break;
            }
            self.trivia_index += 1;
        }
    }

    /// Collects the `//!` comments that appear before the first token.
    pub(crate) fn take_inner_docs(&mut self) -> Option<Span> {
        let limit = self.current_span().lo();
        let mut docs: Option<Span> = None;
        while let Some(trivia) = self.trivia.get(self.trivia_index) {
            if trivia.span.hi() > limit {
                break;
            }
            if !matches!(
                trivia.kind,
                TriviaKind::InnerLineDoc | TriviaKind::InnerBlockDoc
            ) {
                break;
            }
            docs = Some(match docs {
                Some(span) => span.cover(trivia.span),
                None => trivia.span,
            });
            self.trivia_index += 1;
        }
        docs
    }

    /// Parses every item and returns the finished tree.
    ///
    /// The file grammar is `module? use* item*`. A module declaration is only
    /// legal before every import and item; a late declaration is diagnosed but
    /// still parsed so later items keep their positions.
    pub(crate) fn parse_program(mut self) -> Ast {
        self.pending_module_docs = self.take_inner_docs();

        while !self.is_eof() {
            seal_cancel::checkpoint();
            let before = self.consumed;
            self.pending_docs = self.take_docs();
            let prefix = self.parse_declaration_prefix();
            self.item_modifiers = prefix.modifiers;
            self.item_attributes = prefix.attributes;

            if self.at_name("use") {
                if self.saw_item {
                    let span = self.current_span();
                    self.error(codes::E1001, span, "imports must appear before every item")
                        .help("move the `use` declaration above the first item")
                        .emit();
                }
                let item = self.parse_use(self.item_modifiers);
                self.builder.set_item_docs(item, self.pending_docs.take());
                self.items.push(item);
                self.skip_trivia_through(self.previous_span());
            } else if self.at_name("module") {
                let modifiers = self.item_modifiers;
                if modifiers.has_visibility {
                    self.error(
                        codes::E2079,
                        self.current_span(),
                        "a module declaration cannot have a visibility modifier",
                    )
                    .help("remove the visibility; a module is always internal to its package")
                    .emit();
                }
                if modifiers.is_bench {
                    self.error(
                        codes::E2079,
                        self.current_span(),
                        "a module declaration cannot be a benchmark",
                    )
                    .help("remove `bench`; it applies to functions")
                    .emit();
                }
                if modifiers.deprecated.is_some() {
                    self.error(
                        codes::E2079,
                        self.current_span(),
                        "a module declaration cannot be deprecated",
                    )
                    .help("deprecate the items in the module instead")
                    .emit();
                }
                let item = self.parse_module_decl();
                self.items.push(item);
                self.skip_trivia_through(self.previous_span());
            } else {
                let item = self.parse_item();
                self.items.push(item);
                self.skip_trivia_through(self.previous_span());
                self.saw_item = true;
                self.saw_any = true;
            }
            self.ensure_progress(before);
        }

        self.builder.set_root_docs(self.pending_module_docs.take());
        let items = std::mem::take(&mut self.items);
        self.builder.finish(items)
    }

    /// Parses one non-import item after its modifiers were collected.
    pub(crate) fn parse_item(&mut self) -> ItemId {
        if self.reject_sigil() {
            let span = self.previous_span();
            return self.builder.push_item(ItemKind::Error, span);
        }
        if self.macro_definition_ahead() {
            return self.parse_macro_item();
        }
        if self.item_macro_call_ahead() {
            return self.parse_macro_call_item();
        }
        let docs = self.pending_docs.take();
        let attributes = std::mem::take(&mut self.item_attributes);
        let start = self.current_span();
        if self.item_modifiers.export_span.is_some() && !self.at_function_start() {
            self.error(codes::E1001, start, "`export` applies only to functions")
                .help("write `export \"c\" func name(...) { ... }`")
                .emit();
            self.item_modifiers.export = None;
            self.item_modifiers.export_span = None;
        }
        if self.item_modifiers.is_bench && !self.at_function_start() {
            self.error(codes::E1001, start, "`bench` applies only to functions")
                .help("remove `bench` from this declaration")
                .emit();
        }
        if self.item_modifiers.has_visibility && self.at(TokenKind::Impl) {
            self.error(
                codes::E2079,
                start,
                "an implementation cannot have a visibility modifier",
            )
            .help("remove the visibility; an inherent implementation is reached through its type")
            .emit();
        }

        let item = if self.at(TokenKind::Func) {
            self.parse_function(false, false, start)
        } else if self.at(TokenKind::Unsafe) {
            self.parse_unsafe_item(start)
        } else if self.at(TokenKind::Const) {
            self.parse_const_item()
        } else if self.at(TokenKind::Static) {
            self.parse_static_item()
        } else if self.at(TokenKind::Struct) {
            self.parse_struct()
        } else if self.at_name("union") {
            self.parse_union()
        } else if self.at_name("type") {
            self.parse_type_alias()
        } else if self.at(TokenKind::Enum) {
            self.parse_enum()
        } else if self.at(TokenKind::Impl) {
            self.parse_impl()
        } else if self.at(TokenKind::Trait) {
            self.parse_trait()
        } else if self.at_name("extern") {
            self.parse_extern_item()
        } else {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1001,
                start,
                format!("expected an item, found {found}"),
            )
            .help(
                "top-level items start with `func`, `const`, `static`, `struct`, `type`, \
                 `enum`, `impl`, or `trait`",
            )
            .emit();
            while !self.is_eof()
                && !self.at(TokenKind::Func)
                && !self.at(TokenKind::Unsafe)
                && !self.at(TokenKind::Const)
                && !self.at(TokenKind::Static)
                && !self.at(TokenKind::Struct)
                && !self.at_name("union")
                && !self.at_name("type")
                && !self.at(TokenKind::Enum)
                && !self.at(TokenKind::Impl)
                && !self.at(TokenKind::Trait)
                && !self.at_name("extern")
                && !self.at_name("use")
                && !self.at_name("module")
            {
                self.bump();
            }
            let span = start.cover(self.previous_span());
            self.builder
                .push_item_with_modifiers(ItemKind::Error, span, Modifiers::none())
        };
        self.item_modifiers = Modifiers::none();
        self.builder.set_item_docs(item, docs);
        self.builder.set_item_attributes(item, attributes);
        item
    }

    fn at_function_start(&self) -> bool {
        self.at(TokenKind::Func)
            || (self.at(TokenKind::Const) && matches!(self.peek_kind(), Some(TokenKind::Func)))
            || (self.at(TokenKind::Const) && matches!(self.peek_kind(), Some(TokenKind::Unsafe)))
            || (self.at(TokenKind::Unsafe) && matches!(self.peek_kind(), Some(TokenKind::Func)))
    }

    /// Reports a modifier that no item inside a trait body accepts.
    ///
    /// A trait item is part of the trait's surface, so it has no visibility and
    /// no per-build configuration of its own; `@cfg` and `@deprecated` remain
    /// available as attributes.
    fn report_trait_item_modifiers(&mut self, modifiers: Modifiers, span: Span) {
        if modifiers.has_visibility {
            self.error(
                codes::E2079,
                span,
                "a trait item cannot have a visibility modifier",
            )
            .help("remove the visibility; the trait's visibility controls its items")
            .emit();
        }
        if modifiers.cfg.is_some() {
            self.error(
                codes::E2085,
                span,
                "a trait item cannot have a `cfg` condition",
            )
            .help("place `cfg` on the trait, or write `@cfg(...)` on the item")
            .emit();
        }
        if modifiers.is_bench {
            self.error(codes::E1001, span, "a trait item cannot be a benchmark")
                .help("remove `bench`")
                .emit();
        }
    }

    /// Parses an item introduced by `unsafe`.
    ///
    /// `unsafe` is only meaningful on a function. A value or aggregate that
    /// follows it receives `E3071` and is still parsed, so one misplaced marker
    /// does not hide the rest of the file. Both `unsafe const func` and
    /// `const unsafe func` are accepted.
    fn parse_unsafe_item(&mut self, start: Span) -> ItemId {
        let keyword = self.bump();
        if self.at(TokenKind::Func) {
            return self.parse_function(false, true, start);
        }
        if self.at(TokenKind::Const) {
            self.bump();
            if self.at(TokenKind::Func) {
                return self.parse_function(true, true, start);
            }
            self.error(
                codes::E3071,
                keyword.span,
                "`unsafe` applies only to functions",
            )
            .help("remove `unsafe` from the constant declaration")
            .emit();
            return self.parse_const_after(start);
        }

        self.error(
            codes::E3071,
            keyword.span,
            "`unsafe` applies only to functions",
        )
        .help("remove `unsafe`; unsafe behavior belongs in an `unsafe func`")
        .emit();
        if self.at(TokenKind::Struct) {
            self.parse_struct()
        } else if self.at_name("union") {
            self.parse_union()
        } else if self.at_name("type") {
            self.parse_type_alias()
        } else if self.at(TokenKind::Enum) {
            self.parse_enum()
        } else if self.at(TokenKind::Impl) {
            self.parse_impl()
        } else if self.at(TokenKind::Trait) {
            self.parse_trait()
        } else if self.at(TokenKind::Static) {
            self.parse_static_item()
        } else {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1001,
                start,
                format!("expected an item after `unsafe`, found {found}"),
            )
            .help("write `unsafe func name(...) { ... }`")
            .emit();
            self.skip_declaration();
            let span = start.cover(self.previous_span());
            self.builder.push_item(ItemKind::Error, span)
        }
    }

    /// Parses a `const` item, including `const func`.
    ///
    /// The token after `const` decides the form: `func` starts a constant
    /// function, and anything else starts a constant declaration.
    fn parse_const_item(&mut self) -> ItemId {
        let keyword = self.bump();
        // `const unsafe func` uses `unsafe` as a marker. `const unsafe: T = v`
        // instead has a reserved keyword where the name belongs; leave that to
        // the value-declaration parser so it reports E1005 with its usual help.
        if self.at(TokenKind::Unsafe) && self.peek_kind() == Some(TokenKind::Func) {
            self.bump();
            return self.parse_function(true, true, keyword.span);
        }
        self.parse_const_after(keyword.span)
    }

    /// Parses the part of a `const` declaration after the keyword.
    ///
    /// `start` includes any preceding `unsafe` token so the item span covers
    /// the complete declaration.
    fn parse_const_after(&mut self, start: Span) -> ItemId {
        if self.at(TokenKind::Func) {
            return self.parse_function(true, false, start);
        }
        self.reject_const_mut();
        let declaration = self.parse_value_decl("const");
        let span = start.cover(self.previous_span());
        self.builder.push_const_item_with_modifiers(
            span,
            ConstDecl {
                name: declaration.name,
                name_span: declaration.name_span,
                name_ctx: declaration.name_ctx,
                ty: declaration.ty,
                init: declaration.init,
            },
            self.item_modifiers,
        )
    }

    /// Parses a `static` item, with an optional `mut`.
    fn parse_static_item(&mut self) -> ItemId {
        let keyword = self.bump();
        if self.at(TokenKind::Func) {
            self.error(
                codes::E1013,
                keyword.span.cover(self.current_span()),
                "`static` cannot declare a function",
            )
            .help("write `const func` for a function that may run at compile time")
            .emit();
            return self.parse_function(false, false, keyword.span);
        }
        let mutable = self.eat(TokenKind::Mut);
        self.reject_extra_mut();
        let declaration = self.parse_value_decl("static");
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_static_item_with_modifiers(
            span,
            StaticDecl {
                name: declaration.name,
                name_span: declaration.name_span,
                name_ctx: declaration.name_ctx,
                mutable,
                ty: declaration.ty,
                init: declaration.init,
            },
            self.item_modifiers,
        )
    }

    /// Parses the name, type, and initializer shared by `const` and `static`
    /// declarations, at file scope and in a block.
    ///
    /// The current token is the name. A missing type or initializer is reported
    /// once as `E1012`, and the declaration still gets a total node with an
    /// error type or expression so later phases see the written shape.
    pub(crate) fn parse_value_decl(&mut self, keyword: &str) -> ValueDecl {
        let (name, name_span, name_ctx) = self.expect_name("a declaration name");
        let ty = if self.eat(TokenKind::Colon) {
            Some(self.parse_type())
        } else {
            None
        };
        let init = if self.eat(TokenKind::Eq) {
            Some(self.parse_expr(0))
        } else {
            None
        };

        if ty.is_none() || init.is_none() {
            let message = match (ty.is_none(), init.is_none()) {
                (true, true) => {
                    format!("`{keyword}` declaration needs an explicit type and an initializer")
                }
                (true, false) => format!("`{keyword}` declaration needs an explicit type"),
                (false, true) => format!("`{keyword}` declaration needs an initializer"),
                (false, false) => unreachable!("a missing piece was just detected"),
            };
            self.error(codes::E1012, name_span, message)
                .help(format!("write `{keyword} NAME: Type = value;`"))
                .emit();
        }

        let ty = ty.unwrap_or_else(|| self.builder.push_type(TypeKind::Error, name_span));
        let init = init.unwrap_or_else(|| {
            let span = self.current_span();
            self.builder.push_expr(ExprKind::Error, span)
        });

        if !self.eat(TokenKind::Semicolon) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `;` after the `{keyword}` declaration, found {found}"),
            )
            .help("end the declaration with `;`")
            .emit();
        }

        ValueDecl {
            name,
            name_span,
            name_ctx,
            ty,
            init,
        }
    }

    /// Rejects `const mut`, which is not a declaration form.
    pub(crate) fn reject_const_mut(&mut self) {
        if !self.at(TokenKind::Mut) {
            return;
        }
        let token = self.bump();
        self.error(
            codes::E1013,
            token.span,
            "`const` cannot be declared mutable",
        )
        .help("only `static mut` declares writable global storage")
        .emit();
        while self.at(TokenKind::Mut) {
            self.bump();
        }
    }

    /// Rejects a second `mut` on a static declaration.
    pub(crate) fn reject_extra_mut(&mut self) {
        if !self.at(TokenKind::Mut) {
            return;
        }
        let token = self.bump();
        self.error(codes::E1013, token.span, "`static` takes at most one `mut`")
            .help("write `static mut NAME: Type = value;`")
            .emit();
        while self.at(TokenKind::Mut) {
            self.bump();
        }
    }

    /// Reports a block-scope declaration that cannot exist there and skips its
    /// tokens, keeping the enclosing block's closing brace for the block.
    pub(crate) fn recover_local_item(&mut self, start: Span, construct: &str) -> Span {
        self.error(
            codes::E1014,
            start,
            format!("`{construct}` cannot be declared inside a block"),
        )
        .help("move the declaration to file scope")
        .emit();
        self.skip_declaration();
        start.cover(self.previous_span())
    }

    /// Skips a declaration after a diagnostic, including any balanced body.
    pub(crate) fn skip_declaration(&mut self) {
        let mut depth = 0usize;
        while !self.is_eof() {
            match self.current_kind() {
                TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RBrace if depth == 0 => break,
                TokenKind::RBrace => {
                    depth -= 1;
                    self.bump();
                    if depth == 0 {
                        break;
                    }
                }
                TokenKind::Semicolon if depth == 0 => {
                    self.bump();
                    break;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// Parses a function declaration.
    ///
    /// `start` is the first token of the declaration: `const` for a `const
    /// func`, `unsafe` for an `unsafe func`, and either marker for a function
    /// that carries both. The item span covers it so the whole declaration has
    /// one exact source range.
    fn parse_function(&mut self, is_const: bool, is_unsafe: bool, start: Span) -> ItemId {
        let _keyword = self.bump();
        let (name, name_span, name_ctx, generics, params, ret) = self.parse_signature();
        let where_clause = self.parse_where_clause();
        // A declaration may end with `;` instead of a body: that is the form a
        // `@host` operation takes, since the compiler supplies its
        // implementation. Whether the form is allowed is decided when the
        // declaration is lowered, where the attributes are known.
        let body = if self.at(TokenKind::LBrace) {
            Some(self.parse_block())
        } else if self.at(TokenKind::Semicolon) {
            self.bump();
            None
        } else {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!(
                    "expected `{{` to start the function body, or `;` to end the declaration, \
                     found {found}"
                ),
            )
            .help("a function declaration needs a body; only a `@host` operation ends with `;`")
            .emit();
            let span = self.current_span();
            Some(self.builder.push_block(span, Vec::new(), None))
        };
        if body.is_none() {
            self.check_bodyless_param_patterns(&params);
        }

        let span = start.cover(self.previous_span());
        self.builder.push_item_with_modifiers(
            ItemKind::Func(FnDecl {
                name,
                name_span,
                name_ctx,
                is_const,
                is_unsafe,
                generics,
                params,
                ret,
                where_clause,
                body,
            }),
            span,
            self.item_modifiers,
        )
    }

    /// Parses one parameter: a typed `name: Type`, or a `self` receiver
    /// shorthand (`self`, `*self`, `*mut self`, `*'a self`, ...).
    ///
    /// Shorthand desugars to an ordinary parameter named `self` whose type is
    /// the same pointer spelling written over `Self`. The synthetic `Self` path
    /// shares the `self` token span, so diagnostics and editor features can
    /// tell shorthand from the typed form.
    pub(crate) fn parse_param(&mut self) -> ParamId {
        if self.self_shorthand_ahead() {
            return self.parse_self_shorthand();
        }
        let pattern = self.parse_pattern();
        let pattern_span = self.builder.ast().pattern(pattern).span;
        let _ = self.expect(TokenKind::Colon, "`:` after the parameter pattern");
        let ty = self.parse_type();
        let span = pattern_span.cover(self.builder.ast().ty(ty).span);
        self.builder.push_param(pattern, ty, span)
    }

    /// Returns whether the current parameter begins with a receiver shorthand.
    fn self_shorthand_ahead(&self) -> bool {
        if self.at_name("self") {
            return self.peek_kind() != Some(TokenKind::Colon);
        }
        if !self.at(TokenKind::Star) {
            return false;
        }
        let mut offset = 1;
        if self.nth_name(offset, "raw") {
            offset += 1;
        }
        if matches!(self.nth_kind(offset), Some(TokenKind::Lifetime(_))) {
            offset += 1;
        }
        if matches!(self.nth_kind(offset), Some(TokenKind::Mut)) {
            offset += 1;
        }
        if matches!(self.nth_kind(offset), Some(TokenKind::Lifetime(_))) {
            offset += 1;
        }
        self.nth_name(offset, "self")
    }

    /// Parses one receiver shorthand into a normal parameter.
    fn parse_self_shorthand(&mut self) -> ParamId {
        let start = self.current_span();
        let prefix = if self.eat(TokenKind::Star) {
            Some(self.parse_pointer_prefix(start))
        } else {
            None
        };
        let (name, name_span, name_ctx) = self.expect_name("a parameter name");
        let self_name = self.interner.intern("Self");
        let self_ty = self.builder.push_type(
            TypeKind::Path(TypePath {
                name: self_name,
                name_span,
                args: None,
                ctx: name_ctx,
            }),
            name_span,
        );
        let ty = match prefix {
            None => self_ty,
            Some(prefix) => {
                let span = start.cover(name_span);
                let kind = if prefix.raw {
                    TypeKind::RawPointer {
                        pointee: self_ty,
                        mutable: prefix.mutable,
                    }
                } else {
                    TypeKind::Pointer {
                        region: prefix.region,
                        pointee: self_ty,
                        mutable: prefix.mutable,
                    }
                };
                self.builder.push_type(kind, span)
            }
        };
        let pattern = self.builder.push_pattern(
            PatternKind::Binding {
                name,
                name_span,
                ctx: name_ctx,
                mutable: false,
                by_ref: None,
                pattern: None,
            },
            name_span,
        );
        let span = name_span.cover(self.builder.ast().ty(ty).span);
        self.builder.push_param(pattern, ty, span)
    }

    /// Rejects a structural parameter pattern in a declaration that has no
    /// body.
    ///
    /// Only a plain single binding or `_` can stand in a bodyless signature;
    /// there are no local bindings where a destructuring pattern could be
    /// used.
    fn check_bodyless_param_patterns(&self, params: &[ParamId]) {
        for id in params {
            let pattern = self.builder.ast().param(*id).pattern;
            let plain = matches!(
                self.builder.ast().pattern(pattern).kind,
                PatternKind::Wildcard
                    | PatternKind::Binding {
                        by_ref: None,
                        pattern: None,
                        ..
                    }
                    | PatternKind::Path {
                        fields: VariantPatternFields::Unit,
                        ..
                    }
            );
            if !plain {
                let span = self.builder.ast().pattern(pattern).span;
                self.error(
                    codes::E1021,
                    span,
                    "a parameter pattern needs a function body",
                )
                .help("use a single name or `_`, or add a body that destructures the parameter")
                .emit();
            }
        }
    }

    /// Parses the name, parameters, and return type shared by every function
    /// declaration, including trait method signatures.
    ///
    /// Parameters stop at the closing parenthesis, the arrow, a `{`, or a `;`,
    /// so a missing `)` in a trait signature does not swallow the semicolon that
    /// ends the declaration.
    fn parse_signature(
        &mut self,
    ) -> (
        Symbol,
        Span,
        seal_symbol::SyntaxContextId,
        GenericParams,
        Vec<ParamId>,
        Option<TypeId>,
    ) {
        let (name, name_span, name_ctx) = self.expect_name("a function name");
        let generics = self.parse_generic_params();
        let _ = self.expect(TokenKind::LParen, "`(` after the function name");

        let mut params: Vec<ParamId> = Vec::new();
        while !self.at(TokenKind::RParen)
            && !self.at(TokenKind::Arrow)
            && !self.at(TokenKind::LBrace)
            && !self.at(TokenKind::Semicolon)
            && !self.is_eof()
        {
            let before = self.consumed;
            if self.at(TokenKind::DotDotDot) {
                self.error(
                    codes::E3088,
                    self.current_span(),
                    "a Seal function cannot declare a variadic parameter",
                )
                .help("`...` belongs to an `extern` declaration; Seal functions take a fixed list")
                .emit();
                while !self.at(TokenKind::RParen)
                    && !self.at(TokenKind::Arrow)
                    && !self.at(TokenKind::LBrace)
                    && !self.at(TokenKind::Semicolon)
                    && !self.is_eof()
                {
                    self.bump();
                }
                break;
            }
            params.push(self.parse_param());

            if self.eat(TokenKind::Comma) {
                continue;
            }
            if self.at(TokenKind::RParen)
                || self.at(TokenKind::Arrow)
                || self.at(TokenKind::LBrace)
                || self.at(TokenKind::Semicolon)
                || self.is_eof()
            {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` between parameters, found {found}"),
            )
            .help("separate parameters with `,`")
            .emit();
            if !matches!(self.current_kind(), TokenKind::Ident(_)) {
                break;
            }
            self.ensure_progress(before);
        }

        let _ = self.expect(TokenKind::RParen, "`)` after the parameter list");
        let ret = if self.eat(TokenKind::Arrow) {
            Some(self.parse_type())
        } else {
            None
        };
        (name, name_span, name_ctx, generics, params, ret)
    }

    /// Parses `impl Type { func ... }` and `impl Trait for Type { func ... }`.
    ///
    /// Functions are parsed by the regular function parser and kept in the item
    /// arena; the implementation item references them, keeping the whole tree
    /// reachable without a second declaration grammar.
    fn parse_impl(&mut self) -> ItemId {
        let mut modifiers = std::mem::take(&mut self.item_modifiers);
        if modifiers.deprecated.is_some() {
            self.error(
                codes::E2079,
                modifiers
                    .deprecated
                    .map_or_else(|| self.current_span(), |deprecation| deprecation.span),
                "an implementation block cannot be deprecated",
            )
            .help("deprecate the methods or the type instead")
            .emit();
            modifiers.deprecated = None;
        }
        let keyword = self.bump();
        let generics = self.parse_generic_params();
        let (trait_ref, self_ty) = if self.starts_trait_path_before_for() {
            let trait_ref = self.parse_trait_path();
            let _ = self.expect(TokenKind::For, "`for` after the trait name");
            (Some(trait_ref), self.parse_type())
        } else {
            let first = self.parse_type();
            if self.eat(TokenKind::For) {
                (Some(self.trait_path_from_type(first)), self.parse_type())
            } else {
                (None, first)
            }
        };
        let where_clause = self.parse_where_clause();
        let _ = self.expect(TokenKind::LBrace, "`{` after the impl type");

        let mut functions = Vec::new();
        let mut assoc_types = Vec::new();
        let mut assoc_consts = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.is_eof() {
            let before = self.consumed;
            let docs = self.take_docs();
            let prefix = self.parse_declaration_prefix();
            let mut method_modifiers = prefix.modifiers;
            let method_attributes = prefix.attributes;
            if method_modifiers.export_span.is_some() {
                self.error(
                    codes::E1001,
                    self.current_span(),
                    "an implementation method cannot be exported directly",
                )
                .help("export a free function that calls the method")
                .emit();
                method_modifiers.export = None;
                method_modifiers.export_span = None;
            }
            if self.at_extern_item() {
                let span = self.current_span();
                self.error(
                    codes::E3092,
                    span,
                    "an `extern` declaration cannot be nested in an impl block",
                )
                .help("declare external items at file scope")
                .emit();
                self.skip_declaration();
            } else if self.at_name("type") {
                self.item_modifiers = method_modifiers;
                let assoc = self.parse_assoc_type(AssocOwner::Impl);
                self.builder.set_item_docs(assoc, docs);
                self.builder.set_item_attributes(assoc, method_attributes);
                assoc_types.push(assoc);
                self.skip_trivia_through(self.previous_span());
            } else if self.at(TokenKind::Func) {
                let start = self.current_span();
                self.item_modifiers = method_modifiers;
                let function = self.parse_function(false, false, start);
                self.builder.set_item_docs(function, docs);
                self.builder
                    .set_item_attributes(function, method_attributes);
                functions.push(function);
                self.skip_trivia_through(self.previous_span());
            } else if self.at(TokenKind::Const) {
                let start = self.current_span();
                self.item_modifiers = method_modifiers;
                let const_function = matches!(self.peek_kind(), Some(TokenKind::Func))
                    || (matches!(self.peek_kind(), Some(TokenKind::Unsafe))
                        && matches!(self.nth_kind(2), Some(TokenKind::Func)));
                if const_function {
                    self.bump();
                    let is_unsafe = self.eat(TokenKind::Unsafe);
                    let function = self.parse_function(true, is_unsafe, start);
                    self.builder.set_item_docs(function, docs);
                    self.builder
                        .set_item_attributes(function, method_attributes);
                    functions.push(function);
                } else {
                    if method_modifiers.has_visibility {
                        self.error(
                            codes::E2079,
                            start,
                            "an associated constant cannot have a visibility modifier",
                        )
                        .help("remove the visibility; the type's visibility controls its constants")
                        .emit();
                    }
                    let assoc = self.parse_assoc_const();
                    self.builder.set_item_docs(assoc, docs);
                    self.builder.set_item_attributes(assoc, method_attributes);
                    assoc_consts.push(assoc);
                }
                self.skip_trivia_through(self.previous_span());
            } else if self.at(TokenKind::Unsafe) {
                let start = self.current_span();
                self.item_modifiers = method_modifiers;
                let marker = self.bump();
                let const_after_unsafe =
                    self.at(TokenKind::Const) && self.peek_kind() == Some(TokenKind::Func);
                if const_after_unsafe {
                    self.bump();
                    let function = self.parse_function(true, true, start);
                    self.builder.set_item_docs(function, docs);
                    self.builder
                        .set_item_attributes(function, method_attributes);
                    functions.push(function);
                    self.skip_trivia_through(self.previous_span());
                } else if self.at(TokenKind::Func) {
                    let function = self.parse_function(false, true, start);
                    self.builder.set_item_docs(function, docs);
                    self.builder
                        .set_item_attributes(function, method_attributes);
                    functions.push(function);
                    self.skip_trivia_through(self.previous_span());
                } else {
                    self.error(
                        codes::E3071,
                        marker.span,
                        "`unsafe` applies only to functions",
                    )
                    .help("write `unsafe func name(...) { ... }`")
                    .emit();
                    self.skip_declaration();
                }
            } else {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1001,
                    self.current_span(),
                    format!("expected `func` in the impl block, found {found}"),
                )
                .help("an impl block contains functions, `type` items, and `const` items")
                .emit();
                while !self.is_eof() && !self.at(TokenKind::Func) && !self.at(TokenKind::RBrace) {
                    self.bump();
                }
            }
            self.ensure_progress(before);
        }

        let _ = self.expect(TokenKind::RBrace, "`}` to close the impl block");
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_item_with_modifiers(
            ItemKind::Impl(ImplDecl {
                generics,
                self_ty,
                trait_ref,
                where_clause,
                functions,
                assoc_types,
                assoc_consts,
            }),
            span,
            modifiers,
        )
    }

    /// Parses `trait Name { func signature; ... }`.
    ///
    /// A trait contains method declarations, each a signature followed by
    /// either `;` or a default body. They are stored as items so the arena owns
    /// them and the reachability invariant covers the whole tree.
    fn parse_trait(&mut self) -> ItemId {
        let modifiers = std::mem::take(&mut self.item_modifiers);
        let keyword = self.bump();
        let (name, name_span, name_ctx) = self.expect_name("a trait name");
        let generics = self.parse_generic_params();
        let mut supertraits = Vec::new();
        if self.eat(TokenKind::Colon) {
            loop {
                supertraits.push(self.parse_trait_path());
                if !self.eat(TokenKind::Plus) {
                    break;
                }
            }
        }
        let where_clause = self.parse_where_clause();
        let _ = self.expect(TokenKind::LBrace, "`{` after the trait name");

        let mut methods = Vec::new();
        let mut assoc_types = Vec::new();
        let mut assoc_consts = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.is_eof() {
            let before = self.consumed;
            let docs = self.take_docs();
            let prefix = self.parse_declaration_prefix();
            let method_modifiers = prefix.modifiers;
            let method_attributes = prefix.attributes;
            if !method_modifiers.is_empty() {
                self.report_trait_item_modifiers(method_modifiers, self.current_span());
            }
            self.item_modifiers = method_modifiers;
            if self.at_extern_item() {
                let span = self.current_span();
                self.error(
                    codes::E3092,
                    span,
                    "an `extern` declaration cannot be nested in a trait",
                )
                .help("declare external items at file scope")
                .emit();
                self.skip_declaration();
            } else if self.at_name("type") {
                let assoc = self.parse_assoc_type(AssocOwner::Trait);
                self.builder.set_item_docs(assoc, docs);
                self.builder.set_item_attributes(assoc, method_attributes);
                assoc_types.push(assoc);
                self.skip_trivia_through(self.previous_span());
            } else if self.at(TokenKind::Const) {
                let start = self.current_span();
                let const_function = matches!(self.peek_kind(), Some(TokenKind::Func))
                    || (matches!(self.peek_kind(), Some(TokenKind::Unsafe))
                        && matches!(self.nth_kind(2), Some(TokenKind::Func)));
                if const_function {
                    // A trait method has no `const` contract to declare, so the
                    // marker is rejected and the signature is still parsed.
                    self.error(
                        codes::E1016,
                        start,
                        "a trait method cannot be declared `const`",
                    )
                    .help("remove `const`; a trait method has no `const` contract")
                    .emit();
                    self.bump();
                    let is_unsafe = self.eat(TokenKind::Unsafe);
                    let method = self.parse_trait_method(is_unsafe, start);
                    self.builder.set_item_docs(method, docs);
                    self.builder.set_item_attributes(method, method_attributes);
                    methods.push(method);
                } else {
                    let assoc = self.parse_assoc_const();
                    self.builder.set_item_docs(assoc, docs);
                    self.builder.set_item_attributes(assoc, method_attributes);
                    assoc_consts.push(assoc);
                }
                self.skip_trivia_through(self.previous_span());
            } else if self.at(TokenKind::Func) {
                let method = self.parse_trait_method(false, self.current_span());
                self.builder.set_item_docs(method, docs);
                self.builder.set_item_attributes(method, method_attributes);
                methods.push(method);
                self.skip_trivia_through(self.previous_span());
            } else if self.at(TokenKind::Unsafe) {
                let start = self.current_span();
                let marker = self.bump();
                if self.at(TokenKind::Func) {
                    let method = self.parse_trait_method(true, start);
                    self.builder.set_item_docs(method, docs);
                    self.builder.set_item_attributes(method, method_attributes);
                    methods.push(method);
                    self.skip_trivia_through(self.previous_span());
                } else {
                    self.error(
                        codes::E3071,
                        marker.span,
                        "`unsafe` applies only to functions",
                    )
                    .help("write `unsafe func name(...)` in the trait")
                    .emit();
                    self.skip_declaration();
                }
            } else {
                let found = self.describe(self.current_kind());
                self.error(
                    codes::E1001,
                    self.current_span(),
                    format!("expected `func` in the trait, found {found}"),
                )
                .help("a trait contains method declarations, `type` items, and `const` items")
                .emit();
                while !self.is_eof()
                    && !self.at(TokenKind::Func)
                    && !self.at(TokenKind::Unsafe)
                    && !self.at(TokenKind::RBrace)
                {
                    // A stray block owns its closing brace. Skipping it as a
                    // unit keeps that brace from closing the trait early and
                    // losing the next method.
                    if self.at(TokenKind::LBrace) {
                        let _ = self.parse_block();
                    } else {
                        self.bump();
                    }
                }
            }
            self.ensure_progress(before);
        }

        let _ = self.expect(TokenKind::RBrace, "`}` to close the trait");
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_item_with_modifiers(
            ItemKind::Trait(TraitDecl {
                name,
                name_span,
                name_ctx,
                generics,
                supertraits,
                where_clause,
                methods,
                assoc_types,
                assoc_consts,
            }),
            span,
            modifiers,
        )
    }

    /// Parses one associated-type item.
    ///
    /// A trait writes `type Name [: Bounds];` and an implementation writes
    /// `type Name = Type;`. The invalid form on each side is reported here, but
    /// the item is still recorded so lowering can publish a declaration and keep
    /// going. Both forms are stored in the same node, which is what makes the
    /// duplicate and missing checks able to see every definition.
    fn parse_assoc_type(&mut self, owner: AssocOwner) -> ItemId {
        let start = self.current_span();
        self.bump();
        let (name, name_span) = self.expect_ident("an associated type name");
        let generics = self.parse_generic_params();
        if !generics.params.is_empty() {
            self.error(
                codes::E3123,
                generics.span,
                "a generic associated type is not supported",
            )
            .help("remove the parameter list; the form is reserved for a later language item")
            .emit();
        }
        let bounds = if self.eat(TokenKind::Colon) {
            self.parse_bounds()
        } else {
            Vec::new()
        };
        let default = if self.eat(TokenKind::Eq) {
            Some(self.parse_type())
        } else {
            None
        };

        match owner {
            AssocOwner::Trait => {
                if let Some(default) = default {
                    let ty_span = self.builder.ast().ty(default).span;
                    self.error(
                        codes::E3123,
                        ty_span,
                        "an associated type declaration cannot have a definition",
                    )
                    .help("remove `= Type`; each implementation supplies the definition")
                    .emit();
                }
            }
            AssocOwner::Impl => {
                if default.is_none() {
                    let found = self.describe(self.current_kind());
                    self.error(
                        codes::E1002,
                        self.current_span(),
                        format!(
                            "expected `=` and the definition type after the associated type name, found {found}"
                        ),
                    )
                    .help("write `type Name = Type;` in an implementation")
                    .emit();
                }
                if !bounds.is_empty() {
                    self.error(
                        codes::E3123,
                        start.cover(self.previous_span()),
                        "an associated type definition cannot repeat the declared bounds",
                    )
                    .help("remove the bounds; write them on the declaration in the trait")
                    .emit();
                }
            }
        }

        if !self.eat(TokenKind::Semicolon) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `;` after the associated type, found {found}"),
            )
            .help("end the associated type with `;`")
            .emit();
        }

        let span = start.cover(self.previous_span());
        let modifiers = std::mem::take(&mut self.item_modifiers);
        self.builder.push_item_with_modifiers(
            ItemKind::AssocTypeDecl(AssocTypeDecl {
                name,
                name_span,
                generics,
                bounds,
                default,
            }),
            span,
            modifiers,
        )
    }

    /// Parses one associated-constant item.
    ///
    /// A trait writes `const Name: Type;` or `const Name: Type = value;`, and an
    /// implementation writes the defined form only. Lowering reports the form
    /// that does not belong to its owner, so the item is recorded either way and
    /// the next item is still parsed. The syntax is the same for both owners,
    /// which is why the owner is not a parameter here.
    fn parse_assoc_const(&mut self) -> ItemId {
        let start = self.current_span();
        self.bump();
        self.reject_const_mut();
        let (name, name_span, name_ctx) = self.expect_name("an associated constant name");
        if self.at(TokenKind::LParen) || self.at(TokenKind::Lt) {
            // A parameter list on the name is reserved for const generics, the
            // same reservation `type Name<T>` carries for generic associated
            // types. Reporting it here keeps the rest of the declaration intact.
            let span = self.current_span();
            self.error(
                codes::E3123,
                span,
                "an associated constant cannot declare parameters",
            )
            .help("remove the parameter list; the form is reserved for a later language item")
            .emit();
            self.skip_parameter_list();
        }
        let ty = if self.eat(TokenKind::Colon) {
            self.parse_type()
        } else {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!(
                    "expected `:` and the declared type after the associated constant name, found {found}"
                ),
            )
            .help("write `const NAME: Type;` or `const NAME: Type = value;`")
            .emit();
            self.builder.push_type(TypeKind::Error, name_span)
        };
        let value = if self.eat(TokenKind::Eq) {
            Some(self.parse_expr(0))
        } else {
            None
        };
        if !self.eat(TokenKind::Semicolon) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `;` after the associated constant, found {found}"),
            )
            .help("end the associated constant with `;`")
            .emit();
        }

        let span = start.cover(self.previous_span());
        let modifiers = std::mem::take(&mut self.item_modifiers);
        self.builder.push_item_with_modifiers(
            ItemKind::AssocConst(AssocConstDecl {
                name,
                name_span,
                name_ctx,
                ty,
                value,
            }),
            span,
            modifiers,
        )
    }

    /// Parses one trait method declaration.
    ///
    /// The declaration is `func name(...) -> Type;` when each implementation
    /// supplies the body, or the same signature followed by a block when the
    /// trait provides a default.
    fn parse_trait_method(&mut self, is_unsafe: bool, start: Span) -> ItemId {
        let modifiers = std::mem::take(&mut self.item_modifiers);
        let _keyword = self.bump();
        let (name, name_span, name_ctx, generics, params, ret) = self.parse_signature();
        let where_clause = self.parse_where_clause();

        let body = if self.eat(TokenKind::Semicolon) {
            None
        } else if self.at(TokenKind::LBrace) {
            Some(self.parse_block())
        } else {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!(
                    "expected `;` or a default body after the trait method signature, found {found}"
                ),
            )
            .help("end a signature-only declaration with `;`, or write the default body")
            .emit();
            None
        };
        if body.is_none() {
            self.check_bodyless_param_patterns(&params);
        }

        let span = start.cover(self.previous_span());
        self.builder.push_item_with_modifiers(
            ItemKind::TraitMethod(TraitMethodDecl {
                name,
                name_span,
                name_ctx,
                is_unsafe,
                generics,
                params,
                ret,
                where_clause,
                body,
                cfg: modifiers.cfg,
                deprecated: modifiers.deprecated,
            }),
            span,
            Modifiers::none(),
        )
    }

    /// Parses `type Name<...> = Type;`.
    ///
    /// `type` is contextual: only this item-start position consumes it. The
    /// target is ordinary type syntax, and a `where` clause is retained so
    /// lowering can reject bounds on a transparent alias explicitly.
    fn parse_type_alias(&mut self) -> ItemId {
        let keyword = self.bump();
        let (name, name_span, name_ctx) = self.expect_name("a type alias name");
        let generics = self.parse_generic_params();
        let where_clause = self.parse_where_clause();
        let _ = self.expect(TokenKind::Eq, "`=` after the type alias name");
        let ty = self.parse_type();
        if !self.eat(TokenKind::Semicolon) {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("a type alias ends with `;`, found {found}"),
            )
            .help("write `type Name = Type;`")
            .emit();
            self.skip_declaration();
        }
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_item_with_modifiers(
            ItemKind::TypeAlias(TypeAliasDecl {
                name,
                name_span,
                name_ctx,
                generics,
                where_clause,
                ty,
            }),
            span,
            self.item_modifiers,
        )
    }

    fn parse_struct(&mut self) -> ItemId {
        let keyword = self.bump();
        let (name, name_span, name_ctx) = self.expect_name("a struct name");
        let generics = self.parse_generic_params();
        let where_clause = self.parse_where_clause();
        self.parse_struct_body(
            keyword.span,
            name,
            name_span,
            name_ctx,
            generics,
            where_clause,
            false,
        )
    }

    fn parse_union(&mut self) -> ItemId {
        let keyword = self.bump();
        let (name, name_span, name_ctx) = self.expect_name("a union name");
        let generics = self.parse_generic_params();
        let where_clause = self.parse_where_clause();
        let fields = self.parse_named_field_list("union");
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_item_with_modifiers(
            ItemKind::Union(UnionDecl {
                name,
                name_span,
                name_ctx,
                generics,
                where_clause,
                fields,
            }),
            span,
            self.item_modifiers,
        )
    }

    fn parse_enum(&mut self) -> ItemId {
        let keyword = self.bump();
        let (name, name_span, name_ctx) = self.expect_name("an enum name");
        let generics = self.parse_generic_params();
        let where_clause = self.parse_where_clause();
        let _ = self.expect(TokenKind::LBrace, "`{` after the enum name");

        let mut variants = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.is_eof() {
            let before = self.consumed;
            variants.push(self.parse_enum_variant());

            if self.eat(TokenKind::Comma) {
                continue;
            }
            if self.at(TokenKind::RBrace) || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` between variants, found {found}"),
            )
            .help("separate variants with `,`")
            .emit();
            if !matches!(self.current_kind(), TokenKind::Ident(_)) {
                break;
            }
            self.ensure_progress(before);
        }

        let _ = self.expect(TokenKind::RBrace, "`}` to close the enum");
        let span = keyword.span.cover(self.previous_span());
        self.builder.push_item_with_modifiers(
            ItemKind::Enum(EnumDecl {
                name,
                name_span,
                name_ctx,
                generics,
                where_clause,
                variants,
            }),
            span,
            self.item_modifiers,
        )
    }

    /// Parses one variant: a name, optionally followed by positional or named
    /// fields.
    pub(crate) fn parse_enum_variant(&mut self) -> VariantDeclId {
        let docs = self.take_docs();
        let prefix = self.parse_declaration_prefix();
        let modifiers = prefix.modifiers;
        if modifiers.has_visibility {
            self.error(
                codes::E2079,
                self.current_span(),
                "a variant cannot have a visibility modifier",
            )
            .help("variants inherit the visibility of their enum")
            .emit();
        }
        if modifiers.cfg.is_some() {
            self.error(
                codes::E2085,
                self.current_span(),
                "a variant cannot have a `cfg` condition",
            )
            .help("place `cfg` on the enum or on the code that matches the variant")
            .emit();
        }
        if modifiers.is_bench {
            self.error(
                codes::E1001,
                self.current_span(),
                "a variant cannot be a benchmark",
            )
            .help("remove `bench`; it applies to functions")
            .emit();
        }
        let (name, name_span) = self.expect_ident("a variant name");
        let fields = if self.at(TokenKind::LParen) {
            let tuple_fields = self.parse_tuple_variant_fields();
            if self.at(TokenKind::LBrace) {
                self.error(
                    codes::E1010,
                    self.current_span(),
                    "a variant cannot have both positional and named fields",
                )
                .help("choose `Variant(Type, ...)` or `Variant { name: Type, ... }`")
                .emit();
                self.skip_variant_braces();
            }
            if tuple_fields.is_empty() {
                VariantFieldList::Unit
            } else {
                VariantFieldList::Tuple(tuple_fields)
            }
        } else if self.at(TokenKind::LBrace) {
            VariantFieldList::Named(self.parse_named_variant_fields())
        } else {
            VariantFieldList::Unit
        };

        let span = name_span.cover(self.previous_span());
        let variant = self.builder.push_variant_with_cfg(
            name,
            name_span,
            fields,
            span,
            modifiers.cfg,
            modifiers.deprecated,
        );
        self.builder.set_variant_docs(variant, docs);
        self.builder
            .set_variant_attributes(variant, prefix.attributes);
        self.skip_trivia_through(self.previous_span());
        variant
    }

    /// Parses a positional field list, starting at `(`.
    ///
    /// A positional field has only a type. A written name is diagnosed and then
    /// skipped, so the rest of the list still parses into a usable declaration.
    fn parse_tuple_variant_fields(&mut self) -> Vec<TupleFieldDeclId> {
        self.bump();
        let mut fields = Vec::new();
        while !self.at(TokenKind::RParen) && !self.is_eof() {
            let before = self.consumed;
            if self.at_name("deprecated") && matches!(self.peek_kind(), Some(TokenKind::LParen)) {
                let span = self.current_span();
                let _ = self.parse_deprecated();
                self.error(
                    codes::E2079,
                    span,
                    "a positional field cannot be deprecated",
                )
                .help("name the field or deprecate the variant instead")
                .emit();
            }
            if matches!(self.current_kind(), TokenKind::Ident(_))
                && self.peek_kind() == Some(TokenKind::Colon)
            {
                let field_name = self.bump();
                self.bump();
                self.error(
                    codes::E1010,
                    field_name.span.cover(self.previous_span()),
                    "a positional field has no name",
                )
                .help("write only the field type, such as `Some(i32)`")
                .emit();
            }
            let ty = self.parse_type();
            let span = self.builder.ast().ty(ty).span;
            fields.push(self.builder.push_tuple_field(ty, span));

            if self.eat(TokenKind::Comma) {
                continue;
            }
            if self.at(TokenKind::RParen) || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` or `)` in the positional field list, found {found}"),
            )
            .help("separate field types with `,`")
            .emit();
            if !is_type_start(self.current_kind()) {
                break;
            }
            self.ensure_progress(before);
        }
        let _ = self.expect(TokenKind::RParen, "`)` to close the positional fields");
        if fields.is_empty() {
            self.error(
                codes::E1010,
                self.previous_span(),
                "an empty positional field list is written as a unit variant",
            )
            .help("remove the parentheses, as in `Variant`")
            .emit();
        }
        fields
    }

    /// Parses a named field list, starting at `{`.
    fn parse_named_variant_fields(&mut self) -> Vec<FieldDeclId> {
        let _ = self.expect(TokenKind::LBrace, "`{` to start the variant fields");
        let mut fields = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.is_eof() {
            let before = self.consumed;
            fields.push(self.parse_named_field(FieldContext::Variant, "variant"));
            if self.eat(TokenKind::Comma) {
                continue;
            }
            if self.at(TokenKind::RBrace) || self.is_eof() {
                break;
            }
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `,` between fields, found {found}"),
            )
            .help("separate fields with `,`")
            .emit();
            if !matches!(self.current_kind(), TokenKind::Ident(_)) {
                break;
            }
            self.ensure_progress(before);
        }
        let _ = self.expect(TokenKind::RBrace, "`}` to close the variant");
        fields
    }

    /// Skips a reserved parameter list after a diagnostic.
    ///
    /// Both spellings a later language item reserves (`Name(...)` and
    /// `Name<...>`) are consumed here so the declaration's remaining tokens still
    /// belong to the item. Balanced skipping keeps recovery local, and a
    /// declaration that never closes stops at the next `;` so the following item
    /// is not swallowed.
    fn skip_parameter_list(&mut self) {
        let parenthesized = self.at(TokenKind::LParen);
        let (open, close) = if parenthesized {
            (TokenKind::LParen, TokenKind::RParen)
        } else {
            (TokenKind::Lt, TokenKind::Gt)
        };
        if !self.eat(open) {
            return;
        }
        let mut depth = 1usize;
        while !self.is_eof() && depth > 0 {
            match self.current_kind() {
                TokenKind::Semicolon | TokenKind::RBrace if parenthesized => break,
                kind if kind == open => {
                    depth += 1;
                    self.bump();
                }
                kind if kind == close => {
                    depth -= 1;
                    self.bump();
                }
                TokenKind::Shr => {
                    depth = depth.saturating_sub(2);
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
        if depth > 0 {
            let (open, close) = if parenthesized {
                ('(', ')')
            } else {
                ('<', '>')
            };
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected `{close}` to close the parameter list"),
            )
            .help(format!("add the missing `{close}` after `{open}`"))
            .emit();
        }
    }

    /// Skips a discarded braced field list after a mixed-form diagnostic.
    ///
    /// The nodes cannot be attached to the variant because the positional form
    /// already owns its fields, and leaving them in the AST arena would violate
    /// the reachability invariant. Balanced skipping keeps recovery local.
    fn skip_variant_braces(&mut self) {
        if !self.eat(TokenKind::LBrace) {
            return;
        }
        let mut depth = 1usize;
        while !self.is_eof() && depth > 0 {
            match self.current_kind() {
                TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RBrace => {
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
        if depth > 0 {
            self.error(
                codes::E1002,
                self.current_span(),
                "expected `}` to close the variant fields",
            )
            .help("add the missing `}`")
            .emit();
        }
    }

    /// Returns the current token; at or past the end, a synthetic `Eof` at the
    /// zero-width position where the stream ends.
    pub(crate) fn current(&self) -> Token {
        self.pending
            .or_else(|| self.tokens.get(self.index).copied())
            .unwrap_or(Token {
                kind: TokenKind::Eof,
                span: self.eof,
                preceded_by_newline: false,
                ctx: seal_symbol::SyntaxContextId::ROOT,
            })
    }

    #[inline]
    pub(crate) fn current_kind(&self) -> TokenKind {
        self.current().kind
    }

    #[inline]
    pub(crate) fn current_span(&self) -> Span {
        self.current().span
    }

    /// Returns the kind of the token after the current one, if any.
    #[inline]
    pub(crate) fn peek_kind(&self) -> Option<TokenKind> {
        let offset = if self.pending.is_some() { 0 } else { 1 };
        self.tokens.get(self.index + offset).map(|token| token.kind)
    }

    /// Returns the kind `offset` tokens after the current one, if any.
    ///
    /// A pending split token shifts the whole window by one, exactly like
    /// [`Parser::peek_kind`].
    pub(crate) fn nth_kind(&self, offset: usize) -> Option<TokenKind> {
        self.nth_token(offset).map(|token| token.kind)
    }

    /// Returns the token `offset` tokens after the current one, if any.
    pub(crate) fn nth_token(&self, offset: usize) -> Option<Token> {
        let start = if self.pending.is_some() { 0 } else { 1 };
        if offset == 0 {
            return self
                .pending
                .or_else(|| self.tokens.get(self.index).copied());
        }
        self.tokens.get(self.index + start + offset - 1).copied()
    }

    /// Returns `true` when the token `offset` places ahead is the name `name`.
    pub(crate) fn nth_name(&self, offset: usize, name: &str) -> bool {
        match self.nth_kind(offset) {
            Some(TokenKind::Ident(symbol)) => self.interner.resolve(symbol) == name,
            _ => false,
        }
    }

    /// Consumes the current token when it has `kind`, without reporting.
    #[inline]
    pub(crate) fn accept(&mut self, kind: TokenKind) -> bool {
        self.eat(kind)
    }

    /// Consumes tokens until `predicate` holds for the current position.
    ///
    /// A predicate that never holds stops at end of file, and the loop always
    /// consumes at least one token per iteration, so a caller cannot spin.
    pub(crate) fn skip_until(&mut self, mut predicate: impl FnMut(&Self) -> bool) {
        while !self.is_eof() && !predicate(self) {
            self.bump();
        }
    }

    /// Requires an identifier and returns its name, span, and context.
    pub(crate) fn expect_name(
        &mut self,
        context: &str,
    ) -> (Symbol, Span, seal_symbol::SyntaxContextId) {
        let ctx = self.current().ctx;
        let (symbol, span) = self.expect_ident(context);
        (symbol, span, ctx)
    }

    /// Returns the intern table this parse uses.
    #[inline]
    pub(crate) fn interner(&self) -> &seal_symbol::Interner {
        self.interner
    }

    #[inline]
    pub(crate) fn previous_span(&self) -> Span {
        self.previous
    }

    /// Returns `true` at end of file, including a malformed stream without `Eof`.
    #[inline]
    pub(crate) fn is_eof(&self) -> bool {
        matches!(self.current_kind(), TokenKind::Eof)
    }

    /// Returns `true` if the current token has the given data-less kind.
    #[inline]
    pub(crate) fn at(&self, kind: TokenKind) -> bool {
        self.current_kind() == kind
    }

    /// Returns `true` when the current token is the identifier `name`.
    ///
    /// Contextual keywords are spellings, not token kinds, so a parser position
    /// asks for the spelling and leaves the name usable everywhere else.
    pub(crate) fn at_name(&self, name: &str) -> bool {
        match self.current_kind() {
            TokenKind::Ident(symbol) => self.interner.resolve(symbol) == name,
            _ => false,
        }
    }

    /// Consumes and returns the current token. `Eof` is never consumed.
    pub(crate) fn bump(&mut self) -> Token {
        seal_cancel::checkpoint();
        if let Some(token) = self.pending.take() {
            self.consumed += 1;
            self.previous = token.span;
            self.previous_ctx = token.ctx;
            return token;
        }
        let token = self.current();
        if !matches!(token.kind, TokenKind::Eof) && self.index < self.tokens.len() {
            self.index += 1;
            self.consumed += 1;
        }
        self.previous = token.span;
        self.previous_ctx = token.ctx;
        token
    }

    /// Consumes the current token if it has `kind`.
    pub(crate) fn eat(&mut self, kind: TokenKind) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    /// Requires `kind`, reporting E1002 if it is missing. Does not consume a
    /// mismatched token, so the caller's recovery can decide what to do.
    pub(crate) fn expect(&mut self, kind: TokenKind, expected: &str) -> bool {
        if self.eat(kind) {
            true
        } else {
            let found = self.describe(self.current_kind());
            self.error(
                codes::E1002,
                self.current_span(),
                format!("expected {expected}, found {found}"),
            )
            .help(format!("expected {expected} here"))
            .emit();
            false
        }
    }

    /// Requires an identifier and returns its symbol and span.
    pub(crate) fn expect_ident(&mut self, context: &str) -> (Symbol, Span) {
        let token = self.current();
        match token.kind {
            TokenKind::Ident(symbol) => {
                let _ = self.check_hole(symbol, token.span, &[CaptureKind::Ident]);
                self.bump();
                (symbol, token.span)
            }
            _ => {
                let found = self.describe(token.kind);
                let help = match token.kind.spelling() {
                    Some(keyword) => {
                        format!("`{keyword}` is a reserved keyword; rename the identifier")
                    }
                    None => "identifiers start with a letter or `_`".to_owned(),
                };
                self.error(
                    codes::E1005,
                    token.span,
                    format!("expected {context}, found {found}"),
                )
                .help(help)
                .emit();
                (Symbol::EMPTY, token.span)
            }
        }
    }

    /// Rejects a macro sigil outside a macro rule or template.
    ///
    /// `$`, `#`, and a backtick are ordinary tokens so the expansion engine can
    /// read them from a token tree, but source code has no rule or template that
    /// could give them a meaning here. Consumes the token and reports the
    /// dedicated code; returns `false` when the current token is not a sigil.
    pub(crate) fn reject_sigil(&mut self) -> bool {
        let (code, message, help) = match self.current_kind() {
            TokenKind::Dollar => (
                codes::E1018,
                "`$` is only allowed inside a macro rule",
                "write `$name:kind` in the matcher of a `macro` item, or remove the `$`",
            ),
            TokenKind::Hash => (
                codes::E1019,
                "`#` is only allowed inside a macro template",
                "remove the `#`; comments use `//` and `/* ... */`",
            ),
            TokenKind::Backtick(_) => (
                codes::E1020,
                "an identifier template is only allowed inside a macro template",
                "remove the backticks and write the name directly",
            ),
            _ => return false,
        };
        let span = self.current_span();
        self.error(code, span, message).help(help).emit();
        self.bump();
        true
    }

    /// Builds a diagnostic in this file's position space.
    pub(crate) fn error(
        &self,
        code: ErrorCode,
        span: Span,
        message: impl Into<String>,
    ) -> ErrorBuilder<'_> {
        self.dcx
            .error(message)
            .code(code.diag_code())
            .primary(span, "")
    }

    /// Reports a bounded-recursion failure.
    pub(crate) fn report_depth(&self, span: Span) {
        self.error(
            codes::E1008,
            span,
            "expression or type is nested too deeply",
        )
        .help("simplify it or split it into several `let` bindings")
        .emit();
    }

    /// Builds the error expression used when the depth limit is hit, consuming
    /// one token so the caller always makes progress.
    pub(crate) fn depth_error_expr(&mut self, span: Span) -> ExprId {
        self.report_depth(span);
        if !self.is_eof() {
            self.bump();
        }
        let span = span.cover(self.previous_span());
        self.builder.push_expr(seal_ast::ExprKind::Error, span)
    }

    /// Builds the error type used when the depth limit is hit.
    pub(crate) fn depth_error_type(&mut self, span: Span) -> TypeId {
        self.report_depth(span);
        self.builder.push_type(seal_ast::TypeKind::Error, span)
    }

    /// Parses a braced const expression in a generic argument list.
    ///
    /// A complex expression in an argument list must be braced, so the caller
    /// only reaches this when `{` starts the argument. The braces belong to the
    /// expression span, and its value is the block's tail expression.
    pub(crate) fn parse_braced_const_expr(&mut self) -> (ExprId, Span) {
        let open = self.current_span();
        let block = self.parse_block();
        let span = open.cover(self.previous_span());
        let expr = self.builder.push_expr(ExprKind::Block(block), span);
        (expr, span)
    }

    /// Parses a full const expression in an array length or const default.
    ///
    /// The surrounding delimiter (`]`, `;`, `,`, or the closing `>` of a
    /// generic list) ends the expression. An empty or malformed expression is
    /// diagnosed with `code` at the position where an expression was expected.
    pub(crate) fn parse_const_expr(&mut self, context: &str, code: ErrorCode) -> (ExprId, Span) {
        if self.is_eof()
            || self.at(TokenKind::RBracket)
            || self.at(TokenKind::RParen)
            || self.at_generic_expression_close()
        {
            let span = self.current_span();
            let found = self.describe(self.current_kind());
            let article = if context.starts_with(['a', 'e', 'i', 'o', 'u']) {
                "an"
            } else {
                "a"
            };
            self.error(
                code,
                span,
                format!("expected {article} {context}, found {found}"),
            )
            .help(format!("write a constant expression for the {context}"))
            .emit();
            return (self.builder.push_expr(ExprKind::Error, span), span);
        }
        let kind = self.current_kind();
        let starts = matches!(
            kind,
            TokenKind::Ident(_)
                | TokenKind::Int { .. }
                | TokenKind::Float { .. }
                | TokenKind::Str(_)
                | TokenKind::CStr(_)
                | TokenKind::Char(_)
                | TokenKind::Byte(_)
                | TokenKind::True
                | TokenKind::False
                | TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::LBrace
                | TokenKind::Minus
                | TokenKind::Bang
                | TokenKind::Star
                | TokenKind::Amp
                | TokenKind::Pipe
                | TokenKind::Move
                | TokenKind::If
                | TokenKind::Match
                | TokenKind::Unsafe
                | TokenKind::Return
                | TokenKind::Break
                | TokenKind::Continue
        );
        let dangling_prefix = matches!(
            kind,
            TokenKind::Minus | TokenKind::Bang | TokenKind::Star | TokenKind::Amp
        ) && matches!(
            self.peek_kind(),
            None | Some(
                TokenKind::Eof
                    | TokenKind::RBracket
                    | TokenKind::RParen
                    | TokenKind::RBrace
                    | TokenKind::Comma
            )
        );
        if !starts || dangling_prefix {
            let span = self.current_span();
            let found = self.describe(kind);
            let article = if context.starts_with(['a', 'e', 'i', 'o', 'u']) {
                "an"
            } else {
                "a"
            };
            self.error(
                code,
                span,
                format!("expected {article} {context}, found {found}"),
            )
            .help(format!("write a constant expression for the {context}"))
            .emit();
            if !dangling_prefix && !self.is_eof() {
                self.bump();
            }
            return (self.builder.push_expr(ExprKind::Error, span), span);
        }
        let expr = self.parse_expr(0);
        let span = self.builder.ast().expr(expr).span;
        (expr, span)
    }

    /// Parses one const argument in a generic argument list.
    ///
    /// Literals, a negated integer literal, a braced expression, and a path are
    /// accepted. A path is parsed by the type parser because the parser cannot
    /// know whether it names a type or a const parameter.
    pub(crate) fn parse_const_arg_expr(&mut self) -> (ExprId, Span) {
        if self.at(TokenKind::LBrace) {
            return self.parse_braced_const_expr();
        }
        let token = self.current();
        match token.kind {
            TokenKind::Int {
                value,
                base,
                suffix,
            } => {
                self.bump();
                let suffix = self.suffix(suffix);
                let expr = self.builder.push_expr(
                    ExprKind::Lit(Literal::Int {
                        value,
                        base: base.radix(),
                        suffix,
                    }),
                    token.span,
                );
                (expr, token.span)
            }
            TokenKind::Char(character) => {
                self.bump();
                let expr = self
                    .builder
                    .push_expr(ExprKind::Lit(Literal::Char(character)), token.span);
                (expr, token.span)
            }
            TokenKind::True => {
                self.bump();
                let expr = self
                    .builder
                    .push_expr(ExprKind::Lit(Literal::Bool(true)), token.span);
                (expr, token.span)
            }
            TokenKind::False => {
                self.bump();
                let expr = self
                    .builder
                    .push_expr(ExprKind::Lit(Literal::Bool(false)), token.span);
                (expr, token.span)
            }
            TokenKind::Minus => {
                self.bump();
                let operand = self.parse_expr(13);
                let operand_span = self.builder.ast().expr(operand).span;
                let span = token.span.cover(operand_span);
                let expr = self.builder.push_expr(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand,
                    },
                    span,
                );
                (expr, span)
            }
            _ => {
                let found = self.describe(token.kind);
                self.error(
                    codes::E1002,
                    token.span,
                    format!("expected a const argument, found {found}"),
                )
                .help("write a scalar literal, a const parameter, or a braced expression")
                .emit();
                if !is_expression_stop(token.kind) {
                    self.bump();
                }
                let expr = self.builder.push_expr(ExprKind::Error, token.span);
                (expr, token.span)
            }
        }
    }

    /// Parses an array type length as a full const expression.
    ///
    /// Scalar typing, suffix spelling, and range are checked after lowering, so
    /// the parser only reports syntax it cannot recognize.
    pub(crate) fn parse_type_array_length(&mut self) -> (ExprId, Span) {
        self.parse_const_expr("array length", codes::E1009)
    }

    /// Advances one token if the caller consumed nothing, preventing hangs.
    ///
    /// Progress counts logical tokens, including a virtual token split from
    /// `>>`, so consuming only the pending token is not mistaken for a stall.
    pub(crate) fn ensure_progress(&mut self, before: usize) {
        if self.consumed == before && !self.is_eof() {
            self.bump();
        }
    }

    /// Returns a human-readable description of a token kind for diagnostics.
    pub(crate) fn describe(&self, kind: TokenKind) -> String {
        match kind {
            TokenKind::Ident(symbol) => format!("`{}`", self.interner.resolve(symbol)),
            TokenKind::Int { .. } => "a number".to_owned(),
            TokenKind::Float { .. } => "a floating-point number".to_owned(),
            TokenKind::Str(_) => "a string literal".to_owned(),
            TokenKind::CStr(_) => "a C string literal".to_owned(),
            TokenKind::Char(_) => "a character literal".to_owned(),
            TokenKind::Byte(_) => "a byte literal".to_owned(),
            TokenKind::Eof => "end of file".to_owned(),
            TokenKind::Error => "a malformed token".to_owned(),
            other => match other.spelling() {
                Some(name) => format!("`{name}`"),
                None => "a token".to_owned(),
            },
        }
    }
}

/// Returns `true` when a token can start a type.
fn is_type_start(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Star | TokenKind::LBracket | TokenKind::Ident(_)
    )
}

/// Returns `true` when a token cannot start an expression and parsing should
/// stop without consuming it.
pub(crate) fn is_expression_stop(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Eof
            | TokenKind::LBrace
            | TokenKind::RBrace
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::Semicolon
            | TokenKind::Comma
            | TokenKind::Colon
            | TokenKind::Arrow
            | TokenKind::FatArrow
    )
}

/// Returns `true` when a token can start an expression, used by recovery.
pub(crate) fn can_start_expr(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Ident(_)
            | TokenKind::Int { .. }
            | TokenKind::Float { .. }
            | TokenKind::Str(_)
            | TokenKind::CStr(_)
            | TokenKind::Char(_)
            | TokenKind::Byte(_)
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Minus
            | TokenKind::Bang
            | TokenKind::Tilde
            | TokenKind::Amp
            | TokenKind::Star
            | TokenKind::PlusPlus
            | TokenKind::MinusMinus
            | TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::Lt
            | TokenKind::If
            | TokenKind::Match
            | TokenKind::Unsafe
            | TokenKind::Return
            | TokenKind::Break
            | TokenKind::Continue
            | TokenKind::Move
            | TokenKind::Pipe
            | TokenKind::OrOr
            | TokenKind::Error
    )
}

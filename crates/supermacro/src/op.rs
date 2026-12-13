//! The operation table.
//!
//! The table is the compiler's manifest: one entry per host operation, with the
//! arity, the argument kinds, the result kind, and the capability it needs. It is
//! built once, sorted by name, and frozen, so a lookup is a binary search and two
//! builds of the same compiler have the same table.
//!
//! The standard library declares the same operations in
//! `std::supermacro::raw`. A test compares the two tables, so a declaration that
//! drifts from its handler is a build failure rather than a call that fails at
//! the boundary in a user's build.

use crate::capability::Capability;

/// The kind of one argument or result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ArgKind {
    /// A `usize`, which is also how a handle travels.
    Usize,
    /// An `i128`.
    Int,
    /// A `u128`.
    UInt,
    /// A `bool`.
    Bool,
    /// A `char`.
    Char,
    /// A `*str`, borrowed text.
    Text,
    /// A handle to a token stream.
    Stream,
    /// A handle to one token.
    Token,
    /// A handle to a source span.
    Span,
    /// A handle to a cursor.
    Cursor,
    /// A handle to a diagnostic.
    Diagnostic,
    /// A handle to one node of a lossless syntax tree.
    Syntax,
    /// A handle to a list of syntax nodes.
    SyntaxList,
    /// A handle to a declaration builder.
    Builder,
    /// A handle to a type the front end resolved.
    Type,
    /// A handle to the answer of one type question.
    Query,
    /// A handle to one definition a query answered.
    Def,
    /// A handle to a list of definitions a query answered.
    DefList,
}

impl ArgKind {
    /// Returns the name a diagnostic uses for this kind.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Usize => "usize",
            Self::Int => "i128",
            Self::UInt => "u128",
            Self::Bool => "bool",
            Self::Char => "char",
            Self::Text => "text",
            Self::Stream => "TokenStream",
            Self::Token => "Token",
            Self::Span => "Span",
            Self::Cursor => "Cursor",
            Self::Diagnostic => "Diagnostic",
            Self::Syntax => "Syntax",
            Self::SyntaxList => "SyntaxList",
            Self::Builder => "Builder",
            Self::Type => "Ty",
            Self::Query => "Query",
            Self::Def => "Def",
            Self::DefList => "DefList",
        }
    }
}

/// One host operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpSpec {
    /// The stable operation name, as written in `@host("...")`.
    pub name: &'static str,
    /// Argument kinds in declaration order.
    pub args: &'static [ArgKind],
    /// The result kind.
    pub ret: ArgKind,
    /// The capability the invocation must hold.
    pub capability: Capability,
}

impl OpSpec {
    /// Returns the number of arguments the operation takes.
    pub fn arity(&self) -> usize {
        self.args.len()
    }
}

/// The operations this compiler implements, sorted by name.
///
/// The list is the whole kernel for this slice: token access, stream
/// construction, the canonical printer, and span facts. Queries, emission,
/// diagnostics, hygiene, parsing, configuration, and tracing are later slices,
/// and each one adds entries here instead of adding a second dispatch path.
pub const OPERATIONS: &[OpSpec] = &[
    OpSpec {
        name: "attribute.arguments",
        args: &[ArgKind::Usize],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "attribute.at",
        args: &[ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "attribute.helpers",
        args: &[ArgKind::Usize, ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "attribute.len",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "attribute.path",
        args: &[ArgKind::Usize],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "attribute.span",
        args: &[ArgKind::Usize],
        ret: ArgKind::Span,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "budget.remaining_heap",
        args: &[],
        ret: ArgKind::UInt,
        capability: Capability::Budget,
    },
    OpSpec {
        name: "budget.remaining_host_calls",
        args: &[],
        ret: ArgKind::UInt,
        capability: Capability::Budget,
    },
    OpSpec {
        name: "budget.remaining_steps",
        args: &[],
        ret: ArgKind::UInt,
        capability: Capability::Budget,
    },
    OpSpec {
        name: "build.bench",
        args: &[],
        ret: ArgKind::Bool,
        capability: Capability::Target,
    },
    OpSpec {
        name: "build.debug_assertions",
        args: &[],
        ret: ArgKind::Bool,
        capability: Capability::Target,
    },
    OpSpec {
        name: "build.test",
        args: &[],
        ret: ArgKind::Bool,
        capability: Capability::Target,
    },
    OpSpec {
        name: "builder.attribute",
        args: &[ArgKind::Builder, ArgKind::Stream],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "builder.build",
        args: &[ArgKind::Builder],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "builder.error_rule",
        args: &[ArgKind::Builder],
        ret: ArgKind::Text,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "builder.error_span",
        args: &[ArgKind::Builder],
        ret: ArgKind::Span,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "builder.new",
        args: &[ArgKind::Usize, ArgKind::Token],
        ret: ArgKind::Builder,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "builder.push",
        args: &[ArgKind::Builder, ArgKind::Usize, ArgKind::Stream],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "builder.visibility",
        args: &[ArgKind::Builder, ArgKind::Usize],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "config.get",
        args: &[ArgKind::Text],
        ret: ArgKind::Query,
        capability: Capability::Config,
    },
    OpSpec {
        name: "config.keys",
        args: &[],
        ret: ArgKind::Query,
        capability: Capability::Config,
    },
    OpSpec {
        name: "context.call_site",
        args: &[],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.def_site",
        args: &[],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.fresh",
        args: &[],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.ident",
        args: &[ArgKind::Text, ArgKind::Usize, ArgKind::Span],
        ret: ArgKind::Token,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.join",
        args: &[ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.scope_at",
        args: &[ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.scope_len",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.site_at",
        args: &[ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.site_len",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.strip",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.token",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "context.with_token",
        args: &[ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Token,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.advance",
        args: &[ArgKind::Cursor, ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.bump",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Token,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.delimited",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Cursor,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.eat",
        args: &[ArgKind::Cursor, ArgKind::Usize],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.expect",
        args: &[ArgKind::Cursor, ArgKind::Usize],
        ret: ArgKind::Token,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.fork",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Cursor,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.is_eof",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.is_group",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.mark",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.new",
        args: &[ArgKind::Stream],
        ret: ArgKind::Cursor,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.peek",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Token,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.reset",
        args: &[ArgKind::Cursor, ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.rest",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.span",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Span,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.trivia",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "cursor.ungroup",
        args: &[ArgKind::Cursor],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "diag.emit",
        args: &[ArgKind::Diagnostic],
        ret: ArgKind::Usize,
        capability: Capability::Diag,
    },
    OpSpec {
        name: "diag.help",
        args: &[ArgKind::Diagnostic, ArgKind::Text],
        ret: ArgKind::Diagnostic,
        capability: Capability::Diag,
    },
    OpSpec {
        name: "diag.label",
        args: &[
            ArgKind::Diagnostic,
            ArgKind::Usize,
            ArgKind::Text,
            ArgKind::Bool,
        ],
        ret: ArgKind::Diagnostic,
        capability: Capability::Diag,
    },
    OpSpec {
        name: "diag.new",
        args: &[ArgKind::Usize, ArgKind::Usize, ArgKind::Text],
        ret: ArgKind::Diagnostic,
        capability: Capability::Diag,
    },
    OpSpec {
        name: "diag.note",
        args: &[ArgKind::Diagnostic, ArgKind::Text],
        ret: ArgKind::Diagnostic,
        capability: Capability::Diag,
    },
    OpSpec {
        name: "diag.suggest",
        args: &[
            ArgKind::Diagnostic,
            ArgKind::Usize,
            ArgKind::Text,
            ArgKind::Usize,
        ],
        ret: ArgKind::Diagnostic,
        capability: Capability::Diag,
    },
    OpSpec {
        name: "env.get",
        args: &[ArgKind::Text],
        ret: ArgKind::Query,
        capability: Capability::Env,
    },
    OpSpec {
        name: "expand.diag_at",
        args: &[ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Diagnostic,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.diag_len",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_api",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_capability_at",
        args: &[ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Text,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_capability_len",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_engine",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_form",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_heap",
        args: &[ArgKind::Usize],
        ret: ArgKind::UInt,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_helper_at",
        args: &[ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Text,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_helper_len",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_mode",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_name",
        args: &[ArgKind::Usize],
        ret: ArgKind::Text,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_span",
        args: &[ArgKind::Usize],
        ret: ArgKind::Span,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.info_steps",
        args: &[ArgKind::Usize],
        ret: ArgKind::UInt,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.outcome_diagnostics",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.outcome_form",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.outcome_kind",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.outcome_message",
        args: &[ArgKind::Usize],
        ret: ArgKind::Text,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.outcome_ref",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.outcome_tokens",
        args: &[ArgKind::Usize],
        ret: ArgKind::Stream,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.resolve",
        args: &[ArgKind::Stream, ArgKind::Span],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "expand.run",
        args: &[
            ArgKind::Usize,
            ArgKind::Stream,
            ArgKind::Stream,
            ArgKind::Bool,
        ],
        ret: ArgKind::Usize,
        capability: Capability::Expand,
    },
    OpSpec {
        name: "invocation.span",
        args: &[],
        ret: ArgKind::Span,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "items.build",
        args: &[ArgKind::SyntaxList],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "items.new",
        args: &[],
        ret: ArgKind::SyntaxList,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "items.push",
        args: &[ArgKind::SyntaxList, ArgKind::Syntax],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "list.at",
        args: &[ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "list.len",
        args: &[ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "list.new",
        args: &[],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "list.push",
        args: &[ArgKind::Usize, ArgKind::Stream],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "parse.cursor",
        args: &[ArgKind::Cursor, ArgKind::Usize],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "parse.fragment",
        args: &[ArgKind::Usize, ArgKind::Stream],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "query.align",
        args: &[ArgKind::Query],
        ret: ArgKind::Usize,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.bool",
        args: &[ArgKind::Query],
        ret: ArgKind::Bool,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.config_at",
        args: &[ArgKind::Query, ArgKind::Usize],
        ret: ArgKind::Query,
        capability: Capability::Config,
    },
    OpSpec {
        name: "query.config_bool",
        args: &[ArgKind::Query],
        ret: ArgKind::Bool,
        capability: Capability::Config,
    },
    OpSpec {
        name: "query.config_int",
        args: &[ArgKind::Query],
        ret: ArgKind::Int,
        capability: Capability::Config,
    },
    OpSpec {
        name: "query.config_kind",
        args: &[ArgKind::Query],
        ret: ArgKind::Usize,
        capability: Capability::Config,
    },
    OpSpec {
        name: "query.config_len",
        args: &[ArgKind::Query],
        ret: ArgKind::Usize,
        capability: Capability::Config,
    },
    OpSpec {
        name: "query.config_text",
        args: &[ArgKind::Query],
        ret: ArgKind::Text,
        capability: Capability::Config,
    },
    OpSpec {
        name: "query.const_bool",
        args: &[ArgKind::Query],
        ret: ArgKind::Bool,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.const_char",
        args: &[ArgKind::Query],
        ret: ArgKind::Char,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.const_float_bits",
        args: &[ArgKind::Query],
        ret: ArgKind::UInt,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.const_int",
        args: &[ArgKind::Query],
        ret: ArgKind::Int,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.const_kind",
        args: &[ArgKind::Query],
        ret: ArgKind::Usize,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.const_of",
        args: &[ArgKind::Def],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.const_text",
        args: &[ArgKind::Query],
        ret: ArgKind::Text,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.const_uint",
        args: &[ArgKind::Query],
        ret: ArgKind::UInt,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def",
        args: &[ArgKind::Query],
        ret: ArgKind::Def,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_attribute_count",
        args: &[ArgKind::Def],
        ret: ArgKind::Usize,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_declared_type",
        args: &[ArgKind::Def],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_docs",
        args: &[ArgKind::Def],
        ret: ArgKind::Text,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_fields",
        args: &[ArgKind::Def],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_has_docs",
        args: &[ArgKind::Def],
        ret: ArgKind::Bool,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_kind",
        args: &[ArgKind::Def],
        ret: ArgKind::Usize,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_list",
        args: &[ArgKind::Query],
        ret: ArgKind::DefList,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_list_at",
        args: &[ArgKind::DefList, ArgKind::Usize],
        ret: ArgKind::Def,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_list_len",
        args: &[ArgKind::DefList],
        ret: ArgKind::Usize,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_methods",
        args: &[ArgKind::Def],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_name",
        args: &[ArgKind::Def],
        ret: ArgKind::Text,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_name_span",
        args: &[ArgKind::Def],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_named",
        args: &[ArgKind::Def],
        ret: ArgKind::Bool,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_span",
        args: &[ArgKind::Def],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_type",
        args: &[ArgKind::Def],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_variants",
        args: &[ArgKind::Def],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.def_visibility",
        args: &[ArgKind::Def],
        ret: ArgKind::Usize,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.expression_type",
        args: &[ArgKind::Stream],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.implements",
        args: &[ArgKind::Type, ArgKind::Stream],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.impls_of",
        args: &[ArgKind::Stream],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.kind",
        args: &[ArgKind::Query],
        ret: ArgKind::Usize,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.message",
        args: &[ArgKind::Query],
        ret: ArgKind::Text,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.module_items",
        args: &[ArgKind::Stream],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.resolve_definition",
        args: &[ArgKind::Stream],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.resolve_type",
        args: &[ArgKind::Stream],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.size",
        args: &[ArgKind::Query],
        ret: ArgKind::Usize,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.span",
        args: &[ArgKind::Query],
        ret: ArgKind::Span,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.text",
        args: &[ArgKind::Query],
        ret: ArgKind::Text,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.ty",
        args: &[ArgKind::Query],
        ret: ArgKind::Type,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.ty_def",
        args: &[ArgKind::Type],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.ty_layout",
        args: &[ArgKind::Type],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.ty_name",
        args: &[ArgKind::Type],
        ret: ArgKind::Text,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.ty_source",
        args: &[ArgKind::Type],
        ret: ArgKind::Stream,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.type_is_copy",
        args: &[ArgKind::Type],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.type_is_sized",
        args: &[ArgKind::Type],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "query.type_needs_drop",
        args: &[ArgKind::Type],
        ret: ArgKind::Query,
        capability: Capability::Query,
    },
    OpSpec {
        name: "source.read",
        args: &[ArgKind::Text],
        ret: ArgKind::Query,
        capability: Capability::Source,
    },
    OpSpec {
        name: "span.column",
        args: &[ArgKind::Span],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "span.end",
        args: &[ArgKind::Span],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "span.file",
        args: &[ArgKind::Span],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "span.is_empty",
        args: &[ArgKind::Span],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "span.join",
        args: &[ArgKind::Span, ArgKind::Span],
        ret: ArgKind::Span,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "span.line",
        args: &[ArgKind::Span],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "span.start",
        args: &[ArgKind::Span],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "span.text",
        args: &[ArgKind::Span],
        ret: ArgKind::Text,
        capability: Capability::Source,
    },
    OpSpec {
        name: "syntax.children",
        args: &[ArgKind::Syntax],
        ret: ArgKind::SyntaxList,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.decl",
        args: &[ArgKind::Stream],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.decl_lossy",
        args: &[ArgKind::Stream],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.detail",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Text,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.error_message",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Text,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.error_span",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Span,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.kind",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.list_at",
        args: &[ArgKind::SyntaxList, ArgKind::Usize],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.list_len",
        args: &[ArgKind::SyntaxList],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.parent",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.parse",
        args: &[ArgKind::Usize, ArgKind::Stream],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.parse_cursor",
        args: &[ArgKind::Usize, ArgKind::Cursor],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.parse_cursor_lossy",
        args: &[ArgKind::Usize, ArgKind::Cursor],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.parse_lossy",
        args: &[ArgKind::Usize, ArgKind::Stream],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.span",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Span,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.text",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Text,
        capability: Capability::Source,
    },
    OpSpec {
        name: "syntax.tokens",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "syntax.valid",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "target.arch",
        args: &[],
        ret: ArgKind::Text,
        capability: Capability::Target,
    },
    OpSpec {
        name: "target.endian",
        args: &[],
        ret: ArgKind::Usize,
        capability: Capability::Target,
    },
    OpSpec {
        name: "target.os",
        args: &[],
        ret: ArgKind::Text,
        capability: Capability::Target,
    },
    OpSpec {
        name: "target.pointer_width",
        args: &[],
        ret: ArgKind::Usize,
        capability: Capability::Target,
    },
    OpSpec {
        name: "target.triple",
        args: &[],
        ret: ArgKind::Text,
        capability: Capability::Target,
    },
    OpSpec {
        name: "token.at",
        args: &[ArgKind::Stream, ArgKind::Usize],
        ret: ArgKind::Token,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.balanced",
        args: &[ArgKind::Stream],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.concat",
        args: &[ArgKind::Stream, ArgKind::Stream],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.empty",
        args: &[],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.group",
        args: &[ArgKind::Stream],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.is_empty",
        args: &[ArgKind::Stream],
        ret: ArgKind::Bool,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.kind",
        args: &[ArgKind::Token],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.len",
        args: &[ArgKind::Stream],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.lex",
        args: &[ArgKind::Text],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.quote",
        args: &[ArgKind::Text],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.quote_bool",
        args: &[ArgKind::Bool],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.quote_char",
        args: &[ArgKind::Char],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.quote_int",
        args: &[ArgKind::Int],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.quote_str",
        args: &[ArgKind::Text],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.quote_uint",
        args: &[ArgKind::UInt],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.quote_usize",
        args: &[ArgKind::Usize],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.respan",
        args: &[ArgKind::Stream, ArgKind::Span],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.slice",
        args: &[ArgKind::Stream, ArgKind::Usize, ArgKind::Usize],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.span",
        args: &[ArgKind::Token],
        ret: ArgKind::Span,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.stream",
        args: &[ArgKind::Token],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.text",
        args: &[ArgKind::Token],
        ret: ArgKind::Text,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "token.to_text",
        args: &[ArgKind::Stream],
        ret: ArgKind::Text,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "trace.event",
        args: &[ArgKind::Text, ArgKind::Text],
        ret: ArgKind::Bool,
        capability: Capability::Trace,
    },
    OpSpec {
        name: "view.attribute_arguments",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.attribute_name",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Token,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.attributes",
        args: &[ArgKind::Syntax],
        ret: ArgKind::SyntaxList,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.body",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.cast",
        args: &[ArgKind::Syntax, ArgKind::Usize],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.detail",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Text,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.field_shape",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.fields",
        args: &[ArgKind::Syntax],
        ret: ArgKind::SyntaxList,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.generics",
        args: &[ArgKind::Syntax],
        ret: ArgKind::SyntaxList,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.items",
        args: &[ArgKind::Syntax],
        ret: ArgKind::SyntaxList,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.name",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Token,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.params",
        args: &[ArgKind::Syntax],
        ret: ArgKind::SyntaxList,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.path_segments",
        args: &[ArgKind::Syntax],
        ret: ArgKind::SyntaxList,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.return_type",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.self_type",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.target_type",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.trait_path",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Stream,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.type_syntax",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.value",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Syntax,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.variants",
        args: &[ArgKind::Syntax],
        ret: ArgKind::SyntaxList,
        capability: Capability::Emit,
    },
    OpSpec {
        name: "view.visibility",
        args: &[ArgKind::Syntax],
        ret: ArgKind::Usize,
        capability: Capability::Emit,
    },
];

/// Returns whether an operation reads a source the build cannot replay.
///
/// A macro body is part of a build's inputs: a clock, a thread, a terminal, a
/// process, or an ambient environment read would make the same source produce
/// different tokens on two machines. The names are a fixed table, so a new
/// nondeterministic operation is a deliberate edit here, not a heuristic.
pub fn is_nondeterministic(name: &str) -> bool {
    matches!(
        name,
        "clock.now"
            | "clock.monotonic"
            | "process.args"
            | "process.exit"
            | "thread.current"
            | "thread.spawn"
            | "terminal.read"
            | "terminal.size"
            | "env.ambient"
    )
}

/// Returns whether an operation needs the live lowering pass to answer.
///
/// `query.*` asks the front end about a declaration, `expand.*` runs another
/// expansion, and `context.*` reads or extends the hygiene table. All three
/// reach state only the pass that is running owns, so a definition that calls
/// one cannot run on a worker holding a frozen view of the program (design D13);
/// every other family works on the tokens and values the run already holds.
pub fn needs_live_pass(name: &str) -> bool {
    let Some((family, _)) = name.split_once('.') else {
        return false;
    };
    matches!(family, "query" | "expand" | "context")
}

/// The table, frozen and sorted.
///
/// A `const` cannot sort, so the table is written sorted and checked by a test.
/// A lookup is a binary search over the slice.
pub struct OpTable;

impl OpTable {
    /// Looks an operation up by name.
    pub fn lookup(name: &str) -> Option<&'static OpSpec> {
        OPERATIONS
            .binary_search_by(|operation| operation.name.cmp(name))
            .ok()
            .map(|index| &OPERATIONS[index])
    }

    /// Returns every operation in name order.
    pub fn operations() -> &'static [OpSpec] {
        OPERATIONS
    }
}

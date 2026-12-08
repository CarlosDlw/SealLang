//! The names a macro declaration sees without an import.
//!
//! A macro declaration is ordinary Seal code, and the operations it may call
//! come from the compiler. This module is where they are declared as the names
//! an author writes: the signature and the body of a `@supermacro` declaration
//! resolve a name here before the package prelude, while an ordinary function
//! never sees these names at all. That is what keeps a macro's authority
//! visible—the operations are the ones the declaration grants—without putting
//! the boundary into every module of a package.
//!
//! The re-exports carry the canonical identities of `supermacro::raw`, so a body
//! and the raw module name the same definition. The authoring types are re-exported
//! here too, so a body can write `Outcome`, `Expansion`, `Invocation`, and the mode
//! markers without importing the surface: the values and the operations that
//! produce them stay together. The constructors are ordinary functions, and a
//! macro body calls them: they compile into the definition's unit like any other
//! helper the body reaches.
//!
//! The whole declaration shares this module, so a signature writes `Invocation`
//! and `Outcome<Expr>` without an import exactly as its body writes `Expansion`
//! and `quote_text`. A qualified spelling such as
//! `std::supermacro::Invocation` reaches the same declaration, which is what a
//! reader who prefers explicit paths can write.

module supermacro::prelude;

public use supermacro::budget as budget;
public use supermacro::comment as comment;
public use supermacro::config as config;
public use supermacro::config::Config;
public use supermacro::env as env;
public use supermacro::source as source;
public use supermacro::target as target;
public use supermacro::trace as trace;
public use supermacro::attr::Attribute;
public use supermacro::attr::AttributeInput;
public use supermacro::attr::AttributeList;
public use supermacro::attr::DeriveInput;
public use supermacro::attr::MemberRef;
public use supermacro::decl::AttributeBuilder;
public use supermacro::decl::AttributeView;
public use supermacro::decl::BlockView;
public use supermacro::decl::BuildError;
public use supermacro::decl::BuilderCore;
public use supermacro::decl::ConstBuilder;
public use supermacro::decl::ConstView;
public use supermacro::decl::Decl;
public use supermacro::decl::DeclList;
public use supermacro::decl::EnumBuilder;
public use supermacro::decl::EnumView;
public use supermacro::decl::ExprView;
public use supermacro::decl::FieldBuilder;
public use supermacro::decl::FieldView;
public use supermacro::decl::FuncBuilder;
public use supermacro::decl::FuncView;
public use supermacro::decl::GenericParamView;
public use supermacro::decl::ImplBuilder;
public use supermacro::decl::ImplView;
public use supermacro::decl::ParamBuilder;
public use supermacro::decl::ParamView;
public use supermacro::decl::PathView;
public use supermacro::decl::PatternView;
public use supermacro::decl::StaticBuilder;
public use supermacro::decl::StaticView;
public use supermacro::decl::StmtView;
public use supermacro::decl::StructBuilder;
public use supermacro::decl::StructView;
public use supermacro::decl::TraitBuilder;
public use supermacro::decl::TraitView;
public use supermacro::decl::TyView;
public use supermacro::decl::TypeAliasBuilder;
public use supermacro::decl::TypeAliasView;
public use supermacro::decl::UnionBuilder;
public use supermacro::decl::UnionView;
public use supermacro::decl::UnknownDecl;
public use supermacro::decl::UseBuilder;
public use supermacro::decl::UseView;
public use supermacro::decl::VariantBuilder;
public use supermacro::decl::VariantView;
public use supermacro::decl::ViewError;
public use supermacro::decl::Visibility;
public use supermacro::decl::WhereClauseView;
public use supermacro::decl::decl_of;
public use supermacro::decl::items;
public use supermacro::cursor::Cursor;
public use supermacro::constant::Const;
public use supermacro::def::Def;
public use supermacro::def::DefKind;
public use supermacro::def::DefList;
public use supermacro::def::impls_of;
public use supermacro::def::module_items;
public use supermacro::diagnostic::Applicability;
public use supermacro::diagnostic::Diagnostic;
public use supermacro::diagnostic::Severity;
public use supermacro::diagnostic::Suggestion;
public use supermacro::expansion::Expansion;
// `ty` and `raw` are constructors here. The surface cannot re-export them
// under those names because `supermacro::ty` and `supermacro::raw` are modules;
// a qualified caller uses `Expansion::ty` or `Expansion::raw`.
public use supermacro::expansion::expr;
public use supermacro::expansion::item;
public use supermacro::expansion::pat;
public use supermacro::expansion::raw;
public use supermacro::expansion::stmt;
public use supermacro::expansion::ty;
public use supermacro::expander::DiagnosticList;
public use supermacro::expander::Engine;
public use supermacro::expander::ExpandError;
public use supermacro::expander::Form;
public use supermacro::expander::MacroInfo;
public use supermacro::expander::MacroRef;
public use supermacro::expander::Mode;
public use supermacro::expander::expand;
public use supermacro::expander::macro_info;
public use supermacro::expander::resolve_macro;
public use supermacro::context::Context;
public use supermacro::context::context_call_site;
public use supermacro::context::context_def_site;
public use supermacro::context::context_fresh;
public use supermacro::context::context_join;
public use supermacro::context::context_scope_at;
public use supermacro::context::context_scope_len;
public use supermacro::context::context_site_at;
public use supermacro::context::context_site_len;
public use supermacro::context::context_strip;
public use supermacro::context::token_context;
public use supermacro::context::token_with_context;
public use supermacro::ident::call_ident;
public use supermacro::ident::def_ident;
public use supermacro::ident::fresh_ident;
public use supermacro::ident::ident_with;
public use supermacro::ident::Ident;
public use supermacro::invocation::Invocation;
public use supermacro::mode::Expr;
public use supermacro::mode::Item;
public use supermacro::mode::Items;
public use supermacro::mode::Pat;
public use supermacro::mode::Stmt;
public use supermacro::mode::Tokens;
public use supermacro::mode::Ty;
public use supermacro::literal::Literal;
public use supermacro::outcome::Outcome;
public use supermacro::outcome::fail;
public use supermacro::outcome::failed;
public use supermacro::outcome::ok;
public use supermacro::outcome::partial;
public use supermacro::outcome::partial_with;
public use supermacro::input::MacroInput;
public use supermacro::parse::Parse;
public use supermacro::parse::ParseError;
public use supermacro::parse::Parsed;
public use supermacro::parse::parse_as;
public use supermacro::parse::parse_block;
public use supermacro::parse::parse_expr;
public use supermacro::parse::parse_ident;
public use supermacro::parse::parse_item;
public use supermacro::parse::parse_literal;
public use supermacro::parse::parse_pat;
public use supermacro::parse::parse_path;
public use supermacro::parse::parse_stmt;
public use supermacro::parse::parse_tt;
public use supermacro::parse::parse_ty;
public use supermacro::path::Path;
public use supermacro::stream::TokenStream;
public use supermacro::syntax::Node;
public use supermacro::syntax::NodeKind;
public use supermacro::syntax::NodeList;
public use supermacro::syntax::NodeView;
public use supermacro::token::Token;
public use supermacro::ty::Layout;
public use supermacro::ty::QueryError;
public use supermacro::ty::type_of;
public use supermacro::raw::cursor_new;
public use supermacro::raw::cursor_is_eof;
public use supermacro::raw::cursor_peek;
public use supermacro::raw::cursor_bump;
public use supermacro::raw::cursor_eat;
public use supermacro::raw::cursor_expect;
public use supermacro::raw::cursor_mark;
public use supermacro::raw::cursor_reset;
public use supermacro::raw::cursor_advance;
public use supermacro::raw::cursor_span;
public use supermacro::raw::cursor_delimited;
public use supermacro::raw::cursor_fork;
public use supermacro::raw::cursor_is_group;
public use supermacro::raw::cursor_trivia;
public use supermacro::raw::cursor_ungroup;
public use supermacro::raw::cursor_rest;
public use supermacro::raw::parse_cursor;
public use supermacro::raw::parse_fragment;
public use supermacro::raw::token_empty;
public use supermacro::raw::token_quote;
public use supermacro::raw::token_lex;
public use supermacro::quote::quote_empty;
public use supermacro::quote::quote_text;
public use supermacro::quote::quote_join;
public use supermacro::quote::quote_join_in_group;
public use supermacro::quote::quote_repeat;
public use supermacro::quote::quote_repeat_one_or_more;
public use supermacro::quote::quote_repeat_optional;
public use supermacro::streams::StreamList;
public use supermacro::raw::token_len;
public use supermacro::raw::token_is_empty;
public use supermacro::raw::token_at;
public use supermacro::raw::token_stream;
public use supermacro::raw::token_kind;
public use supermacro::raw::token_text;
public use supermacro::raw::token_span;
public use supermacro::raw::token_slice;
public use supermacro::raw::token_concat;
public use supermacro::raw::token_group;
public use supermacro::raw::token_to_text;
public use supermacro::raw::span_start;
public use supermacro::raw::span_end;
public use supermacro::raw::span_file;
public use supermacro::raw::span_line;
public use supermacro::raw::span_column;
public use supermacro::raw::span_is_empty;
public use supermacro::raw::span_join;
public use supermacro::raw::span_text;
public use supermacro::raw::diag_new;
public use supermacro::raw::diag_label;
public use supermacro::raw::diag_note;
public use supermacro::raw::diag_help;
public use supermacro::raw::diag_suggest;
public use supermacro::raw::diag_emit;
public use supermacro::raw::syntax_decl;
public use supermacro::raw::syntax_decl_lossy;
public use supermacro::raw::syntax_parse;
public use supermacro::raw::syntax_parse_cursor;
public use supermacro::raw::syntax_parse_cursor_lossy;
public use supermacro::raw::syntax_parse_lossy;
public use supermacro::raw::syntax_kind;
public use supermacro::raw::syntax_detail;
public use supermacro::raw::syntax_span;
public use supermacro::raw::syntax_text;
public use supermacro::raw::syntax_tokens;
public use supermacro::raw::syntax_children;
public use supermacro::raw::syntax_parent;
public use supermacro::raw::syntax_list_len;
public use supermacro::raw::syntax_list_at;
public use supermacro::raw::syntax_valid;
public use supermacro::raw::syntax_error_span;
public use supermacro::raw::syntax_error_message;
public use supermacro::raw::view_cast;
public use supermacro::raw::view_name;
public use supermacro::raw::view_visibility;
public use supermacro::raw::view_attributes;
public use supermacro::raw::view_generics;
public use supermacro::raw::view_fields;
public use supermacro::raw::view_field_shape;
public use supermacro::raw::view_variants;
public use supermacro::raw::view_params;
public use supermacro::raw::view_return_type;
public use supermacro::raw::view_body;
public use supermacro::raw::view_items;
public use supermacro::raw::view_self_type;
public use supermacro::raw::view_trait_path;
public use supermacro::raw::view_target_type;
public use supermacro::raw::view_value;
public use supermacro::raw::view_type_syntax;
public use supermacro::raw::view_attribute_name;
public use supermacro::raw::view_attribute_arguments;
public use supermacro::raw::view_path_segments;
public use supermacro::raw::view_detail;
public use supermacro::raw::builder_new;
public use supermacro::raw::builder_push;
public use supermacro::raw::builder_visibility;
public use supermacro::raw::builder_attribute;
public use supermacro::raw::builder_build;
public use supermacro::raw::builder_error_rule;
public use supermacro::raw::builder_error_span;
public use supermacro::raw::items_new;
public use supermacro::raw::items_push;
public use supermacro::raw::items_build;

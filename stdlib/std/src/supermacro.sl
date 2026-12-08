//! The authoring surface for supermacros.
//!
//! A supermacro is a function the compiler runs when a call expands. Its input is
//! the call's tokens, its output is the tokens that replace the call, and the
//! declarations here are the types that make that exchange explicit:
//!
//! - [`Invocation`] is what a bang macro's parameter is bound to: the call's
//!   tokens.
//! - [`Expansion`] is what the macro produced, in the mode its definition
//!   promised.
//! - [`Outcome`] is what the body returns: an expansion, a refusal, or an
//!   expansion with a warning.
//! - The mode markers ([`Expr`], [`Item`], [`Items`], [`Stmt`], [`Ty`], [`Pat`])
//!   name the grammar the expansion is parsed with, and the position a call to
//!   the macro may occupy.
//! - [`TokenStream`] is the token sequence a macro reads and builds.
//!
//! The compiler's operations on tokens and spans are declared in
//! `supermacro::raw`, which a macro declaration sees without an import through
//! `supermacro::prelude`; the types here are the values those operations act on.
//!
//! A macro body is compiled together with the code it calls, so these constructors
//! and accessors are ordinary functions: a body builds `ok(Expansion::of(tokens))`
//! and the compiler compiles the helpers into the definition's unit. The handles
//! stay private, and every word is checked at the boundary (`E2328`).

module supermacro;

public use supermacro::attr::Attribute;
public use supermacro::attr::AttributeInput;
public use supermacro::attr::AttributeList;
public use supermacro::attr::DeriveInput;
public use supermacro::attr::MemberRef;
public use supermacro::config::Config;
public use supermacro::constant::Const;
public use supermacro::cursor::Cursor;
public use supermacro::decl::AttributeBuilder;
public use supermacro::decl::AttributePiece;
public use supermacro::decl::AttributeView;
public use supermacro::decl::Field;
public use supermacro::decl::FieldBuilder;
public use supermacro::decl::GenericParam;
public use supermacro::decl::ItemPiece;
public use supermacro::decl::Param;
public use supermacro::decl::ParamBuilder;
public use supermacro::decl::Piece;
public use supermacro::decl::Variant;
public use supermacro::decl::VariantBuilder;
public use supermacro::decl::WhereClause;
public use supermacro::decl::BuildError;
public use supermacro::decl::BuilderCore;
public use supermacro::decl::ConstBuilder;
public use supermacro::decl::DeclList;
public use supermacro::decl::EnumBuilder;
public use supermacro::decl::FuncBuilder;
public use supermacro::decl::ImplBuilder;
public use supermacro::decl::StaticBuilder;
public use supermacro::decl::StructBuilder;
public use supermacro::decl::TraitBuilder;
public use supermacro::decl::TypeAliasBuilder;
public use supermacro::decl::UnionBuilder;
public use supermacro::decl::UseBuilder;
public use supermacro::decl::Visibility;
public use supermacro::decl::items;
public use supermacro::decl::BlockView;
public use supermacro::decl::ConstView;
public use supermacro::decl::Decl;
public use supermacro::decl::EnumView;
public use supermacro::decl::ExprView;
public use supermacro::decl::FieldView;
public use supermacro::decl::FuncView;
public use supermacro::decl::GenericParamView;
public use supermacro::decl::ImplView;
public use supermacro::decl::ParamView;
public use supermacro::decl::PathView;
public use supermacro::decl::PatternView;
public use supermacro::decl::StaticView;
public use supermacro::decl::StmtView;
public use supermacro::decl::StructView;
public use supermacro::decl::TraitView;
public use supermacro::decl::TyView;
public use supermacro::decl::TypeAliasView;
public use supermacro::decl::UnionView;
public use supermacro::decl::UnknownDecl;
public use supermacro::decl::UseView;
public use supermacro::decl::VariantView;
public use supermacro::decl::ViewError;
public use supermacro::decl::WhereClauseView;
public use supermacro::decl::decl_of;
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
public use supermacro::expansion::expr;
public use supermacro::expansion::item;
public use supermacro::expansion::pat;
public use supermacro::expansion::stmt;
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
public use supermacro::ident::Ident;
public use supermacro::ident::call_ident;
public use supermacro::ident::def_ident;
public use supermacro::ident::fresh_ident;
public use supermacro::ident::ident_with;
public use supermacro::input::MacroInput;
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
public use supermacro::streams::StreamList;
public use supermacro::outcome::partial;
public use supermacro::outcome::partial_with;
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

//! The AST walk that records the tree's nodes.
//!
//! One pass over the parsed fragment produces a flat list of nodes with their
//! token ranges; the tree builder then orders them and assigns parents by
//! containment. The walk is driven by the AST, not by the tokens, so every node
//! the language can write has a place in the tree.
//!
//! Ranges come from token indices in the fragment's own vector. The parser that
//! produced the AST was run over tokens whose spans are one byte each, so a
//! node's span is exactly its token range; a declaration's prefix is recovered
//! from the token kinds because the parser's item span starts after it.

use seal_ast::{
    Ast, Attribute, BlockId, BoundId, FieldDeclId, ForSource, GenericArgs, GenericParamId,
    GenericParams, ItemId, ItemKind, ParamId, StmtId, StmtKind, TraitPath, VariantDeclId,
    VariantFieldList, WhereClause,
};
use seal_lexer::Token;
use seal_parser::FragmentRoot;
use seal_symbol::{Interner, Symbol};

use crate::kind::NodeKind;

mod expr;
mod pattern;
mod ty;

/// One node before it is placed in the tree.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RawNode {
    /// What the node is.
    pub(crate) kind: NodeKind,
    /// The finer form of an expression, type, or pattern.
    pub(crate) detail: Option<Symbol>,
    /// The token range the node covers.
    pub(crate) range: seal_ast::TokenRange,
    /// The token holding the declaration's or member's name.
    pub(crate) name: Option<seal_ast::TokenRange>,
    /// The written visibility, when the source wrote one.
    pub(crate) visibility: Option<u8>,
    /// The payload shape of a variant: `0` unit, `1` tuple, `2` named.
    pub(crate) shape: Option<u8>,
    /// The token range of an attribute's argument list.
    pub(crate) arguments: Option<seal_ast::TokenRange>,
}

/// Walks a fragment and returns its nodes in discovery order.
pub(crate) fn collect(
    root: &FragmentRoot,
    ast: &Ast,
    tokens: &[Token],
    interner: &Interner,
) -> (Vec<RawNode>, seal_ast::Extents) {
    let mut collector = Collector {
        ast,
        tokens,
        interner,
        nodes: Vec::new(),
        extents: seal_ast::Extents::new(),
    };
    collector.walk_root(root);
    (collector.nodes, collector.extents)
}

struct Collector<'a> {
    ast: &'a Ast,
    tokens: &'a [Token],
    interner: &'a Interner,
    nodes: Vec<RawNode>,
    extents: seal_ast::Extents,
}

impl Collector<'_> {
    fn walk_root(&mut self, root: &FragmentRoot) {
        match root {
            FragmentRoot::Expr(id) => self.walk_expr(*id),
            FragmentRoot::Type(id) => self.walk_type(*id),
            FragmentRoot::Pattern(id) => self.walk_pattern(*id),
            FragmentRoot::Block(id) => self.walk_block(*id),
            FragmentRoot::Item(id) => self.walk_item(*id),
            FragmentRoot::Stmt(id) => self.walk_stmt(*id),
            FragmentRoot::Field(id) => self.walk_field(*id),
            FragmentRoot::TupleField(id) => self.walk_tuple_field(*id),
            FragmentRoot::Variant(id) => self.walk_variant(*id),
            FragmentRoot::Param(id) => self.walk_param(*id),
            FragmentRoot::GenericParam(id) => self.walk_generic_param(*id),
            FragmentRoot::WhereClause(clause) => self.walk_where_clause(clause),
            FragmentRoot::Items(items) => {
                for item in items {
                    self.walk_item(*item);
                }
            }
            FragmentRoot::Stmts(stmts) => {
                for stmt in stmts {
                    self.walk_stmt(*stmt);
                }
            }
            FragmentRoot::Attr(attribute) => self.walk_attribute(attribute, 0),
            FragmentRoot::Path(path) => {
                self.push(None, NodeKind::Path, None, path.span, false);
                self.push(None, NodeKind::Path, None, path.root_span, false);
                self.annotate(Some(path.root_span), None, None, None);
                if let Some(args) = &path.args {
                    self.walk_generic_args(args);
                }
                for segment in &path.segments {
                    self.push(None, NodeKind::Path, None, segment.name_span, false);
                    self.annotate(Some(segment.name_span), None, None, None);
                    if let Some(args) = &segment.args {
                        self.walk_generic_args(args);
                    }
                }
            }
            // A name, literal, visibility, or token tree has no arena node and
            // therefore no children.
            FragmentRoot::Ident(_)
            | FragmentRoot::Literal(_)
            | FragmentRoot::Vis(_)
            | FragmentRoot::Tt(_) => {}
        }
    }

    fn push(
        &mut self,
        key: Option<seal_ast::ExtentKey>,
        kind: NodeKind,
        detail: Option<Symbol>,
        span: seal_span::Span,
        prefix: bool,
    ) {
        let mut lo = span.lo().to_u32();
        let hi = span.hi().to_u32().min(self.tokens.len() as u32);
        if prefix {
            lo = prefix_start(self.tokens, lo);
        }
        if hi <= lo {
            return;
        }
        let range = seal_ast::TokenRange::new(lo, hi);
        if let Some(key) = key {
            self.extents.insert(key, range);
        }
        self.nodes.push(RawNode {
            kind,
            detail,
            range,
            name: None,
            visibility: None,
            shape: None,
            arguments: None,
        });
    }

    /// Returns the token range of an embedded span, when it covers tokens.
    fn range_of(&self, span: seal_span::Span) -> Option<seal_ast::TokenRange> {
        let lo = span.lo().to_u32();
        let hi = span.hi().to_u32().min(self.tokens.len() as u32);
        (hi > lo).then(|| seal_ast::TokenRange::new(lo, hi))
    }

    /// Records the name, visibility, shape, and arguments of the last node.
    fn annotate(
        &mut self,
        name: Option<seal_span::Span>,
        visibility: Option<u8>,
        shape: Option<u8>,
        arguments: Option<seal_span::Span>,
    ) {
        let name = name.and_then(|span| self.range_of(span));
        let arguments = arguments.and_then(|span| self.range_of(span));
        let Some(node) = self.nodes.last_mut() else {
            return;
        };
        node.name = name;
        node.visibility = visibility;
        node.shape = shape;
        node.arguments = arguments;
    }

    fn detail(&self, text: &'static str) -> Option<Symbol> {
        Some(self.interner.intern(text))
    }

    fn walk_attribute(&mut self, attribute: &Attribute, _depth: u32) {
        self.push(None, NodeKind::Attribute, None, attribute.span, false);
        let args = attribute.args.as_ref().map(|args| args.span);
        self.annotate(Some(attribute.name_span), None, None, args);
    }

    fn walk_item(&mut self, id: ItemId) {
        let item = self.ast.item(id);
        let kind = item_kind(&item.kind);
        self.push(
            Some(seal_ast::ExtentKey::Item(id)),
            kind,
            None,
            item.span,
            true,
        );
        self.annotate(
            item_name(&item.kind),
            visibility_code(item.modifiers),
            None,
            None,
        );
        for attribute in &item.attributes {
            self.walk_attribute(attribute, 0);
        }
        match &item.kind {
            ItemKind::Func(declaration) => {
                self.walk_generics(id, &declaration.generics);
                for param in &declaration.params {
                    self.walk_param(*param);
                }
                if let Some(ret) = declaration.ret {
                    self.walk_type(ret);
                }
                self.walk_where(id, &declaration.where_clause);
                if let Some(body) = declaration.body {
                    self.walk_block(body);
                }
            }
            ItemKind::Struct(declaration) => {
                self.walk_generics(id, &declaration.generics);
                self.walk_where(id, &declaration.where_clause);
                for field in &declaration.fields {
                    self.walk_field(*field);
                }
            }
            ItemKind::Union(declaration) => {
                self.walk_generics(id, &declaration.generics);
                self.walk_where(id, &declaration.where_clause);
                for field in &declaration.fields {
                    self.walk_field(*field);
                }
            }
            ItemKind::Enum(declaration) => {
                self.walk_generics(id, &declaration.generics);
                self.walk_where(id, &declaration.where_clause);
                for variant in &declaration.variants {
                    self.walk_variant(*variant);
                }
            }
            ItemKind::Impl(declaration) => {
                self.walk_generics(id, &declaration.generics);
                if let Some(trait_ref) = &declaration.trait_ref {
                    self.push(
                        Some(seal_ast::ExtentKey::TraitRef(id)),
                        NodeKind::TraitRef,
                        None,
                        trait_ref.span,
                        false,
                    );
                }
                self.walk_type(declaration.self_ty);
                self.walk_where(id, &declaration.where_clause);
                for function in &declaration.functions {
                    self.walk_item(*function);
                }
                for assoc in &declaration.assoc_types {
                    self.walk_item(*assoc);
                }
                for assoc in &declaration.assoc_consts {
                    self.walk_item(*assoc);
                }
            }
            ItemKind::Trait(declaration) => {
                self.walk_generics(id, &declaration.generics);
                for supertrait in &declaration.supertraits {
                    self.walk_trait_path(supertrait);
                }
                self.walk_where(id, &declaration.where_clause);
                for method in &declaration.methods {
                    self.walk_item(*method);
                }
                for assoc in &declaration.assoc_types {
                    self.walk_item(*assoc);
                }
                for assoc in &declaration.assoc_consts {
                    self.walk_item(*assoc);
                }
            }
            ItemKind::TraitMethod(declaration) => {
                self.walk_generics(id, &declaration.generics);
                for param in &declaration.params {
                    self.walk_param(*param);
                }
                if let Some(ret) = declaration.ret {
                    self.walk_type(ret);
                }
                self.walk_where(id, &declaration.where_clause);
                if let Some(body) = declaration.body {
                    self.walk_block(body);
                }
            }
            ItemKind::AssocTypeDecl(declaration) => {
                self.walk_generics(id, &declaration.generics);
                for bound in &declaration.bounds {
                    self.walk_bound(*bound);
                }
                if let Some(default) = declaration.default {
                    self.walk_type(default);
                }
            }
            ItemKind::AssocConst(declaration) => {
                self.walk_type(declaration.ty);
                if let Some(value) = declaration.value {
                    self.walk_expr(value);
                }
            }
            ItemKind::TypeAlias(declaration) => {
                self.walk_generics(id, &declaration.generics);
                self.walk_where(id, &declaration.where_clause);
                self.walk_type(declaration.ty);
            }
            ItemKind::Const(declaration) => {
                self.walk_type(declaration.ty);
                self.walk_expr(declaration.init);
            }
            ItemKind::Static(declaration) => {
                self.walk_type(declaration.ty);
                self.walk_expr(declaration.init);
            }
            ItemKind::ExternBlock(declaration) => {
                for item in &declaration.items {
                    self.walk_item(*item);
                }
            }
            ItemKind::ExternFunc(declaration) => {
                for param in &declaration.params {
                    self.walk_param(*param);
                }
                if let Some(ret) = declaration.ret {
                    self.walk_type(ret);
                }
            }
            ItemKind::ExternStatic(declaration) => {
                self.walk_type(declaration.ty);
            }
            ItemKind::Module(_)
            | ItemKind::Use(_)
            | ItemKind::OpaqueType(_)
            | ItemKind::Macro(_)
            | ItemKind::MacroCall(_)
            | ItemKind::Error => {}
        }
    }

    fn walk_generics(&mut self, owner: ItemId, generics: &GenericParams) {
        if generics.is_empty() {
            return;
        }
        self.push(
            Some(seal_ast::ExtentKey::Generics(owner)),
            NodeKind::Generics,
            None,
            generics.span,
            false,
        );
        for region in &generics.regions {
            self.push(None, NodeKind::GenericParam, None, region.span, false);
            self.annotate(Some(region.name_span), None, None, None);
        }
        for param in &generics.params {
            self.walk_generic_param(*param);
        }
    }

    fn walk_generic_param(&mut self, id: GenericParamId) {
        let param = self.ast.generic_param(id);
        self.push(
            Some(seal_ast::ExtentKey::GenericParam(id)),
            NodeKind::GenericParam,
            None,
            param.span,
            false,
        );
        self.annotate(Some(param.name_span), None, None, None);
        match &param.kind {
            seal_ast::GenericParamKind::Type { bounds, default } => {
                for bound in bounds {
                    self.walk_bound(*bound);
                }
                if let Some(default) = *default {
                    self.walk_type(default);
                }
            }
            seal_ast::GenericParamKind::Const { ty, default } => {
                self.walk_type(*ty);
                if let Some(default) = *default {
                    self.walk_expr(default);
                }
            }
        }
    }

    fn walk_where(&mut self, owner: ItemId, clause: &WhereClause) {
        if clause.is_empty() {
            return;
        }
        self.push(
            Some(seal_ast::ExtentKey::WhereClause(owner)),
            NodeKind::WhereClause,
            None,
            clause.span,
            false,
        );
        self.walk_where_predicates(clause);
    }

    /// Walks a `where` clause that is the root of its own fragment.
    fn walk_where_clause(&mut self, clause: &WhereClause) {
        self.push(None, NodeKind::WhereClause, None, clause.span, false);
        self.walk_where_predicates(clause);
    }

    fn walk_where_predicates(&mut self, clause: &WhereClause) {
        for predicate in &clause.predicates {
            self.walk_type(predicate.ty);
            for bound in &predicate.bounds {
                self.walk_bound(*bound);
            }
        }
    }

    fn walk_bound(&mut self, id: BoundId) {
        if let seal_ast::BoundKind::Trait(trait_ref) = &self.ast.bound(id).kind {
            self.walk_trait_path(trait_ref);
        }
    }

    fn walk_trait_path(&mut self, path: &TraitPath) {
        self.push(None, NodeKind::TraitRef, None, path.span, false);
        if let Some(args) = &path.args {
            self.walk_generic_args(args);
        }
    }

    // A region argument has no arena node: its tokens lie inside the name, the
    // type, or the path that wrote the argument list, and that node already
    // covers them.
    fn walk_generic_args(&mut self, args: &GenericArgs) {
        for arg in &args.args {
            match arg {
                seal_ast::GenericArg::Type(ty) => self.walk_type(*ty),
                seal_ast::GenericArg::Const(expr) => self.walk_expr(*expr),
            }
        }
        for binding in &args.bindings {
            self.walk_type(binding.ty);
        }
    }

    fn walk_param(&mut self, id: ParamId) {
        let param = self.ast.param(id);
        self.push(
            Some(seal_ast::ExtentKey::Param(id)),
            NodeKind::Param,
            None,
            param.span,
            false,
        );
        self.walk_pattern(param.pattern);
        self.walk_type(param.ty);
    }

    fn walk_field(&mut self, id: FieldDeclId) {
        let field = self.ast.field(id);
        self.push(
            Some(seal_ast::ExtentKey::Field(id)),
            NodeKind::Field,
            None,
            field.span,
            true,
        );
        self.annotate(
            Some(field.name_span),
            Some(match field.visibility {
                seal_ast::Visibility::Private => 0,
                seal_ast::Visibility::Internal => 1,
                seal_ast::Visibility::Public => 2,
            }),
            None,
            None,
        );
        for attribute in &field.attributes {
            self.walk_attribute(attribute, 0);
        }
        self.walk_type(field.ty);
    }

    fn walk_tuple_field(&mut self, id: seal_ast::TupleFieldDeclId) {
        let field = self.ast.tuple_field(id);
        self.push(
            Some(seal_ast::ExtentKey::TupleField(id)),
            NodeKind::TupleField,
            None,
            field.span,
            false,
        );
        self.walk_type(field.ty);
    }

    fn walk_variant(&mut self, id: VariantDeclId) {
        let variant = self.ast.variant(id);
        self.push(
            Some(seal_ast::ExtentKey::Variant(id)),
            NodeKind::Variant,
            None,
            variant.span,
            true,
        );
        let shape = match &variant.fields {
            VariantFieldList::Unit => 0,
            VariantFieldList::Tuple(_) => 1,
            VariantFieldList::Named(_) => 2,
        };
        self.annotate(Some(variant.name_span), None, Some(shape), None);
        for attribute in &variant.attributes {
            self.walk_attribute(attribute, 0);
        }
        match &variant.fields {
            VariantFieldList::Unit => {}
            VariantFieldList::Tuple(fields) => {
                for field in fields {
                    self.walk_tuple_field(*field);
                }
            }
            VariantFieldList::Named(fields) => {
                for field in fields {
                    self.walk_field(*field);
                }
            }
        }
    }

    fn walk_block(&mut self, id: BlockId) {
        let block = self.ast.block(id);
        self.push(
            Some(seal_ast::ExtentKey::Block(id)),
            NodeKind::Block,
            None,
            block.span,
            false,
        );
        for stmt in &block.statements {
            self.walk_stmt(*stmt);
        }
        if let Some(tail) = block.tail {
            self.walk_expr(tail);
        }
    }

    fn walk_stmt(&mut self, id: StmtId) {
        let stmt = self.ast.stmt(id);
        self.push(
            Some(seal_ast::ExtentKey::Stmt(id)),
            NodeKind::Stmt,
            None,
            stmt.span,
            false,
        );
        match &stmt.kind {
            StmtKind::Let(binding) => {
                self.walk_pattern(binding.pattern);
                if let Some(ty) = binding.ty {
                    self.walk_type(ty);
                }
                if let Some(init) = binding.init {
                    self.walk_expr(init);
                }
                if let Some(else_block) = binding.else_block {
                    self.walk_block(else_block);
                }
            }
            StmtKind::Const(declaration) => {
                self.walk_type(declaration.ty);
                self.walk_expr(declaration.init);
            }
            StmtKind::Static(declaration) => {
                self.walk_type(declaration.ty);
                self.walk_expr(declaration.init);
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.walk_expr(*value);
                }
            }
            StmtKind::While { condition, body } => {
                self.walk_expr(*condition);
                self.walk_block(*body);
            }
            StmtKind::WhileLet {
                pattern,
                scrutinee,
                body,
            } => {
                self.walk_pattern(*pattern);
                self.walk_expr(*scrutinee);
                self.walk_block(*body);
            }
            StmtKind::For {
                pattern,
                source,
                body,
            } => {
                self.walk_pattern(*pattern);
                match source {
                    ForSource::Range { start, end, .. } => {
                        self.walk_expr(*start);
                        self.walk_expr(*end);
                    }
                    ForSource::Expr(expr) => self.walk_expr(*expr),
                }
                self.walk_block(*body);
            }
            StmtKind::Expr(expr) => self.walk_expr(*expr),
            StmtKind::Break | StmtKind::Continue | StmtKind::Error => {}
        }
    }
}

fn item_name(kind: &ItemKind) -> Option<seal_span::Span> {
    match kind {
        ItemKind::Func(declaration) => Some(declaration.name_span),
        ItemKind::Const(declaration) => Some(declaration.name_span),
        ItemKind::Static(declaration) => Some(declaration.name_span),
        ItemKind::Struct(declaration) => Some(declaration.name_span),
        ItemKind::Union(declaration) => Some(declaration.name_span),
        ItemKind::OpaqueType(declaration) => Some(declaration.name_span),
        ItemKind::TypeAlias(declaration) => Some(declaration.name_span),
        ItemKind::Enum(declaration) => Some(declaration.name_span),
        ItemKind::Trait(declaration) => Some(declaration.name_span),
        ItemKind::TraitMethod(declaration) => Some(declaration.name_span),
        ItemKind::AssocTypeDecl(declaration) => Some(declaration.name_span),
        ItemKind::AssocConst(declaration) => Some(declaration.name_span),
        ItemKind::ExternFunc(declaration) => Some(declaration.name_span),
        ItemKind::ExternStatic(declaration) => Some(declaration.name_span),
        ItemKind::Macro(declaration) => Some(declaration.name_span),
        ItemKind::Module(_)
        | ItemKind::Use(_)
        | ItemKind::Impl(_)
        | ItemKind::ExternBlock(_)
        | ItemKind::MacroCall(_)
        | ItemKind::Error => None,
    }
}

fn visibility_code(modifiers: seal_ast::Modifiers) -> Option<u8> {
    if !modifiers.has_visibility {
        return None;
    }
    Some(match modifiers.visibility {
        seal_ast::Visibility::Private => 0,
        seal_ast::Visibility::Internal => 1,
        seal_ast::Visibility::Public => 2,
    })
}

fn item_kind(kind: &ItemKind) -> NodeKind {
    match kind {
        ItemKind::Module(_) => NodeKind::Module,
        ItemKind::Use(_) => NodeKind::Use,
        ItemKind::Func(_) => NodeKind::Func,
        ItemKind::Const(_) => NodeKind::Const,
        ItemKind::Static(_) => NodeKind::Static,
        ItemKind::Struct(_) => NodeKind::Struct,
        ItemKind::Union(_) => NodeKind::Union,
        ItemKind::OpaqueType(_) => NodeKind::OpaqueType,
        ItemKind::TypeAlias(_) => NodeKind::TypeAlias,
        ItemKind::Enum(_) => NodeKind::Enum,
        ItemKind::Impl(_) => NodeKind::Impl,
        ItemKind::Trait(_) => NodeKind::Trait,
        ItemKind::TraitMethod(_) => NodeKind::TraitMethod,
        ItemKind::AssocTypeDecl(_) => NodeKind::AssocType,
        ItemKind::AssocConst(_) => NodeKind::AssocConst,
        ItemKind::ExternBlock(_) => NodeKind::ExternBlock,
        ItemKind::ExternFunc(_) => NodeKind::ExternFunc,
        ItemKind::ExternStatic(_) => NodeKind::ExternStatic,
        ItemKind::Macro(_) => NodeKind::MacroDef,
        ItemKind::MacroCall(_) => NodeKind::MacroCall,
        ItemKind::Error => NodeKind::Error,
    }
}

/// Returns the first token of a declaration prefix that ends at `start`.
///
/// The parser's item span starts after the visibility, `cfg`, and attribute
/// prefix, so the tree recovers the written prefix from the token kinds. Going
/// backwards, a closing delimiter belongs to an attribute argument list and is
/// matched with its opener; a `}` or a top-level `,`/`;` ends the previous
/// construct and therefore the scan. A top-level opening delimiter is the
/// enclosing block or parameter list, so the scan stops after it.
fn prefix_start(tokens: &[Token], start: u32) -> u32 {
    let mut index = start as usize;
    let mut stack: Vec<seal_lexer::TokenKind> = Vec::new();
    while index > 0 {
        let kind = &tokens[index - 1].kind;
        if matches!(kind, seal_lexer::TokenKind::RBrace) && stack.is_empty() {
            break;
        }
        if matches!(
            kind,
            seal_lexer::TokenKind::RParen
                | seal_lexer::TokenKind::RBracket
                | seal_lexer::TokenKind::RBrace
        ) {
            stack.push(*kind);
            index -= 1;
            continue;
        }
        if matches!(
            kind,
            seal_lexer::TokenKind::LParen
                | seal_lexer::TokenKind::LBracket
                | seal_lexer::TokenKind::LBrace
        ) {
            if stack.pop().is_none() {
                break;
            }
            index -= 1;
            continue;
        }
        if stack.is_empty()
            && matches!(
                kind,
                seal_lexer::TokenKind::Comma | seal_lexer::TokenKind::Semicolon
            )
        {
            break;
        }
        index -= 1;
    }
    index as u32
}

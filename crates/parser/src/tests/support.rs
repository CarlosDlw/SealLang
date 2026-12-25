//! Fixtures and structural checks for parser tests.

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};

use seal_ast::{
    Ast, Attribute, AttributeArg, AttributeValueKind, Block, BlockId, BoundId, BoundKind,
    CfgExprId, CfgExprKind, Expr, ExprId, ExprKind, FieldDeclId, FieldInit, FnDecl, GenericArgs,
    GenericParamId, GenericParams, ItemId, ItemKind, Modifiers, ParamId, PathFragment, PatternId,
    PatternKind, StmtId, StmtKind, TupleFieldDeclId, TypeId, TypeKind, UsePath, UseSegment,
    VariantDeclId, VariantFieldList, VariantPatternFields, WhereClause,
};
use seal_diagnostics::{DiagCtxt, Diagnostic, Emitter};
use seal_span::{FileName, SourceFile, SourceMap, Span};
use seal_symbol::{Interner, Symbol};

use crate::{Fragment, FragmentRoot};

#[derive(Clone, Default)]
struct Recording(Arc<Mutex<Vec<Diagnostic>>>);

impl Emitter for Recording {
    fn emit(&mut self, diagnostic: &Diagnostic, _source_map: &SourceMap) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(diagnostic.clone());
        Ok(())
    }
}

impl Recording {
    fn diagnostics(&self) -> Vec<Diagnostic> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

pub(crate) struct Fixture {
    #[allow(dead_code)]
    pub(crate) map: Arc<SourceMap>,
    pub(crate) dcx: DiagCtxt,
    pub(crate) interner: Interner,
    pub(crate) file: Arc<SourceFile>,
    recording: Recording,
}

impl Fixture {
    pub(crate) fn new(source: &str) -> Self {
        let map = Arc::new(SourceMap::new());
        let id = map
            .add_file(FileName::virtual_name("test.sl"), source.to_owned())
            .expect("test source registers");
        let file = map.file(id).expect("registered file exists");
        let recording = Recording::default();
        let dcx = DiagCtxt::new(Box::new(recording.clone()), Arc::clone(&map));
        Self {
            map,
            dcx,
            interner: Interner::new(),
            file,
            recording,
        }
    }

    pub(crate) fn parse(&self) -> Ast {
        let lexed = seal_lexer::lex(&self.file, &self.dcx, &self.interner);
        crate::parse(&lexed, &self.dcx, &self.interner)
    }

    /// Returns the significant tokens of the fixture source.
    pub(crate) fn tokens(&self) -> Vec<seal_lexer::Token> {
        let lexed = seal_lexer::lex(&self.file, &self.dcx, &self.interner);
        significant(lexed.tokens)
    }

    /// Lexes another file into the same source map.
    ///
    /// The second file gets its own position range, which is what a fragment
    /// assembled from a template and a call site looks like.
    pub(crate) fn tokens_of(&self, text: &str) -> Vec<seal_lexer::Token> {
        let name = FileName::virtual_name(format!("extra-{text:?}"));
        let id = self
            .map
            .add_file_distinct(name, text.to_owned())
            .expect("extra file registers");
        let file = self.map.file(id).expect("extra file exists");
        let lexed = seal_lexer::lex(&file, &self.dcx, &self.interner);
        significant(lexed.tokens)
    }

    pub(crate) fn diagnostics(&self) -> Vec<Diagnostic> {
        self.recording.diagnostics()
    }

    pub(crate) fn codes(&self) -> Vec<String> {
        self.diagnostics()
            .iter()
            .map(|diagnostic| {
                diagnostic
                    .code()
                    .map_or_else(|| "<none>".to_owned(), |code| code.as_str().to_owned())
            })
            .collect()
    }

    pub(crate) fn assert_clean(&self) {
        let diagnostics = self.diagnostics();
        assert!(
            diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.code(), diagnostic.message()))
                .collect::<Vec<_>>()
        );
    }

    pub(crate) fn expect(&self, code: &str, message_fragment: &str) {
        let diagnostics = self.diagnostics();
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code().map(|code| code.as_str()) == Some(code)
                    && diagnostic.message().contains(message_fragment)
            }),
            "expected {code} containing {message_fragment:?}, got {:?}",
            diagnostics
                .iter()
                .map(|diagnostic| (diagnostic.code(), diagnostic.message()))
                .collect::<Vec<_>>()
        );
    }

    pub(crate) fn symbol(&self, symbol: Symbol) -> String {
        self.interner.resolve(symbol).to_owned()
    }

    pub(crate) fn text(&self, span: Span) -> &str {
        self.file.snippet(span).expect("span covers this file")
    }
}

/// Drops the trailing `Eof` from a token stream.
fn significant(tokens: Vec<seal_lexer::Token>) -> Vec<seal_lexer::Token> {
    tokens
        .into_iter()
        .filter(|token| token.kind != seal_lexer::TokenKind::Eof)
        .collect()
}

/// Checks that a fragment's arena nodes are exactly the ones its root reaches.
///
/// File-span cohesion is deliberately not part of this walk: a fragment's
/// nodes can carry spans from a macro template and from a call site, so no
/// single file contains all of them (M20). Whole-file parses keep checking
/// cohesion through [`assert_invariants`].
pub(crate) fn assert_fragment_invariants(fragment: &Fragment) {
    let mut reachability = Reachability::new(&fragment.ast, None);
    reachability.walk_fragment(&fragment.root);
    reachability.finish();
}

pub(crate) fn sole_function(ast: &Ast) -> &FnDecl {
    assert_eq!(
        ast.program().len(),
        1,
        "expected exactly one item, got {:?}",
        ast.program().items()
    );
    function(ast, 0)
}

pub(crate) fn function(ast: &Ast, index: usize) -> &FnDecl {
    let id = ast.program().items()[index];
    match &ast.item(id).kind {
        ItemKind::Func(declaration) => declaration,
        other => panic!("item {index} is not a function: {other:?}"),
    }
}

pub(crate) fn body<'a>(ast: &'a Ast, declaration: &FnDecl) -> &'a Block {
    ast.block(
        declaration
            .body
            .expect("the declaration under test has a body"),
    )
}

pub(crate) fn tail<'a>(ast: &'a Ast, declaration: &FnDecl) -> &'a Expr {
    let block = body(ast, declaration);
    ast.expr(block.tail.expect("block has a tail expression"))
}

pub(crate) fn parse_clean(source: &str) -> (Fixture, Ast) {
    let fixture = Fixture::new(source);
    let ast = fixture.parse();
    fixture.assert_clean();
    (fixture, ast)
}

/// Verifies that every ID reference resolves, every node span is inside the
/// file, and every arena node is reachable from the program.
pub(crate) fn assert_invariants(fixture: &Fixture, ast: &Ast) {
    let mut reachability = Reachability::new(ast, Some(fixture));
    reachability.walk_program();
    reachability.finish();
}

/// Walks the tree once, recording every node it sees.
struct Reachability<'a> {
    ast: &'a Ast,
    /// The file every span must stay inside.
    ///
    /// A fragment has no single source file: its nodes may come from the macro
    /// template and from the call site, so file-span cohesion is checked for
    /// source files only and a fragment walk passes `None` here.
    source: Option<&'a Fixture>,
    exprs: BTreeSet<ExprId>,
    stmts: BTreeSet<StmtId>,
    blocks: BTreeSet<BlockId>,
    generic_params: BTreeSet<GenericParamId>,
    bounds: BTreeSet<BoundId>,
    cfg_exprs: BTreeSet<CfgExprId>,
    fields: BTreeSet<FieldDeclId>,
    tuple_fields: BTreeSet<TupleFieldDeclId>,
    variants: BTreeSet<VariantDeclId>,
    types: BTreeSet<TypeId>,
    patterns: BTreeSet<PatternId>,
    params: BTreeSet<ParamId>,
    items: BTreeSet<ItemId>,
}

impl<'a> Reachability<'a> {
    fn new(ast: &'a Ast, source: Option<&'a Fixture>) -> Self {
        Self {
            ast,
            source,
            exprs: BTreeSet::new(),
            stmts: BTreeSet::new(),
            blocks: BTreeSet::new(),
            generic_params: BTreeSet::new(),
            bounds: BTreeSet::new(),
            cfg_exprs: BTreeSet::new(),
            fields: BTreeSet::new(),
            tuple_fields: BTreeSet::new(),
            variants: BTreeSet::new(),
            types: BTreeSet::new(),
            patterns: BTreeSet::new(),
            params: BTreeSet::new(),
            items: BTreeSet::new(),
        }
    }

    fn walk_program(&mut self) {
        for item_id in self.ast.program().items() {
            self.check_item(*item_id);
        }
    }

    /// Walks a fragment from its root.
    ///
    /// The walk starts at the construct the fragment produced, not at a
    /// program, so a fragment holding a single expression still checks that
    /// expression and every node below it. Owned roots (`Ident`, `Literal`,
    /// `Vis`, `Tt`) hold no arena handles and therefore walk nothing.
    fn walk_fragment(&mut self, root: &FragmentRoot) {
        match root {
            FragmentRoot::Expr(id) => self.check_expr(*id),
            FragmentRoot::Type(id) => self.check_type(*id),
            FragmentRoot::Pattern(id) => self.check_pattern(*id),
            FragmentRoot::Block(id) => self.check_block(*id),
            FragmentRoot::Item(id) => self.check_item(*id),
            FragmentRoot::Stmt(id) => self.check_stmt(*id),
            FragmentRoot::Field(id) => self.check_field(*id),
            FragmentRoot::TupleField(id) => self.check_tuple_field(*id),
            FragmentRoot::Variant(id) => self.check_variant(*id),
            FragmentRoot::Param(id) => self.check_param(*id),
            FragmentRoot::GenericParam(id) => self.check_generic_param(*id),
            FragmentRoot::WhereClause(clause) => self.check_where_clause(clause),
            FragmentRoot::Items(items) => {
                for id in items {
                    self.check_item(*id);
                }
            }
            FragmentRoot::Stmts(stmts) => {
                for id in stmts {
                    self.check_stmt(*id);
                }
            }
            FragmentRoot::Path(path) => self.check_path_fragment(path),
            FragmentRoot::Attr(attribute) => self.check_attribute(attribute),
            FragmentRoot::Ident(_)
            | FragmentRoot::Literal(_)
            | FragmentRoot::Vis(_)
            | FragmentRoot::Tt(_) => {}
        }
    }

    /// Checks a macro call: the path, the bang, and every token in the argument
    /// tree are source spans; the tree owns its tokens, so nothing else is
    /// reachable from a call.
    fn check_macro_call(&mut self, call: &seal_ast::MacroCall) {
        self.assert_span(call.span);
        self.assert_span(call.bang_span);
        self.assert_span(call.path.span);
        for segment in call.path.iter() {
            self.assert_span(segment.name_span);
        }
        self.check_macro_tree(&call.args);
    }

    /// Checks one rule of a macro definition.
    fn check_macro_rules(&mut self, rules: &[seal_ast::MacroRule]) {
        for rule in rules {
            self.assert_span(rule.span);
            self.check_macro_tree(&rule.matcher);
            for tree in &rule.template {
                self.check_macro_tree(tree);
            }
        }
    }

    /// Checks every span in a token tree.
    fn check_macro_tree(&mut self, tree: &seal_ast::TokenTree) {
        match tree {
            seal_ast::TokenTree::Token(token) => self.assert_span(token.span),
            seal_ast::TokenTree::Group {
                open,
                close,
                tokens,
                ..
            } => {
                self.assert_span(open.span);
                self.assert_span(close.span);
                for token in tokens {
                    self.check_macro_tree(token);
                }
            }
        }
    }

    fn check_path_fragment(&mut self, path: &PathFragment) {
        if path.absolute {
            self.assert_span(path.absolute_span);
        }
        self.assert_span(path.root_span);
        self.assert_span(path.span);
        if let Some(args) = &path.args {
            self.check_generic_args(args);
        }
        let segments = path.segments.clone();
        for segment in &segments {
            self.assert_span(segment.name_span);
            if let Some(args) = &segment.args {
                self.check_generic_args(args);
            }
        }
    }

    fn finish(&mut self) {
        assert_eq!(
            self.items.len(),
            self.ast.item_arena().len(),
            "unreachable item nodes"
        );

        assert_eq!(
            self.exprs.len(),
            self.ast.expr_arena().len(),
            "unreachable expression nodes"
        );
        assert_eq!(
            self.stmts.len(),
            self.ast.stmt_arena().len(),
            "unreachable statement nodes"
        );
        assert_eq!(
            self.blocks.len(),
            self.ast.block_arena().len(),
            "unreachable block nodes"
        );
        assert_eq!(
            self.fields.len(),
            self.ast.field_arena().len(),
            "unreachable field nodes"
        );
        assert_eq!(
            self.tuple_fields.len(),
            self.ast.tuple_field_arena().len(),
            "unreachable tuple field nodes"
        );
        assert_eq!(
            self.variants.len(),
            self.ast.variant_arena().len(),
            "unreachable variant nodes"
        );
        assert_eq!(
            self.types.len(),
            self.ast.type_arena().len(),
            "unreachable type nodes"
        );
        assert_eq!(
            self.patterns.len(),
            self.ast.pattern_arena().len(),
            "unreachable pattern nodes"
        );
        assert_eq!(
            self.params.len(),
            self.ast.param_arena().len(),
            "unreachable parameter nodes"
        );
        assert_eq!(
            self.generic_params.len(),
            self.ast.generic_param_arena().len(),
            "unreachable generic parameter nodes"
        );
        assert_eq!(
            self.bounds.len(),
            self.ast.bound_arena().len(),
            "unreachable bound nodes"
        );
        assert_eq!(
            self.cfg_exprs.len(),
            self.ast.cfg_expr_arena().len(),
            "unreachable cfg expression nodes"
        );
    }

    fn check_item(&mut self, id: ItemId) {
        assert!(self.items.insert(id), "item {id:?} visited twice");
        let item = self.ast.item(id);
        let span = item.span;
        let kind = item.kind.clone();
        let modifiers = item.modifiers;
        let attributes = item.attributes.clone();
        self.assert_span(span);
        self.check_modifiers(modifiers);
        self.check_attributes(&attributes);
        match kind {
            ItemKind::Module(declaration) => {
                self.assert_span(declaration.path_span);
            }
            ItemKind::Use(declaration) => self.check_use_path(&declaration.path),
            ItemKind::Func(declaration) => self.check_function(&declaration),
            ItemKind::Struct(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_generics(&declaration.generics);
                self.check_where(&declaration.where_clause);
                for field in &declaration.fields {
                    self.check_field(*field);
                }
            }
            ItemKind::Union(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_generics(&declaration.generics);
                self.check_where(&declaration.where_clause);
                for field in &declaration.fields {
                    self.check_field(*field);
                }
            }
            ItemKind::Enum(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_generics(&declaration.generics);
                self.check_where(&declaration.where_clause);
                for variant in &declaration.variants {
                    self.check_variant(*variant);
                }
            }
            ItemKind::Impl(declaration) => {
                self.check_generics(&declaration.generics);
                self.check_type(declaration.self_ty);
                if let Some(trait_ref) = &declaration.trait_ref {
                    self.assert_span(trait_ref.name_span);
                    self.assert_span(trait_ref.span);
                    if let Some(args) = &trait_ref.args {
                        self.check_generic_args(args);
                    }
                }
                self.check_where(&declaration.where_clause);
                for function in &declaration.functions {
                    self.check_item(*function);
                }
                for assoc in &declaration.assoc_types {
                    self.check_item(*assoc);
                }
                for assoc in &declaration.assoc_consts {
                    self.check_item(*assoc);
                }
            }
            ItemKind::Trait(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_generics(&declaration.generics);
                self.check_where(&declaration.where_clause);
                for method in &declaration.methods {
                    self.check_item(*method);
                }
                for assoc in &declaration.assoc_types {
                    self.check_item(*assoc);
                }
                for assoc in &declaration.assoc_consts {
                    self.check_item(*assoc);
                }
            }
            ItemKind::AssocConst(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_type(declaration.ty);
                if let Some(value) = declaration.value {
                    self.check_expr(value);
                }
            }
            ItemKind::AssocTypeDecl(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_generics(&declaration.generics);
                for bound in &declaration.bounds {
                    self.check_bound(*bound);
                }
                if let Some(default) = declaration.default {
                    self.check_type(default);
                }
            }
            ItemKind::TraitMethod(declaration) => {
                self.assert_span(declaration.name_span);
                if let Some(cfg) = declaration.cfg {
                    self.check_cfg_expr(cfg);
                }
                self.check_generics(&declaration.generics);
                if let Some(ret) = declaration.ret {
                    self.check_type(ret);
                }
                self.check_where(&declaration.where_clause);
                for param in &declaration.params {
                    self.check_param(*param);
                }
                if let Some(body) = declaration.body {
                    self.check_block(body);
                }
            }
            ItemKind::Const(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_type(declaration.ty);
                self.check_expr(declaration.init);
            }
            ItemKind::Static(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_type(declaration.ty);
                self.check_expr(declaration.init);
            }
            ItemKind::ExternBlock(declaration) => {
                self.assert_span(declaration.abi_span);
                for link in &declaration.links {
                    self.assert_span(link.span);
                }
                for item in &declaration.items {
                    self.check_item(*item);
                }
            }
            ItemKind::ExternFunc(declaration) => {
                self.assert_span(declaration.abi_span);
                self.assert_span(declaration.name_span);
                self.assert_span(declaration.span);
                for param in &declaration.params {
                    self.check_param(*param);
                }
                if let Some(ret) = declaration.ret {
                    self.check_type(ret);
                }
                if let Some(link_name) = &declaration.link_name {
                    self.assert_span(link_name.span);
                }
            }
            ItemKind::ExternStatic(declaration) => {
                self.assert_span(declaration.abi_span);
                self.assert_span(declaration.name_span);
                self.assert_span(declaration.span);
                self.check_type(declaration.ty);
            }
            ItemKind::OpaqueType(declaration) => {
                self.assert_span(declaration.name_span);
            }
            ItemKind::TypeAlias(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_generics(&declaration.generics);
                self.check_where(&declaration.where_clause);
                self.check_type(declaration.ty);
            }
            ItemKind::Macro(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_macro_rules(&declaration.rules);
            }
            ItemKind::MacroCall(call) => self.check_macro_call(&call),
            ItemKind::Error => {}
        }
    }

    fn check_modifiers(&mut self, modifiers: Modifiers) {
        if let Some(cfg) = modifiers.cfg {
            self.check_cfg_expr(cfg);
        }
    }

    fn check_use_path(&mut self, path: &UsePath) {
        self.assert_span(path.root_span);
        self.assert_span(path.span);
        if let Some(span) = path.alias_span {
            self.assert_span(span);
        }
        for segment in &path.segments {
            match segment {
                UseSegment::Name { span, .. } => self.assert_span(*span),
                UseSegment::Glob { span, .. } => self.assert_span(*span),
                UseSegment::Group { items, span } => {
                    self.assert_span(*span);
                    for item in items {
                        self.assert_span(item.name_span);
                        self.assert_span(item.span);
                        if let Some(span) = item.alias_span {
                            self.assert_span(span);
                        }
                    }
                }
            }
        }
    }

    fn check_cfg_expr(&mut self, id: CfgExprId) {
        if !self.cfg_exprs.insert(id) {
            return;
        }
        let (span, kind) = {
            let expr = self.ast.cfg_expr(id);
            (expr.span, expr.kind.clone())
        };
        self.assert_span(span);
        match kind {
            CfgExprKind::Compare { lhs, rhs, .. }
            | CfgExprKind::And { lhs, rhs }
            | CfgExprKind::Or { lhs, rhs } => {
                self.check_cfg_expr(lhs);
                self.check_cfg_expr(rhs);
            }
            CfgExprKind::Not(operand) => self.check_cfg_expr(operand),
            CfgExprKind::Feature(_)
            | CfgExprKind::Env(_)
            | CfgExprKind::Target(_)
            | CfgExprKind::DebugAssertions
            | CfgExprKind::Test
            | CfgExprKind::Bench
            | CfgExprKind::Literal(_)
            | CfgExprKind::Error => {}
        }
    }

    fn check_variant(&mut self, id: VariantDeclId) {
        assert!(self.variants.insert(id), "variant {id:?} visited twice");
        let (span, name_span, fields, cfg, attributes) = {
            let variant = self.ast.variant(id);
            (
                variant.span,
                variant.name_span,
                variant.fields.clone(),
                variant.cfg,
                variant.attributes.clone(),
            )
        };
        self.assert_span(span);
        self.assert_span(name_span);
        self.check_attributes(&attributes);
        if let Some(cfg) = cfg {
            self.check_cfg_expr(cfg);
        }
        match fields {
            VariantFieldList::Unit => {}
            VariantFieldList::Named(field_ids) => {
                for field in field_ids {
                    self.check_field(field);
                }
            }
            VariantFieldList::Tuple(field_ids) => {
                for field in field_ids {
                    self.check_tuple_field(field);
                }
            }
        }
    }

    fn check_tuple_field(&mut self, id: TupleFieldDeclId) {
        assert!(
            self.tuple_fields.insert(id),
            "tuple field {id:?} visited twice"
        );
        let (span, ty) = {
            let field = self.ast.tuple_field(id);
            (field.span, field.ty)
        };
        self.assert_span(span);
        self.check_type(ty);
    }

    fn check_function(&mut self, declaration: &FnDecl) {
        self.assert_span(declaration.name_span);
        self.check_generics(&declaration.generics);
        if let Some(ret) = declaration.ret {
            self.check_type(ret);
        }
        self.check_where(&declaration.where_clause);
        for param_id in &declaration.params {
            self.check_param(*param_id);
        }
        self.check_block(
            declaration
                .body
                .expect("the declaration under test has a body"),
        );
    }

    fn check_generics(&mut self, generics: &GenericParams) {
        self.assert_span(generics.span);
        for id in &generics.params {
            self.check_generic_param(*id);
        }
    }

    fn check_generic_param(&mut self, id: GenericParamId) {
        assert!(
            self.generic_params.insert(id),
            "generic parameter {id:?} visited twice"
        );
        let (name_span, span, kind) = {
            let param = self.ast.generic_param(id);
            (param.name_span, param.span, param.kind.clone())
        };
        self.assert_span(name_span);
        self.assert_span(span);
        match kind {
            seal_ast::GenericParamKind::Type { bounds, default } => {
                for bound in bounds {
                    self.check_bound(bound);
                }
                if let Some(default) = default {
                    self.check_type(default);
                }
            }
            seal_ast::GenericParamKind::Const { ty, default } => {
                self.check_type(ty);
                if let Some(default) = default {
                    self.check_expr(default);
                }
            }
        }
    }

    fn check_where_clause(&mut self, clause: &WhereClause) {
        self.assert_span(clause.span);
        self.check_where(clause);
    }

    fn check_where(&mut self, clause: &WhereClause) {
        for predicate in &clause.predicates {
            self.assert_span(predicate.span);
            self.check_type(predicate.ty);
            for bound in &predicate.bounds {
                self.check_bound(*bound);
            }
        }
    }

    fn check_bound(&mut self, id: BoundId) {
        assert!(self.bounds.insert(id), "bound {id:?} visited twice");
        let (span, kind) = {
            let bound = self.ast.bound(id);
            (bound.span, bound.kind.clone())
        };
        self.assert_span(span);
        if let BoundKind::Trait(trait_ref) = kind {
            self.assert_span(trait_ref.name_span);
            self.assert_span(trait_ref.span);
            if let Some(args) = &trait_ref.args {
                self.check_generic_args(args);
            }
        }
    }

    fn check_generic_args(&mut self, args: &GenericArgs) {
        self.assert_span(args.span);
        for region in &args.regions {
            self.assert_span(region.span);
        }
        for arg in &args.args {
            match arg {
                seal_ast::GenericArg::Type(ty) => self.check_type(*ty),
                seal_ast::GenericArg::Const(expr) => self.check_expr(*expr),
            }
        }
        for binding in &args.bindings {
            self.assert_span(binding.name_span);
            self.assert_span(binding.span);
            self.check_type(binding.ty);
        }
    }

    fn assert_span(&self, span: Span) {
        let Some(source) = self.source else {
            return;
        };
        assert!(
            source.file.contains_span(span),
            "span {span:?} is outside the file"
        );
    }

    fn check_param(&mut self, id: ParamId) {
        assert!(self.params.insert(id), "parameter {id:?} visited twice");
        let (span, pattern, ty) = {
            let param = self.ast.param(id);
            (param.span, param.pattern, param.ty)
        };
        self.assert_span(span);
        self.check_pattern(pattern);
        self.check_type(ty);
    }

    fn check_field(&mut self, id: FieldDeclId) {
        assert!(self.fields.insert(id), "field {id:?} visited twice");
        let (span, name_span, ty, cfg, attributes) = {
            let field = self.ast.field(id);
            (
                field.span,
                field.name_span,
                field.ty,
                field.cfg,
                field.attributes.clone(),
            )
        };
        self.assert_span(span);
        self.assert_span(name_span);
        self.check_attributes(&attributes);
        self.check_type(ty);
        if let Some(cfg) = cfg {
            self.check_cfg_expr(cfg);
        }
    }

    fn check_attributes(&mut self, attributes: &[Attribute]) {
        for attribute in attributes {
            self.check_attribute(attribute);
        }
    }

    fn check_attribute(&mut self, attribute: &Attribute) {
        self.assert_span(attribute.name_span);
        self.assert_span(attribute.span);
        let Some(args) = attribute.args.clone() else {
            return;
        };
        self.assert_span(args.span);
        self.check_attribute_arguments(&args.args);
    }

    fn check_attribute_arguments(&mut self, args: &[AttributeArg]) {
        for argument in args {
            match argument {
                AttributeArg::Positional(value) => self.check_attribute_value(value),
                AttributeArg::Named {
                    name_span, value, ..
                } => {
                    self.assert_span(*name_span);
                    self.check_attribute_value(value);
                }
            }
        }
    }

    fn check_attribute_value(&mut self, value: &seal_ast::AttributeValue) {
        self.assert_span(value.span);
        match &value.kind {
            AttributeValueKind::Path(path) => {
                self.assert_span(path.span);
                for segment in &path.segments {
                    self.assert_span(segment.name_span);
                }
            }
            AttributeValueKind::Cfg(condition) => self.check_cfg_expr(*condition),
            AttributeValueKind::Call(call) => {
                self.assert_span(call.name_span);
                self.assert_span(call.span);
                self.check_attribute_arguments(&call.args);
            }
            AttributeValueKind::Attribute(name) => {
                self.assert_span(name.name_span);
                self.assert_span(name.span);
            }
            AttributeValueKind::Signature(signature) => {
                self.assert_span(signature.span);
                for entry in &signature.entries {
                    self.assert_span(entry.name_span);
                    self.assert_span(entry.kind_span);
                    self.assert_span(entry.span);
                }
            }
            AttributeValueKind::Literal(_) => {}
        }
    }

    fn check_block(&mut self, id: BlockId) {
        if !self.blocks.insert(id) {
            return;
        }
        let (span, statement_count, tail) = {
            let block = self.ast.block(id);
            (block.span, block.statements.len(), block.tail)
        };
        self.assert_span(span);
        for index in 0..statement_count {
            let statement = self.ast.block(id).statements[index];
            self.check_stmt(statement);
        }
        if let Some(tail) = tail {
            self.check_expr(tail);
        }
    }

    fn check_stmt(&mut self, id: StmtId) {
        assert!(self.stmts.insert(id), "statement {id:?} visited twice");
        let (span, kind) = {
            let statement = self.ast.stmt(id);
            (statement.span, statement.kind.clone())
        };
        self.assert_span(span);
        match kind {
            StmtKind::Let(binding) => {
                self.check_pattern(binding.pattern);
                if let Some(ty) = binding.ty {
                    self.check_type(ty);
                }
                if let Some(init) = binding.init {
                    self.check_expr(init);
                }
                if let Some(else_block) = binding.else_block {
                    self.check_block(else_block);
                }
            }
            StmtKind::Const(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_type(declaration.ty);
                self.check_expr(declaration.init);
            }
            StmtKind::Static(declaration) => {
                self.assert_span(declaration.name_span);
                self.check_type(declaration.ty);
                self.check_expr(declaration.init);
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.check_expr(value);
                }
            }
            StmtKind::While { condition, body } => {
                self.check_expr(condition);
                self.check_block(body);
            }
            StmtKind::WhileLet {
                pattern,
                scrutinee,
                body,
            } => {
                self.check_pattern(pattern);
                self.check_expr(scrutinee);
                self.check_block(body);
            }
            StmtKind::For {
                pattern,
                source,
                body,
            } => {
                self.check_pattern(pattern);
                match source {
                    seal_ast::ForSource::Range { start, end, .. } => {
                        self.check_expr(start);
                        self.check_expr(end);
                    }
                    seal_ast::ForSource::Expr(expr) => self.check_expr(expr),
                }
                self.check_block(body);
            }
            StmtKind::Expr(expr) => self.check_expr(expr),
            StmtKind::Break | StmtKind::Continue | StmtKind::Error => {}
        }
    }

    fn check_expr(&mut self, id: ExprId) {
        if !self.exprs.insert(id) {
            return;
        }
        let (span, kind) = {
            let expr = self.ast.expr(id);
            (expr.span, expr.kind.clone())
        };
        self.assert_span(span);
        match kind {
            ExprKind::Unary { operand, .. }
            | ExprKind::Borrow { operand, .. }
            | ExprKind::Deref { operand } => self.check_expr(operand),
            ExprKind::Try {
                operand,
                question_span,
            } => {
                self.assert_span(question_span);
                self.check_expr(operand);
            }
            ExprKind::Field {
                base, name_span, ..
            } => {
                self.assert_span(name_span);
                self.check_expr(base);
            }
            ExprKind::TupleField {
                base, index_span, ..
            } => {
                self.assert_span(index_span);
                self.check_expr(base);
            }
            ExprKind::Tuple { elements } => {
                for element in elements {
                    self.check_expr(element);
                }
            }
            ExprKind::Array { elements } => {
                for element in elements {
                    self.check_expr(element);
                }
            }
            ExprKind::ArrayRepeat {
                value,
                length,
                length_span,
            } => {
                self.assert_span(length_span);
                self.check_expr(value);
                self.check_expr(length);
            }
            ExprKind::Index { base, index } => {
                self.check_expr(base);
                self.check_expr(index);
            }
            ExprKind::Slice { base, start, end } => {
                self.check_expr(base);
                if let Some(start) = start {
                    self.check_expr(start);
                }
                if let Some(end) = end {
                    self.check_expr(end);
                }
            }
            ExprKind::Struct {
                name_span,
                type_args,
                fields,
                ..
            } => {
                self.assert_span(name_span);
                if let Some(args) = type_args {
                    self.check_generic_args(&args);
                }
                for field in fields {
                    self.check_field_init(&field);
                }
            }
            ExprKind::Variant {
                type_span,
                name_span,
                type_args,
                fields,
                ..
            } => {
                self.assert_span(type_span);
                self.assert_span(name_span);
                if let Some(args) = type_args {
                    self.check_generic_args(&args);
                }
                for field in fields {
                    self.check_field_init(&field);
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.check_expr(lhs);
                self.check_expr(rhs);
            }
            ExprKind::Cast {
                operand,
                ty,
                as_span,
            } => {
                self.assert_span(as_span);
                self.check_expr(operand);
                self.assert_span(self.ast.ty(ty).span);
                self.check_type(ty);
            }
            ExprKind::Assign { target, value, .. } => {
                self.check_expr(target);
                self.check_expr(value);
            }
            ExprKind::Update { operand, .. } => self.check_expr(operand),
            ExprKind::Call { callee, args } => {
                self.check_expr(callee);
                for arg in args {
                    self.check_expr(arg);
                }
            }
            ExprKind::MethodCall {
                receiver,
                name_span,
                generic_args,
                args,
                ..
            } => {
                self.assert_span(name_span);
                if let Some(args) = generic_args {
                    self.check_generic_args(&args);
                }
                self.check_expr(receiver);
                for arg in args {
                    self.check_expr(arg);
                }
            }
            ExprKind::Paren(inner) => self.check_expr(inner),
            ExprKind::Closure {
                params, ret, body, ..
            } => {
                for param in params {
                    self.check_pattern(param.pattern);
                    if let Some(ty) = param.ty {
                        self.check_type(ty);
                    }
                }
                if let Some(ret) = ret {
                    self.check_type(ret);
                }
                self.check_expr(body);
            }
            ExprKind::Match { scrutinee, arms } => {
                self.check_expr(scrutinee);
                for arm in arms {
                    self.check_pattern(arm.pattern);
                    if let Some(guard) = arm.guard {
                        self.check_expr(guard);
                    }
                    self.check_expr(arm.body);
                }
            }
            ExprKind::Block(block) | ExprKind::Unsafe(block) => self.check_block(block),
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.check_expr(condition);
                self.check_block(then_branch);
                if let Some(else_branch) = else_branch {
                    self.check_block(else_branch);
                }
            }
            ExprKind::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.check_pattern(pattern);
                self.check_expr(scrutinee);
                self.check_block(then_branch);
                if let Some(else_branch) = else_branch {
                    self.check_block(else_branch);
                }
            }
            ExprKind::QualifiedPath {
                self_ty,
                trait_path,
                name_span,
                args,
                ..
            } => {
                self.check_type(self_ty);
                self.assert_span(trait_path.span);
                self.assert_span(name_span);
                if let Some(args) = &trait_path.args {
                    self.check_generic_args(args);
                }
                if let Some(args) = args.as_ref() {
                    self.check_generic_args(args);
                }
            }
            ExprKind::PathQualified {
                type_span,
                name_span,
                type_args,
                ..
            } => {
                self.assert_span(type_span);
                self.assert_span(name_span);
                if let Some(args) = type_args {
                    self.check_generic_args(&args);
                }
            }
            ExprKind::Path {
                name_span, args, ..
            } => {
                self.assert_span(name_span);
                if let Some(args) = args {
                    self.check_generic_args(&args);
                }
            }
            ExprKind::PathMulti {
                root_span,
                args,
                segments,
                ..
            } => {
                self.assert_span(root_span);
                if let Some(args) = args {
                    self.check_generic_args(&args);
                }
                for segment in segments {
                    self.assert_span(segment.name_span);
                    if let Some(args) = &segment.args {
                        self.check_generic_args(args);
                    }
                }
            }
            ExprKind::StructMulti {
                root_span,
                args,
                segments,
                fields,
                ..
            } => {
                self.assert_span(root_span);
                if let Some(args) = args {
                    self.check_generic_args(&args);
                }
                for segment in segments {
                    self.assert_span(segment.name_span);
                    if let Some(args) = &segment.args {
                        self.check_generic_args(args);
                    }
                }
                for field in fields {
                    self.check_field_init(&field);
                }
            }
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    self.check_expr(value);
                }
            }
            ExprKind::Break | ExprKind::Continue => {}
            ExprKind::MacroCall(call) => self.check_macro_call(&call),
            ExprKind::Lit(_) | ExprKind::Error => {}
        }
    }

    fn check_field_init(&mut self, field: &FieldInit) {
        self.assert_span(field.name_span);
        self.assert_span(field.span);
        if field.name != Symbol::EMPTY {
            let expr = self.ast.expr(field.value);
            if let ExprKind::Path {
                name,
                name_span,
                args: None,
                ..
            } = &expr.kind
                && *name == field.name
                && *name_span == field.name_span
            {
                assert_eq!(
                    expr.span, field.name_span,
                    "a shorthand value spans only the field name"
                );
                assert_eq!(
                    field.span, field.name_span,
                    "a shorthand field spans only the field name"
                );
            }
        }
        self.check_expr(field.value);
    }

    fn check_pattern(&mut self, id: PatternId) {
        if !self.patterns.insert(id) {
            return;
        }
        let (span, kind) = {
            let pattern = self.ast.pattern(id);
            (pattern.span, pattern.kind.clone())
        };
        self.assert_span(span);
        match kind {
            PatternKind::Variant {
                type_span,
                name_span,
                fields,
                ..
            } => {
                self.assert_span(type_span);
                self.assert_span(name_span);
                self.check_variant_fields(fields);
            }
            PatternKind::Path {
                name_span, fields, ..
            } => {
                self.assert_span(name_span);
                self.check_variant_fields(fields);
            }
            PatternKind::Struct {
                name_span, fields, ..
            } => {
                self.assert_span(name_span);
                for field in fields {
                    self.assert_span(field.name_span);
                    self.assert_span(field.span);
                    self.check_pattern(field.pattern);
                }
            }
            PatternKind::Binding { pattern, .. } => {
                if let Some(pattern) = pattern {
                    self.check_pattern(pattern);
                }
            }
            PatternKind::Reference { pattern, .. } => self.check_pattern(pattern),
            PatternKind::Or(alternatives) => {
                for alternative in alternatives {
                    self.check_pattern(alternative);
                }
            }
            PatternKind::Tuple(elements) => {
                for element in elements {
                    self.check_pattern(element);
                }
            }
            PatternKind::Array { prefix, suffix, .. } => {
                for element in prefix.iter().chain(suffix.iter()) {
                    self.check_pattern(*element);
                }
            }
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Range { .. }
            | PatternKind::Error => {}
            PatternKind::MacroCall(call) => self.check_macro_call(&call),
        }
    }

    fn check_variant_fields(&mut self, fields: VariantPatternFields) {
        match fields {
            VariantPatternFields::Unit => {}
            VariantPatternFields::Positional(patterns) => {
                for pattern in patterns {
                    self.check_pattern(pattern);
                }
            }
            VariantPatternFields::Named { fields, .. } => {
                for field in fields {
                    self.assert_span(field.name_span);
                    self.assert_span(field.span);
                    self.check_pattern(field.pattern);
                }
            }
        }
    }

    fn check_type(&mut self, id: TypeId) {
        if !self.types.insert(id) {
            return;
        }
        let (span, kind) = {
            let ty = self.ast.ty(id);
            (ty.span, ty.kind.clone())
        };
        self.assert_span(span);
        match kind {
            TypeKind::Pointer { pointee, .. } | TypeKind::RawPointer { pointee, .. } => {
                self.check_type(pointee)
            }
            TypeKind::Array {
                element,
                length,
                length_span,
            } => {
                self.assert_span(length_span);
                self.check_type(element);
                self.check_expr(length);
            }
            TypeKind::Slice { element } => self.check_type(element),
            TypeKind::FnPtr { params, ret, .. } => {
                for parameter in params {
                    self.check_type(parameter);
                }
                if let Some(ret) = ret {
                    self.check_type(ret);
                }
            }
            TypeKind::Tuple(elements) => {
                for element in elements {
                    self.check_type(element);
                }
            }
            TypeKind::Path(path) => {
                self.assert_span(path.name_span);
                if let Some(args) = &path.args {
                    self.check_generic_args(args);
                }
            }
            TypeKind::Dyn(path) => {
                self.assert_span(path.name_span);
                self.assert_span(path.span);
                if let Some(args) = &path.args {
                    self.check_generic_args(args);
                }
            }
            TypeKind::QualifiedPath {
                self_ty,
                trait_path,
                assoc_span,
                args,
                ..
            } => {
                self.assert_span(assoc_span);
                self.check_type(self_ty);
                self.assert_span(trait_path.name_span);
                if let Some(args) = &trait_path.args {
                    self.check_generic_args(args);
                }
                if let Some(args) = &args {
                    self.check_generic_args(args);
                }
            }
            TypeKind::PathMulti {
                root_span,
                args,
                segments,
                ..
            } => {
                self.assert_span(root_span);
                if let Some(args) = args {
                    self.check_generic_args(&args);
                }
                for segment in segments {
                    self.assert_span(segment.name_span);
                    if let Some(args) = &segment.args {
                        self.check_generic_args(args);
                    }
                }
            }
            TypeKind::FnSig {
                abi_span,
                params,
                ret,
                variadic_span,
                ..
            } => {
                self.assert_span(abi_span);
                if let Some(span) = variadic_span {
                    self.assert_span(span);
                }
                for parameter in params {
                    self.check_type(parameter);
                }
                if let Some(ret) = ret {
                    self.check_type(ret);
                }
            }
            TypeKind::MacroCall(call) => self.check_macro_call(&call),
            _ => {}
        }
    }
}

/// Returns the type of a type argument, failing on a const argument.
pub(crate) fn type_arg(argument: &seal_ast::GenericArg) -> TypeId {
    match argument {
        seal_ast::GenericArg::Type(ty) => *ty,
        seal_ast::GenericArg::Const(_) => panic!("expected a type argument"),
    }
}

//! Generic declarations, bounds, type arguments, and where clauses.
//!
//! These nodes are syntax only. Name resolution and the semantic identities of
//! parameters belong to HIR; this module records what the source wrote and where
//! every delimiter and name was written.

use seal_span::Span;
use seal_symbol::{Symbol, SyntaxContextId};

use crate::id::{BoundId, ExprId, GenericParamId, TypeId};
use crate::region::{Region, RegionOutlives};

/// The `<...>` parameter list written after an item or method name.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericParams {
    /// Region parameters in declaration order.
    ///
    /// Regions precede type parameters in a list, so the order inside this field
    /// is the source order of the region declarations.
    pub regions: Vec<RegionParamDecl>,
    /// Type parameters in declaration order.
    pub params: Vec<GenericParamId>,
    /// The span from `<` through the matching `>`, or an empty span when the
    /// list is absent.
    pub span: Span,
}

impl GenericParams {
    /// Creates an absent parameter list anchored at `span`.
    pub fn empty(span: Span) -> Self {
        Self {
            regions: Vec::new(),
            params: Vec::new(),
            span,
        }
    }

    /// Returns the number of declared parameters, regions included.
    pub fn len(&self) -> usize {
        self.regions.len() + self.params.len()
    }

    /// Returns `true` when no parameter list was written.
    pub fn is_empty(&self) -> bool {
        self.regions.is_empty() && self.params.is_empty()
    }
}

/// One declared region parameter and the outlives bounds attached inline.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionParamDecl {
    /// The parameter name, without the leading `'`.
    pub name: Symbol,
    /// The span from the `'` through the name, for diagnostics.
    pub name_span: Span,
    /// The syntax context the name was written in.
    ///
    /// A parameter a macro expansion declares carries the expansion's context,
    /// so the body the template wrote names it and a caller's `'a` stays the
    /// caller's.
    pub ctx: SyntaxContextId,
    /// Regions this parameter outlives, written `'a: 'b`.
    pub bounds: Vec<Region>,
    /// The span from the name through the last bound.
    pub span: Span,
}

/// What kind of generic parameter was declared.
#[derive(Clone, Debug, PartialEq)]
pub enum GenericParamKind {
    /// A type parameter with its inline bounds and optional default type.
    Type {
        /// Inline bounds in source order.
        bounds: Vec<BoundId>,
        /// The default type written after `=`, if any.
        default: Option<TypeId>,
    },
    /// A const parameter with its scalar type and optional default value.
    Const {
        /// The declared scalar type.
        ty: TypeId,
        /// The default value expression written after `=`, if any.
        default: Option<ExprId>,
    },
}

/// One declared generic parameter and the data attached to it inline.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericParamDecl {
    /// The parameter name.
    pub name: Symbol,
    /// The span of the name.
    pub name_span: Span,
    /// The syntax context the name was written in.
    ///
    /// A parameter a macro expansion declares carries the expansion's context,
    /// so the body the template wrote names it and a caller's `T` stays the
    /// caller's.
    pub ctx: SyntaxContextId,
    /// Whether this is a type or a const parameter, with its declaration data.
    pub kind: GenericParamKind,
    /// The span from the name through the last declaration item. The default is
    /// not part of this span, so bound diagnostics stay precise.
    pub span: Span,
}

impl GenericParamDecl {
    /// Returns the inline bounds of a type parameter.
    pub fn bounds(&self) -> &[BoundId] {
        match &self.kind {
            GenericParamKind::Type { bounds, .. } => bounds,
            GenericParamKind::Const { .. } => &[],
        }
    }

    /// Returns the default type of a type parameter, if written.
    pub fn type_default(&self) -> Option<TypeId> {
        match &self.kind {
            GenericParamKind::Type { default, .. } => *default,
            GenericParamKind::Const { .. } => None,
        }
    }

    /// Returns the declared scalar type of a const parameter, if written.
    pub fn const_ty(&self) -> Option<TypeId> {
        match &self.kind {
            GenericParamKind::Const { ty, .. } => Some(*ty),
            GenericParamKind::Type { .. } => None,
        }
    }
}

/// One positional generic argument written in source.
#[derive(Clone, Debug, PartialEq)]
pub enum GenericArg {
    /// A type argument.
    Type(TypeId),
    /// A const argument written as a literal or path expression.
    Const(ExprId),
}

impl GenericArg {
    /// Returns the type of a type argument.
    pub fn ty(&self) -> Option<TypeId> {
        match self {
            Self::Type(ty) => Some(*ty),
            Self::Const(_) => None,
        }
    }
}

/// The `<...>` arguments written after a type or trait name.
///
/// A trait path may also bind associated types with `Name = Type`. The bindings
/// are kept beside the positional arguments, because they are not type
/// arguments and must not change the argument count. Region arguments are a
/// third list for the same reason: `Held<'a, T>` names one region and one type,
/// and neither list may shift the other.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericArgs {
    /// Positional region arguments in source order, written before every type
    /// argument.
    pub regions: Vec<Region>,
    /// Positional type and const arguments in source order.
    pub args: Vec<GenericArg>,
    /// Associated-type bindings in source order.
    pub bindings: Vec<AssocBinding>,
    /// The span from `<` through the matching `>`.
    pub span: Span,
}

impl GenericArgs {
    /// Creates an argument list from type arguments, with no region arguments
    /// and no bindings.
    pub fn new(args: Vec<TypeId>, span: Span) -> Self {
        let args = args.into_iter().map(GenericArg::Type).collect();
        Self {
            regions: Vec::new(),
            args,
            bindings: Vec::new(),
            span,
        }
    }

    /// Creates an argument list from mixed positional arguments.
    pub fn new_generic(args: Vec<GenericArg>, span: Span) -> Self {
        Self {
            regions: Vec::new(),
            args,
            bindings: Vec::new(),
            span,
        }
    }

    /// Creates an argument list with region and type arguments.
    pub fn with_regions(regions: Vec<Region>, args: Vec<TypeId>, span: Span) -> Self {
        let args = args.into_iter().map(GenericArg::Type).collect();
        Self {
            regions,
            args,
            bindings: Vec::new(),
            span,
        }
    }

    /// Returns the type arguments in source order, skipping const arguments.
    pub fn type_args(&self) -> Vec<TypeId> {
        self.args
            .iter()
            .filter_map(|argument| match argument {
                GenericArg::Type(ty) => Some(*ty),
                GenericArg::Const(_) => None,
            })
            .collect()
    }
}

/// One `Name = Type` binding written in a trait path's argument list.
///
/// The binding is legal only on a trait path: in a bound, a supertrait, an
/// impl header, or a `dyn` type. Lowering rejects it everywhere else.
#[derive(Clone, Debug, PartialEq)]
pub struct AssocBinding {
    /// The associated type name.
    pub name: Symbol,
    /// The span of the name, for diagnostics that point at it.
    pub name_span: Span,
    /// The bound type, lowered in the declaration's scope.
    pub ty: TypeId,
    /// The span from the name through the type.
    pub span: Span,
}

/// A named type path with optional generic arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct TypePath {
    /// The name as written.
    pub name: Symbol,
    /// The span of the name.
    pub name_span: Span,
    /// Explicit type arguments, or `None` when the source omitted them.
    pub args: Option<GenericArgs>,
    /// The syntax context the name was written in.
    ///
    /// A token a macro emitted carries the definition's context, so a type
    /// written in a template resolves in the macro's module rather than in the
    /// caller's.
    pub ctx: SyntaxContextId,
}

impl TypePath {
    /// Creates a path without arguments in the root context.
    pub fn new(name: Symbol, name_span: Span) -> Self {
        Self {
            name,
            name_span,
            args: None,
            ctx: SyntaxContextId::ROOT,
        }
    }
}

/// One segment of a multi-segment type or value path.
#[derive(Clone, Debug, PartialEq)]
pub struct PathSegment {
    /// The segment name.
    pub name: Symbol,
    /// The span of the name.
    pub name_span: Span,
    /// The syntax context the segment was written in.
    ///
    /// A token a macro emitted carries the definition's context, so the same
    /// spelling in a template and at the call site can name different bindings.
    pub ctx: SyntaxContextId,
    /// Explicit arguments written on this segment, if any.
    pub args: Option<GenericArgs>,
}

/// A trait name with optional generic arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct TraitPath {
    /// The trait name.
    pub name: Symbol,
    /// The span of the name.
    pub name_span: Span,
    /// The syntax context the name was written in.
    ///
    /// A trait named in a template carries the definition's context, so it
    /// resolves in the macro's module rather than in the caller's.
    pub ctx: SyntaxContextId,
    /// Explicit trait arguments, or `None` when omitted.
    pub args: Option<GenericArgs>,
    /// The module segments written before the trait name, in source order.
    ///
    /// Empty when the name resolves in the enclosing scope. `core::fmt::Format`
    /// carries `core` and `fmt` here and the trait name itself in `name`.
    pub segments: Vec<PathSegment>,
    /// The span from the first name through the last argument.
    pub span: Span,
    /// The region written after the name, as in `dyn Trait + 'a`.
    ///
    /// Only a trait object names a region this way: it says which owner the data
    /// behind the object belongs to. A bound rejects the region where it is
    /// written.
    pub region: Option<Region>,
}

impl TraitPath {
    /// Creates a trait path without arguments.
    pub fn new(name: Symbol, name_span: Span) -> Self {
        Self {
            name,
            name_span,
            ctx: SyntaxContextId::ROOT,
            args: None,
            segments: Vec::new(),
            span: name_span,
            region: None,
        }
    }

    /// Records the region written after the name.
    pub fn with_region(mut self, region: Region) -> Self {
        self.span = self.span.cover(region.span);
        self.region = Some(region);
        self
    }

    /// Returns the last segment of the path: the name the trait is declared by.
    pub fn last(&self) -> PathSegment {
        PathSegment {
            name: self.name,
            name_span: self.name_span,
            ctx: self.ctx,
            args: self.args.clone(),
        }
    }
}

/// A `where` clause attached to an item header.
#[derive(Clone, Debug, PartialEq)]
pub struct WhereClause {
    /// Type predicates in source order.
    pub predicates: Vec<WherePredicate>,
    /// Region outlives predicates in source order.
    pub outlives: Vec<RegionOutlives>,
    /// The span from `where` through the last predicate, or an empty span when
    /// the clause is absent.
    pub span: Span,
}

impl WhereClause {
    /// Creates an absent clause anchored at `span`.
    pub fn empty(span: Span) -> Self {
        Self {
            predicates: Vec::new(),
            outlives: Vec::new(),
            span,
        }
    }

    /// Returns the number of predicates, both kinds included.
    pub fn len(&self) -> usize {
        self.predicates.len() + self.outlives.len()
    }

    /// Returns `true` when no `where` clause was written.
    pub fn is_empty(&self) -> bool {
        self.predicates.is_empty() && self.outlives.is_empty()
    }
}

/// One predicate in a `where` clause, such as `T: Copy + Trait<U>`.
#[derive(Clone, Debug, PartialEq)]
pub struct WherePredicate {
    /// The constrained type.
    pub ty: TypeId,
    /// Bounds that the type must satisfy.
    pub bounds: Vec<BoundId>,
    /// The span from the type through the last bound.
    pub span: Span,
}

/// A bound written on a parameter or in a `where` predicate.
#[derive(Clone, Debug, PartialEq)]
pub struct Bound {
    /// What the bound requires.
    pub kind: BoundKind,
    /// The bound's source span.
    pub span: Span,
}

/// The kind of a bound.
#[derive(Clone, Debug, PartialEq)]
pub enum BoundKind {
    /// The built-in `Copy` bound.
    Copy,
    /// The built-in `Sized` bound, or its `?Sized` relaxation.
    Sized {
        /// Whether the source wrote `?Sized` instead of `Sized`.
        relaxed: bool,
    },
    /// A user-declared trait with optional arguments.
    Trait(TraitPath),
}

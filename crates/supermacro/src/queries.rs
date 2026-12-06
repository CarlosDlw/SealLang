//! Type questions a macro may ask the front end.
//!
//! The engine does not resolve names: it runs a macro body over handles, and a
//! handle carries no scope. The answers therefore come from the front end
//! through this trait, which is the host seam the kernel dispatches to. The
//! driver implements it over the live lowering pass, so a name resolves exactly
//! as the pass would resolve the same annotation at the same place.
//!
//! Every answer is a value. A name that does not resolve is an error the macro
//! can inspect and report in its own words, not a diagnostic emitted behind its
//! back, which is what makes a query usable in a conditional.

use seal_lexer::Token;
use seal_span::Span;

/// One refused answer, in the vocabulary the standard library exposes.
///
/// The kind is the stable tag the front end assigned, so a macro branches on a
/// number and never parses the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryError {
    /// The stable refusal kind.
    pub kind: u64,
    /// The front end's explanation, ready for the macro to show.
    pub message: String,
    /// Where the refusal happened, in the tokens the macro asked about.
    pub span: Span,
}

/// What one query answered.
#[derive(Clone, Debug, PartialEq)]
pub enum QueryOutcome {
    /// The tokens resolve to a type, identified by its front-end word.
    Type(u64),
    /// The type has a size and an alignment, in bytes.
    Layout {
        /// The size, padding included.
        size: u64,
        /// The alignment. Always a power of two.
        align: u64,
    },
    /// The answer is one definition, identified by its front-end word.
    Def(u64),
    /// The answer is a list of definitions, in declaration order.
    DefList(Vec<u64>),
    /// The answer is a yes or no.
    Bool(bool),
    /// The answer is one source span.
    Span(Span),
    /// The answer is the value of a constant whose initializer the queried
    /// phase has already lowered.
    Const(ConstValue),
    /// The answer is one manifest configuration value.
    Config(ConfigValue),
    /// The answer is text the read produced.
    Text(String),
    /// The question has no answer.
    Error(QueryError),
}

/// One constant value a query answered.
///
/// The variants are the literals the current phase can read without running
/// constant evaluation. A value that needs evaluation is a phase error, not a
/// guess: the macro decides whether to report it.
#[derive(Clone, Debug, PartialEq)]
pub enum ConstValue {
    /// The unit value.
    Unit,
    /// A boolean.
    Bool(bool),
    /// A Unicode scalar value.
    Char(char),
    /// A signed integer, sign and magnitude in one word.
    Int(i128),
    /// An unsigned integer.
    Uint(u128),
    /// A floating-point value with its raw IEEE bits.
    Float(f64),
    /// A string, without its terminator.
    Str(String),
}

/// One value declared under `[package.metadata]`.
///
/// Tables have no macro-visible spelling and are not a value: a macro that asks
/// for one is refused rather than shown a debug rendering.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigValue {
    /// A string.
    Text(String),
    /// A signed integer.
    Integer(i128),
    /// A boolean.
    Boolean(bool),
    /// A list, in declaration order.
    List(Vec<ConfigValue>),
}

impl ConfigValue {
    /// Returns the stable kind tag the boundary exposes.
    pub const fn tag(&self) -> u64 {
        match self {
            Self::Text(_) => 0,
            Self::Integer(_) => 1,
            Self::Boolean(_) => 2,
            Self::List(_) => 3,
        }
    }
}

impl ConstValue {
    /// Returns the stable kind tag the boundary exposes.
    pub const fn tag(&self) -> u64 {
        match self {
            Self::Unit => 0,
            Self::Bool(_) => 1,
            Self::Char(_) => 2,
            Self::Int(_) => 3,
            Self::Uint(_) => 4,
            Self::Float(_) => 5,
            Self::Str(_) => 6,
        }
    }
}

/// The type questions the kernel can dispatch.
///
/// The trait takes `&mut self` because the front end lends its live pass, which
/// is not re-entrant: a query runs while the pass is suspended in an expansion
/// and must not start another one.
pub trait Queries {
    /// Parses `tokens` as one type and resolves it at the invocation's site.
    fn resolve_type(&mut self, tokens: &[Token], span: Span) -> QueryOutcome;

    /// Renders `ty` in source syntax, as the compiler would print it.
    ///
    /// Rendering cannot fail: every type has a spelling, including an inference
    /// variable, which prints as `?T0`.
    fn type_name(&mut self, ty: u64) -> String;

    /// Returns the source text of `ty`, ready to lex back into tokens.
    ///
    /// The text is the same syntax [`Self::type_name`] prints, so a macro that
    /// splices it back writes the type it resolved instead of a paraphrase.
    fn type_source(&mut self, ty: u64) -> String;

    /// Computes the size and alignment of `ty`.
    fn type_layout(&mut self, ty: u64) -> QueryOutcome;

    /// Returns the definition `ty` names, when it is nominal.
    ///
    /// An aggregate, an opaque type, a trait object, and an associated-type
    /// projection each have a definition. A primitive, a reference, a tuple, an
    /// array, and an inference variable do not, and the answer is a refusal
    /// rather than an invented one.
    fn type_def(&mut self, ty: u64) -> QueryOutcome;

    /// Returns the stable kind tag of `def`.
    fn def_kind(&mut self, def: u64) -> u64;

    /// Returns the declared name of `def`, or the empty string when it has none.
    fn def_name(&mut self, def: u64) -> String;

    /// Returns whether `def` has a declared name.
    ///
    /// A positional field is a definition with no source name; the boundary
    /// distinguishes it from a field whose name happens to be empty, which the
    /// language cannot declare.
    fn def_named(&mut self, def: u64) -> bool;

    /// Returns the fields of a struct, union, or variant, in declaration order.
    fn def_fields(&mut self, def: u64) -> QueryOutcome;

    /// Returns the variants of an enum, in declaration order.
    fn def_variants(&mut self, def: u64) -> QueryOutcome;

    /// Returns the methods a type or trait exposes, in declaration order.
    fn def_methods(&mut self, def: u64) -> QueryOutcome;

    /// Returns the declared type of a field, with its parameters in place.
    fn def_type(&mut self, def: u64) -> QueryOutcome;

    /// Returns whether `ty` implements the trait the tokens name.
    ///
    /// The trait is a written path, so its explicit arguments and defaults are
    /// the ones a bound would use. The answer is the checker's own proof.
    fn implements(&mut self, ty: u64, tokens: &[Token], span: Span) -> QueryOutcome;

    /// Returns every implementation of the trait the tokens name.
    ///
    /// The question is about the trait's identity, so the tokens are one name
    /// without arguments; the answer lists the impl blocks in declaration order.
    /// A trait with no implementation is an empty list, not a refusal.
    fn impls_of(&mut self, tokens: &[Token], span: Span) -> QueryOutcome;

    /// Returns the declared visibility of `def` as `0` private, `1` internal,
    /// or `2` public.
    fn def_visibility(&mut self, def: u64) -> u64;

    /// Returns the source span of the whole declaration `def`.
    fn def_span(&mut self, def: u64) -> QueryOutcome;

    /// Returns the source span of `def`'s declared name.
    fn def_name_span(&mut self, def: u64) -> QueryOutcome;

    /// Returns whether `def` carries documentation.
    fn def_has_docs(&mut self, def: u64) -> bool;

    /// Returns `def`'s documentation text, or the empty string.
    fn def_docs(&mut self, def: u64) -> String;

    /// Returns how many attributes `def` carries.
    fn def_attribute_count(&mut self, def: u64) -> u64;

    /// Resolves `tokens` as one path and returns the declaration it names.
    fn resolve_definition(&mut self, tokens: &[Token], span: Span) -> QueryOutcome;

    /// Returns the declared type of `def`.
    ///
    /// A function answers with its return type, a value item with the type its
    /// initializer is checked against, and a field with its declared type. An
    /// aggregate answers with the type naming it, with its parameters in place.
    fn def_declared_type(&mut self, def: u64) -> QueryOutcome;

    /// Returns whether `ty` satisfies `Copy`.
    fn type_is_copy(&mut self, ty: u64) -> QueryOutcome;

    /// Returns whether a value of `ty` needs drop glue.
    fn type_needs_drop(&mut self, ty: u64) -> QueryOutcome;

    /// Returns whether `ty` has a statically known size.
    fn type_is_sized(&mut self, ty: u64) -> QueryOutcome;

    /// Returns the declarations of the module `tokens` name, in declaration
    /// order. An empty stream names the invocation's module.
    fn module_items(&mut self, tokens: &[Token], span: Span) -> QueryOutcome;

    /// Returns the value of the constant `def` names, or the reason the phase
    /// cannot answer.
    fn const_value(&mut self, def: u64) -> QueryOutcome;

    /// Returns the inferred type of `tokens` as one expression, or the reason
    /// the phase cannot answer.
    fn expression_type(&mut self, tokens: &[Token], span: Span) -> QueryOutcome;

    /// Returns a declared configuration value.
    fn config_get(&mut self, key: &str) -> QueryOutcome;

    /// Returns the declared configuration keys, sorted.
    fn config_keys(&mut self) -> QueryOutcome;

    /// Returns a declared environment value, or the reason it is not visible.
    fn env_get(&mut self, name: &str) -> QueryOutcome;

    /// Reads one source file the package declares.
    fn source_read(&mut self, path: &str) -> QueryOutcome;
}

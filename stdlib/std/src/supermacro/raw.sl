//! The host-operation declarations of the supermacro kernel.
//!
//! This module is the compiler boundary, not an authoring surface. Each
//! declaration names one operation by its stable dotted name and fixes the
//! signature the compiler's handler table is checked against; a declaration that
//! drifts from its handler is a build failure rather than a call that fails
//! inside a user's build.
//!
//! A handle is a `usize`: an opaque word that names one object in the
//! invocation's table. A handle from another invocation is stale, and a number a
//! macro made up is invalid; both are reported at the boundary, so a macro can
//! never read an object the compiler did not give it.
//!
//! The public surface (`std::supermacro`) wraps these operations in types. Call
//! them directly only from that surface.

module supermacro::raw;

/// Parses the tokens of `stream` as one construct of the grammar named by `kind`.
///
/// The kinds are stable: `1` expression, `2` type, `3` pattern, `4` item,
/// `5` statement, `6` block, `7` path, `8` identifier, `9` literal, `10` token
/// tree. The result is how many tokens the construct used. Tokens after it are
/// not an error: the caller decides whether they are trailing. A token sequence
/// that does not parse fails with the parser's own message and span.
@host("parse.fragment")
public func parse_fragment(kind: usize, stream: usize) -> usize;

/// Returns an empty token stream.
@host("token.empty")
public func token_empty() -> usize;

/// Lexes `text` into tokens the current expansion owns.
///
/// The tokens carry the invocation's context and the span of the call, so a
/// `quote!` literal resolves at the macro that wrote it. An invocation without a
/// context refuses the operation instead of producing tokens that would capture
/// the caller's names.
@host("token.quote")
public func token_quote(text: *str) -> usize;

/// Returns a stream holding `value` as an `i128` literal.
///
/// A negative value is the sign token followed by the magnitude, exactly as the
/// source writes it; the literal carries the `i128` suffix, so the splice keeps
/// its type instead of falling back to the default integer.
@host("token.quote_int")
public func token_quote_int(value: i128) -> usize;

/// Returns a stream holding `text` as one string literal.
///
/// The token's content is the text itself, so a quote, a backslash, or a newline
/// inside it is written the way the lexer writes one: the macro never spells an
/// escape of its own. The literal is the exact value the caller passed.
@host("token.quote_str")
public func token_quote_str(text: *str) -> usize;

/// Returns a stream holding `value` as a `u128` literal.
@host("token.quote_uint")
public func token_quote_uint(value: u128) -> usize;

/// Returns a stream holding `value` as a `usize` literal.
@host("token.quote_usize")
public func token_quote_usize(value: usize) -> usize;

/// Returns a stream holding `value` as `true` or `false`.
@host("token.quote_bool")
public func token_quote_bool(value: bool) -> usize;

/// Returns a stream holding `value` as a character literal.
///
/// The token is built from the value, not from text, so a quote, a backslash, or
/// a control character needs no escaping here: the lexer already produced the
/// character the macro holds.
@host("token.quote_char")
public func token_quote_char(value: char) -> usize;

/// Returns a new, empty list of streams.
@host("list.new")
public func list_new() -> usize;

/// Appends `stream` to `list` and returns the new length.
///
/// The list keeps the stream's handle: the tokens are the ones the macro built,
/// with the contexts they already carry.
@host("list.push")
public func list_push(list: usize, stream: usize) -> usize;

/// Returns how many streams `list` holds.
@host("list.len")
public func list_len(list: usize) -> usize;

/// Returns the stream at `index` in `list`.
///
/// An index at or past the end is refused at the boundary rather than wrapping
/// around.
@host("list.at")
public func list_at(list: usize, index: usize) -> usize;

/// Lexes `text` into a synthetic file and returns it as a stream.
///
/// The text is registered as its own file, so the spans of the tokens it
/// produces stay meaningful: a diagnostic that points at one of them names the
/// text that was lexed.
@host("token.lex")
public func token_lex(text: *str) -> usize;

/// Returns how many tokens a stream holds.
///
/// A group counts once: a token group is one token with delimiters, not three
/// tokens that happen to be adjacent.
@host("token.len")
public func token_len(stream: usize) -> usize;

/// Returns whether a stream holds no tokens.
@host("token.is_empty")
public func token_is_empty(stream: usize) -> bool;

/// Returns whether every delimiter in `stream` is matched inside it.
///
/// A stream is flat: delimiters are tokens, and a group is flattened into its
/// open token, its content, and its close token. A stream closes early when a
/// closer arrives with nothing open, and is unbalanced when it ends inside a
/// group; both let the tokens escape the group the template wrote around them.
@host("token.balanced")
public func token_balanced(stream: usize) -> bool;

/// Returns the token at `index`, in stream order.
///
/// An index at or past the end of the stream is an invalid handle error, not a
/// wrap-around and not a panic: the boundary bounds-checks every access.
@host("token.at")
public func token_at(stream: usize, index: usize) -> usize;

/// Returns a one-token stream holding `token`.
@host("token.stream")
public func token_stream(token: usize) -> usize;

/// Returns the kind tag of a token.
///
/// A tag is a stable number for the token's class: adding a token kind appends a
/// tag instead of renumbering the ones a macro already knows.
@host("token.kind")
public func token_kind(token: usize) -> usize;

/// Returns the source text of a token.
@host("token.text")
public func token_text(token: usize) -> *str;

/// Returns the source span a token covers.
@host("token.span")
public func token_span(token: usize) -> usize;

/// Returns the span of the whole invocation.
///
/// It covers the call from its name through the closing delimiter, so a macro
/// that reports at the caller's line stamps its tokens with it instead of the
/// template line that wrote them.
@host("invocation.span")
public func invocation_span() -> usize;

/// Returns `stream` with every token reporting at `span`.
///
/// A group is one token, so its content is respanned with it.
@host("token.respan")
public func token_respan(stream: usize, span: usize) -> usize;

/// Returns the tokens of a stream between `start` and `end`, end exclusive.
///
/// A range outside the stream is an invalid handle error.
@host("token.slice")
public func token_slice(stream: usize, start: usize, end: usize) -> usize;

/// Returns the tokens of `left` followed by the tokens of `right`.
@host("token.concat")
public func token_concat(left: usize, right: usize) -> usize;

/// Returns a stream holding one group token around `stream`.
///
/// The group keeps its delimiters: printing it reproduces them, and the tokens
/// inside are the group's content rather than its siblings.
@host("token.group")
public func token_group(stream: usize) -> usize;

/// Renders a stream as source text that lexes back to the same tokens.
@host("token.to_text")
public func token_to_text(stream: usize) -> *str;

/// Opens a cursor at the start of `stream`.
@host("cursor.new")
public func cursor_new(stream: usize) -> usize;

/// Returns whether the cursor passed every token of its stream.
@host("cursor.is_eof")
public func cursor_is_eof(cursor: usize) -> bool;

/// Returns the token at the cursor without moving it.
@host("cursor.peek")
public func cursor_peek(cursor: usize) -> usize;

/// Returns the token at the cursor and moves past it.
@host("cursor.bump")
public func cursor_bump(cursor: usize) -> usize;

/// Moves past the current token when it has the given kind tag.
@host("cursor.eat")
public func cursor_eat(cursor: usize, kind: usize) -> bool;

/// Returns the current token and moves past it, or fails when its kind differs.
@host("cursor.expect")
public func cursor_expect(cursor: usize, kind: usize) -> usize;

/// Returns a cursor with the same stream and position, independent of this one.
///
/// Advancing the fork never moves the original, which is what makes a
/// speculative parse cheap and reversible.
@host("cursor.fork")
public func cursor_fork(cursor: usize) -> usize;

/// Returns whether the token at the cursor is a delimited group.
@host("cursor.is_group")
public func cursor_is_group(cursor: usize) -> bool;

/// Returns the content of the delimited group at the cursor.
///
/// The cursor does not move, and a token that is not a group is an invalid
/// handle error: callers ask `cursor_is_group` first.
@host("cursor.ungroup")
public func cursor_ungroup(cursor: usize) -> usize;

/// Returns the comments between the previous token and the one at the cursor.
///
/// A comment is trivia, so it reaches a macro as a token whose kind is one of
/// the tags `100`–`105`: line comment, block comment, outer line doc, inner
/// line doc, outer block doc, inner block doc. `token.text` returns the comment
/// exactly as written. The leading comments of a cursor the compiler opened at
/// an invocation start at the argument group's opening delimiter.
///
/// A stream that holds a comment cannot become an expansion: a comment is
/// trivia, so a returned stream that carried one is refused instead of being
/// printed as a token that is not a comment.
@host("cursor.trivia")
public func cursor_trivia(cursor: usize) -> usize;

/// Returns the position the cursor can return to.
@host("cursor.mark")
public func cursor_mark(cursor: usize) -> usize;

/// Returns the cursor to a mark.
@host("cursor.reset")
public func cursor_reset(cursor: usize, mark: usize) -> usize;

/// Moves the cursor forward by a number of top-level tokens.
@host("cursor.advance")
public func cursor_advance(cursor: usize, count: usize) -> usize;

/// Returns the span the cursor passed.
@host("cursor.span")
public func cursor_span(cursor: usize) -> usize;

/// Enters the delimited group at the cursor and returns its content.
@host("cursor.delimited")
public func cursor_delimited(cursor: usize) -> usize;

/// Returns the tokens the cursor has not passed.
@host("cursor.rest")
public func cursor_rest(cursor: usize) -> usize;

/// Parses the tokens the cursor has not passed and advances past them.
///
/// The kinds are the `parse_fragment` kinds, and the result is how many tokens
/// the construct used. Tokens after it are left for the caller.
@host("parse.cursor")
public func parse_cursor(cursor: usize, kind: usize) -> usize;

/// Resolves the tokens of `stream` as one type at the call site.
///
/// The answer names either a type or the reason there is none. The kind tags
/// are stable: `0` type, `1` layout, `2` no such name, `3` ambiguous name,
/// `4` not a type, `5` not available at this phase, `6` unsupported question,
/// `7` the type has no layout. A refusal is a value, not a diagnostic, so a
/// macro can inspect it and decide what to report.
@host("query.resolve_type")
public func query_resolve_type(stream: usize) -> usize;

/// Returns the kind tag of a type answer.
@host("query.kind")
public func query_kind(query: usize) -> usize;

/// Returns the message of a refused answer, or an empty string.
@host("query.message")
public func query_message(query: usize) -> *str;

/// Returns the span the answer points at.
@host("query.span")
public func query_span(query: usize) -> usize;

/// Returns the type a successful answer carries.
///
/// The answer must be a type answer. Asking a refusal for its type is a misuse
/// of the boundary and is reported, not converted into a type.
@host("query.ty")
public func query_ty(query: usize) -> usize;

/// Returns the declared name of a type, in source syntax.
@host("query.ty_name")
public func query_ty_name(ty: usize) -> *str;

/// Returns the source tokens of a type, in the call's context.
@host("query.ty_source")
public func query_ty_source(ty: usize) -> usize;

/// Returns the size and alignment of a type as a layout answer.
@host("query.ty_layout")
public func query_ty_layout(ty: usize) -> usize;

/// Returns the size, in bytes, of a layout answer.
@host("query.size")
public func query_size(query: usize) -> usize;

/// Returns the alignment, in bytes, of a layout answer.
@host("query.align")
public func query_align(query: usize) -> usize;

/// Returns the boolean a yes-or-no answer carries.
///
/// The answer must be a boolean answer. Asking another kind for its boolean is
/// a misuse of the boundary and is reported, not converted into a value.
@host("query.bool")
public func query_bool(query: usize) -> bool;

/// Returns the value of a constant, or the reason there is no value at this
/// phase.
///
/// A literal initializer is available to a body query because value bodies are
/// lowered before function bodies. An initializer that needs constant
/// evaluation is a phase error rather than an unevaluated tree.
@host("query.const_of")
public func query_const_of(def: usize) -> usize;

/// Returns the stable kind tag of a constant value.
///
/// `0` unit, `1` boolean, `2` character, `3` signed integer, `4` unsigned
/// integer, `5` float, `6` string.
@host("query.const_kind")
public func query_const_kind(value: usize) -> usize;

/// Returns a boolean constant. Asking another kind is a boundary error.
@host("query.const_bool")
public func query_const_bool(value: usize) -> bool;

/// Returns a character constant. Asking another kind is a boundary error.
@host("query.const_char")
public func query_const_char(value: usize) -> char;

/// Returns a signed integer constant. An unsigned value that does not fit in
/// `i128` is a boundary error.
@host("query.const_int")
public func query_const_int(value: usize) -> i128;

/// Returns an unsigned integer constant. A negative value is a boundary error.
@host("query.const_uint")
public func query_const_uint(value: usize) -> u128;

/// Returns a float constant's IEEE bit pattern, widened to `u128`.
@host("query.const_float_bits")
public func query_const_float_bits(value: usize) -> u128;

/// Returns a string constant's contents, without its terminator.
@host("query.const_text")
public func query_const_text(value: usize) -> *str;

/// Returns the definition a definition answer carries.
///
/// The answer must be a definition answer. Asking a refusal for its definition
/// is a misuse of the boundary and is reported.
@host("query.def")
public func query_def(query: usize) -> usize;

/// Returns the fields of a struct, union, or variant, in declaration order.
@host("query.def_fields")
public func query_def_fields(def: usize) -> usize;

/// Returns the stable kind tag of a definition.
@host("query.def_kind")
public func query_def_kind(def: usize) -> usize;

/// Returns the definition list a list answer carries.
///
/// The answer must be a list answer. Asking another kind for its list is a
/// misuse of the boundary and is reported.
@host("query.def_list")
public func query_def_list(query: usize) -> usize;

/// Returns the definition at `index` in a definition list.
///
/// An index at or past the end is a misuse of the boundary. The standard-library
/// surface checks the length first and returns `None`, so a macro never reaches
/// this operation out of range.
@host("query.def_list_at")
public func query_def_list_at(list: usize, index: usize) -> usize;

/// Returns how many definitions a definition list holds.
@host("query.def_list_len")
public func query_def_list_len(list: usize) -> usize;

/// Returns the methods a type or trait exposes, in declaration order.
@host("query.def_methods")
public func query_def_methods(def: usize) -> usize;

/// Returns the declared name of a definition, or an empty string.
@host("query.def_name")
public func query_def_name(def: usize) -> *str;

/// Returns whether a definition has a declared name.
///
/// A positional field is a definition with no source name, so its name is empty
/// and this answer is `false`.
@host("query.def_named")
public func query_def_named(def: usize) -> bool;

/// Returns the declared type of a field, with its parameters in place.
@host("query.def_type")
public func query_def_type(def: usize) -> usize;

/// Returns the variants of an enum, in declaration order.
@host("query.def_variants")
public func query_def_variants(def: usize) -> usize;

/// Returns the inferred type of an expression, or the reason it is not
/// available at this phase.
///
/// Type checking runs after the body containing the call is expanded, so a
/// well-formed expression is a phase error today. The tokens are still parsed,
/// so malformed input is a syntax refusal.
@host("query.expression_type")
public func query_expression_type(expression: usize) -> usize;

/// Returns whether a type implements the trait the tokens name.
///
/// The tokens form one trait name, resolved at the call site with the type as
/// `Self`; explicit arguments and defaults are the ones a bound would use. The
/// answer is the type checker's own proof.
@host("query.implements")
public func query_implements(ty: usize, trait_path: usize) -> usize;

/// Returns every implementation of the trait the tokens name.
///
/// The tokens form one trait name, without arguments; the answer lists the impl
/// blocks in declaration order. A trait with no implementation is an empty list.
@host("query.impls_of")
public func query_impls_of(trait_path: usize) -> usize;

/// Returns the definition a type names, when it is nominal.
@host("query.ty_def")
public func query_ty_def(ty: usize) -> usize;

/// Returns the declared visibility tag of a definition.
@host("query.def_visibility")
public func query_def_visibility(def: usize) -> usize;

/// Returns the span of a definition's whole declaration.
@host("query.def_span")
public func query_def_span(def: usize) -> usize;

/// Returns the span of a definition's declared name.
@host("query.def_name_span")
public func query_def_name_span(def: usize) -> usize;

/// Returns whether a definition carries documentation.
@host("query.def_has_docs")
public func query_def_has_docs(def: usize) -> bool;

/// Returns a definition's documentation text, or the empty string.
@host("query.def_docs")
public func query_def_docs(def: usize) -> *str;

/// Returns how many attributes a definition carries.
@host("query.def_attribute_count")
public func query_def_attribute_count(def: usize) -> usize;

/// Resolves one path and returns the definition it names.
@host("query.resolve_definition")
public func query_resolve_definition(path: usize) -> usize;

/// Returns the declared type of a definition.
@host("query.def_declared_type")
public func query_def_declared_type(def: usize) -> usize;

/// Returns whether a type satisfies `Copy`.
@host("query.type_is_copy")
public func query_type_is_copy(ty: usize) -> usize;

/// Returns whether a value of a type needs drop glue.
@host("query.type_needs_drop")
public func query_type_needs_drop(ty: usize) -> usize;

/// Returns whether a type has a statically known size.
@host("query.type_is_sized")
public func query_type_is_sized(ty: usize) -> usize;

/// Returns a module's declarations, in declaration order.
@host("query.module_items")
public func query_module_items(path: usize) -> usize;

/// Returns the byte offset where a span starts.
@host("span.start")
public func span_start(span: usize) -> usize;

/// Returns the byte offset where a span ends.
@host("span.end")
public func span_end(span: usize) -> usize;

/// Returns the file a span belongs to.
@host("span.file")
public func span_file(span: usize) -> usize;

/// Returns the one-based line where a span starts.
@host("span.line")
public func span_line(span: usize) -> usize;

/// Returns the one-based column where a span starts.
@host("span.column")
public func span_column(span: usize) -> usize;

/// Returns whether a span covers no bytes.
///
/// An empty span still knows where it is: it is a position, not a missing span.
@host("span.is_empty")
public func span_is_empty(span: usize) -> bool;

/// Returns the span covering both inputs.
///
/// Two spans in different files have no span between them, so the operation is an
/// invalid handle error rather than a span that names no file.
@host("span.join")
public func span_join(left: usize, right: usize) -> usize;

/// Returns the source text a span covers.
///
/// Reading source text is the `source` capability: a macro that only sees the
/// tokens it was given cannot read the rest of the file without declaring it.
@host("span.text")
public func span_text(span: usize) -> *str;

/// Creates a diagnostic and returns its handle.
///
/// The severity is a stable tag: `0` error, `1` warning, `2` note, `3` help. The
/// diagnostic starts with one primary label at `span`, and `0` means the
/// invocation itself: the compiler fills the call's location in, because a macro
/// cannot name the call it is expanding.
@host("diag.new")
public func diag_new(severity: usize, span: usize, message: *str) -> usize;

/// Adds a label to a diagnostic.
///
/// `primary` marks the label as the location the finding is about; a secondary
/// label supports it. The label keeps the order the macro added it in, and the
/// first label the diagnostic was built with stays the primary one.
@host("diag.label")
public func diag_label(diagnostic: usize, span: usize, message: *str, primary: bool) -> usize;

/// Adds context to a diagnostic, printed after its labels.
@host("diag.note")
public func diag_note(diagnostic: usize, message: *str) -> usize;

/// Adds an action to a diagnostic, printed after its notes.
@host("diag.help")
public func diag_help(diagnostic: usize, message: *str) -> usize;

/// Offers a replacement for a span.
///
/// The applicability is a stable tag: `0` machine-applicable, `1`
/// maybe-incorrect, `2` has-placeholders. One diagnostic carries one suggestion;
/// a second call is refused rather than overwriting the first.
@host("diag.suggest")
public func diag_suggest(
  diagnostic: usize,
  span: usize,
  replacement: *str,
  applicability: usize,
) -> usize;

/// Reports a diagnostic without failing the expansion.
///
/// The compiler prints it in the order the macro emitted it. An emitted error
/// still fails the build: the severity decides that, not the outcome's variant.
@host("diag.emit")
public func diag_emit(diagnostic: usize) -> usize;

/// Parses the tokens of `stream` as one item and builds its syntax tree.
///
/// A trailing token, an empty stream, or a syntax error is refused at the
/// boundary with the parser's message and span; the caller reports it as the
/// expansion's own failure.
@host("syntax.decl")
public func syntax_decl(stream: usize) -> usize;

/// Parses one item and keeps an error node when it does not parse.
///
/// The tree holds one `Error` node covering the stream, and its message is
/// readable through `syntax_error_message`.
@host("syntax.decl_lossy")
public func syntax_decl_lossy(stream: usize) -> usize;

/// Parses `stream` as one construct of the grammar named by `kind`.
///
/// The kinds are stable: `1` item, `2` items, `3` type, `4` expression, `5`
/// pattern, `6` statement, `7` block, `8` path, `9` field, `10` variant, `11`
/// parameter, `12` generic parameter, `13` where clause, `14` attribute. A
/// strict parse refuses trailing tokens; `syntax_parse_lossy` keeps an error
/// node instead.
@host("syntax.parse")
public func syntax_parse(kind: usize, stream: usize) -> usize;

/// Parses one construct from a cursor and advances past it.
///
/// The kinds are the `syntax_parse` tags. The cursor moves by the top-level
/// tokens the construct consumed, so tokens after it stay for the caller. A
/// failure is refused with the parser's message and span, and the cursor keeps
/// its position.
@host("syntax.parse_cursor")
public func syntax_parse_cursor(kind: usize, cursor: usize) -> usize;

/// Parses one construct from a cursor, keeping an error node on failure.
///
/// The kinds are the `syntax_parse` tags. A failed parse does not advance the
/// cursor; the tree holds one `Error` node covering the remaining tokens, whose
/// message and span are readable through the syntax error accessors.
@host("syntax.parse_cursor_lossy")
public func syntax_parse_cursor_lossy(kind: usize, cursor: usize) -> usize;

/// Parses a construct and keeps an error node when it does not parse.
@host("syntax.parse_lossy")
public func syntax_parse_lossy(kind: usize, stream: usize) -> usize;

/// Returns the stable kind tag of a syntax node.
@host("syntax.kind")
public func syntax_kind(node: usize) -> usize;

/// Returns the finer kind of an expression, type, or pattern node.
///
/// A declaration or member has no detail, and the result is empty for it.
@host("syntax.detail")
public func syntax_detail(node: usize) -> *str;

/// Returns a span covering the node's tokens.
@host("syntax.span")
public func syntax_span(node: usize) -> usize;

/// Returns the node's source text, or its canonical spelling when it has no
/// single source slice.
///
/// Reading source text is the `source` capability.
@host("syntax.text")
public func syntax_text(node: usize) -> *str;

/// Returns the tokens the node covers, as a new stream.
@host("syntax.tokens")
public func syntax_tokens(node: usize) -> usize;

/// Returns the node's children, in source order.
@host("syntax.children")
public func syntax_children(node: usize) -> usize;

/// Returns the node that contains this one.
///
/// A root has no parent; the result is an invalid handle, which
/// `syntax_valid` reports as `false`.
@host("syntax.parent")
public func syntax_parent(node: usize) -> usize;

/// Returns how many nodes a child list holds.
@host("syntax.list_len")
public func syntax_list_len(list: usize) -> usize;

/// Returns the node at `index` in a child list.
///
/// An index at or past the end is refused at the boundary.
@host("syntax.list_at")
public func syntax_list_at(list: usize, index: usize) -> usize;

/// Returns whether a syntax handle names a live node.
@host("syntax.valid")
public func syntax_valid(node: usize) -> bool;

/// Returns the span of the first parse failure in a lossy tree.
@host("syntax.error_span")
public func syntax_error_span(node: usize) -> usize;

/// Returns the parser's message from a lossy tree.
@host("syntax.error_message")
public func syntax_error_message(node: usize) -> *str;

/// Casts a node to the view named by `tag`, or returns an invalid handle.
///
/// The tags are stable: `1` struct through `23` declaration. A node of another
/// kind is not an error; the result is an invalid handle that `syntax_valid`
/// reports as false.
@host("view.cast")
public func view_cast(node: usize, tag: usize) -> usize;

/// Returns the token holding a declaration's or member's name.
@host("view.name")
public func view_name(node: usize) -> usize;

/// Returns the written visibility: `0` private, `1` internal, `2` public.
///
/// A declaration that wrote no visibility reports `3`.
@host("view.visibility")
public func view_visibility(node: usize) -> usize;

/// Returns the node's attributes, in source order.
@host("view.attributes")
public func view_attributes(node: usize) -> usize;

/// Returns the node's generic parameters, in declaration order.
@host("view.generics")
public func view_generics(node: usize) -> usize;

/// Returns a struct's, union's, or variant's fields, in declaration order.
@host("view.fields")
public func view_fields(node: usize) -> usize;

/// Returns a variant's payload shape: `0` unit, `1` tuple, `2` named.
@host("view.field_shape")
public func view_field_shape(node: usize) -> usize;

/// Returns an enum's variants, in declaration order.
@host("view.variants")
public func view_variants(node: usize) -> usize;

/// Returns a function's parameters, in declaration order.
@host("view.params")
public func view_params(node: usize) -> usize;

/// Returns a function's declared return type, or an invalid handle.
@host("view.return_type")
public func view_return_type(node: usize) -> usize;

/// Returns a function's body block, or an invalid handle.
@host("view.body")
public func view_body(node: usize) -> usize;

/// Returns a trait's, impl's, or extern block's items, in source order.
@host("view.items")
public func view_items(node: usize) -> usize;

/// Returns an impl's self type.
@host("view.self_type")
public func view_self_type(node: usize) -> usize;

/// Returns an impl's trait path as a stream, or an empty stream.
@host("view.trait_path")
public func view_trait_path(node: usize) -> usize;

/// Returns a type alias's target type.
@host("view.target_type")
public func view_target_type(node: usize) -> usize;

/// Returns a const's or static's value expression.
@host("view.value")
public func view_value(node: usize) -> usize;

/// Returns a field's, parameter's, or const's type.
@host("view.type_syntax")
public func view_type_syntax(node: usize) -> usize;

/// Returns an attribute's name token.
@host("view.attribute_name")
public func view_attribute_name(node: usize) -> usize;

/// Returns an attribute's argument list as a stream, or an empty stream.
@host("view.attribute_arguments")
public func view_attribute_arguments(node: usize) -> usize;

/// Returns a path's segments, in source order.
@host("view.path_segments")
public func view_path_segments(node: usize) -> usize;

/// Returns the finer kind of an expression, type, or pattern node.
@host("view.detail")
public func view_detail(node: usize) -> *str;

/// Starts a declaration builder for `kind` with `anchor`.
///
/// The kinds are stable: `1` struct through `10` use. The anchor is the name
/// for a named declaration, and the first token of the anchor piece for an
/// impl (`self` type) or a use (path).
@host("builder.new")
public func builder_new(kind: usize, anchor: usize) -> usize;

/// Pushes one role-tagged piece into a builder.
///
/// The roles are stable: `1` self type, `2` trait path, `3` field, `4`
/// variant, `5` parameter, `6` return type, `7` body, `8` target type, `9`
/// type, `10` value, `11` path, `12` alias, `13` glob, `14` supertrait,
/// `15` item. A role the declaration kind does not use returns `false`.
@host("builder.push")
public func builder_push(builder: usize, role: usize, pieces: usize) -> bool;

/// Sets the builder's written visibility: `0` private, `1` internal, `2` public.
@host("builder.visibility")
public func builder_visibility(builder: usize, visibility: usize) -> bool;

/// Adds an attribute piece, which starts with `@`.
@host("builder.attribute")
public func builder_attribute(builder: usize, pieces: usize) -> bool;

/// Assembles and parses the declaration.
///
/// A successful build returns a syntax node; a rejected build returns an
/// invalid handle whose rule and span are read with `builder_error_rule` and
/// `builder_error_span`.
@host("builder.build")
public func builder_build(builder: usize) -> usize;

/// Returns the rule that rejected the build, or an empty string.
@host("builder.error_rule")
public func builder_error_rule(builder: usize) -> *str;

/// Returns the span of the piece that broke the rule.
@host("builder.error_span")
public func builder_error_span(builder: usize) -> usize;

/// Creates an empty declaration list.
@host("items.new")
public func items_new() -> usize;

/// Appends a built declaration to a list.
@host("items.push")
public func items_push(list: usize, item: usize) -> bool;

/// Concatenates the list's declarations into one stream.
@host("items.build")
public func items_build(list: usize) -> usize;

/// Returns whether debug assertions are active in this build.
@host("build.debug_assertions")
public func build_debug_assertions() -> bool;

/// Returns whether this instance is a test build.
@host("build.test")
public func build_test() -> bool;

/// Returns whether this instance is a benchmark build.
@host("build.bench")
public func build_bench() -> bool;

/// Returns one configuration value declared by the invoking package.
///
/// The key is a dotted path into the macro's `[package.metadata.<name>]`
/// table. A key the package does not declare is a query error, not a null
/// value.
@host("config.get")
public func config_get(key: *str) -> usize;

/// Returns the declared configuration keys as a list, in sorted order.
@host("config.keys")
public func config_keys() -> usize;

/// Returns the kind tag of a configuration value.
///
/// `0` text, `1` integer, `2` boolean, `3` list.
@host("query.config_kind")
public func query_config_kind(value: usize) -> usize;

/// Returns a configuration value as text.
@host("query.config_text")
public func query_config_text(value: usize) -> *str;

/// Returns a configuration value as a signed integer.
@host("query.config_int")
public func query_config_int(value: usize) -> i128;

/// Returns a configuration value as a boolean.
@host("query.config_bool")
public func query_config_bool(value: usize) -> bool;

/// Returns the length of a configuration list.
@host("query.config_len")
public func query_config_len(value: usize) -> usize;

/// Returns one element of a configuration list.
@host("query.config_at")
public func query_config_at(value: usize, index: usize) -> usize;

/// Returns one declared environment value.
///
/// Only a name the invoking package declares is visible. An undeclared name is
/// a query error, not the process value.
@host("env.get")
public func env_get(name: *str) -> usize;

/// Reads one source file the invoking package declares.
///
/// The path is relative to the package root and must name a file in the build.
@host("source.read")
public func source_read(path: *str) -> usize;

/// Returns the text one query answer carries.
@host("query.text")
public func query_text(value: usize) -> *str;

/// Returns the target operating system.
@host("target.os")
public func target_os() -> *str;

/// Returns the target architecture.
@host("target.arch")
public func target_arch() -> *str;

/// Returns the target triple.
@host("target.triple")
public func target_triple() -> *str;

/// Returns the target pointer width in bits.
@host("target.pointer_width")
public func target_pointer_width() -> usize;

/// Returns the target endianness: `0` little, `1` big.
@host("target.endian")
public func target_endian() -> usize;

/// Returns the steps the chain has left.
@host("budget.remaining_steps")
public func budget_remaining_steps() -> u128;

/// Returns the heap bytes the chain has left.
@host("budget.remaining_heap")
public func budget_remaining_heap() -> u128;

/// Returns the host calls the chain has left.
@host("budget.remaining_host_calls")
public func budget_remaining_host_calls() -> u128;

/// Reports one trace event for the build.
///
/// The target names the step the macro is tracing; the message is free text.
/// Events carry no authority and never change what the expansion produces.
@host("trace.event")
public func trace_event(target: *str, message: *str) -> bool;

/// Returns the helpers one position of a derive target carries.
///
/// Kinds are stable: `0` the target itself, `1` a field, `2` an enum variant.
/// An index outside the target's members yields an empty list, not an error: a
/// derive may ask for every member it knows about without counting first.
@host("attribute.helpers")
public func derive_helpers(group: usize, kind: usize, index: usize) -> usize;

/// Returns how many helper attributes one list holds.
@host("attribute.len")
public func helper_len(list: usize) -> usize;

/// Returns one helper attribute of a list.
@host("attribute.at")
public func helper_at(list: usize, index: usize) -> usize;

/// Returns the path tokens of one helper attribute.
@host("attribute.path")
public func helper_path(attribute: usize) -> usize;

/// Returns the argument tokens of one helper attribute, without parentheses.
@host("attribute.arguments")
public func helper_arguments(attribute: usize) -> usize;

/// Returns a span handle covering one helper attribute.
@host("attribute.span")
public func helper_span(attribute: usize) -> usize;

/// Resolves a macro path at the call site.
///
/// The result is an outcome handle: kind `0` resolved the name, `1` found
/// nothing, and `2` found more than one macro.
@host("expand.resolve")
public func expand_resolve(tokens: usize, span: usize) -> usize;

/// Returns the facts of one resolved macro.
@host("expand.info")
public func expand_info(reference: usize) -> usize;

/// Returns which engine runs a resolved macro: `0` declarative, `1` body.
@host("expand.info_engine")
public func expand_info_engine(info: usize) -> usize;

/// Returns a resolved macro's declared name.
@host("expand.info_name")
public func expand_info_name(info: usize) -> *str;

/// Returns a resolved macro's form: `0` bang, `1` attribute, `2` derive.
@host("expand.info_form")
public func expand_info_form(info: usize) -> usize;

/// Returns a resolved macro's mode: `0` `Expr`, `1` `Item`, `2` `Stmt`,
/// `3` `Ty`, `4` `Pat`, `5` `Items`.
@host("expand.info_mode")
public func expand_info_mode(info: usize) -> usize;

/// Returns a resolved macro's API version.
@host("expand.info_api")
public func expand_info_api(info: usize) -> usize;

/// Returns a resolved macro's declared step allowance.
@host("expand.info_steps")
public func expand_info_steps(info: usize) -> u128;

/// Returns a resolved macro's declared heap allowance.
@host("expand.info_heap")
public func expand_info_heap(info: usize) -> u128;

/// Returns a span handle over a resolved macro's declared name.
@host("expand.info_span")
public func expand_info_span(info: usize) -> usize;

/// Returns how many helper attributes a resolved macro claims.
@host("expand.info_helper_len")
public func expand_info_helper_len(info: usize) -> usize;

/// Returns one helper attribute a resolved macro claims.
@host("expand.info_helper_at")
public func expand_info_helper_at(info: usize, index: usize) -> *str;

/// Returns how many capabilities a resolved macro declares.
@host("expand.info_capability_len")
public func expand_info_capability_len(info: usize) -> usize;

/// Returns one capability a resolved macro declares.
@host("expand.info_capability_at")
public func expand_info_capability_at(info: usize, index: usize) -> *str;

/// Runs a resolved macro.
///
/// The attachment is the declaration an attribute or derive callee reads; it
/// is empty for a bang callee. The result is an outcome handle.
@host("expand.run")
public func expand_run(
  reference: usize,
  arguments: usize,
  attachment: usize,
  has_attachment: bool,
) -> usize;

/// Returns one expansion outcome's variant.
///
/// `0` produced tokens, `1` found no macro, `2` found several, `3` got the
/// wrong form, `4` was denied, `5` cycled, `6` failed, and `7` reached a limit.
@host("expand.outcome_kind")
public func expand_outcome_kind(outcome: usize) -> usize;

/// Returns the callee a successful expansion ran.
@host("expand.outcome_ref")
public func expand_outcome_ref(outcome: usize) -> usize;

/// Returns the tokens a successful expansion produced.
@host("expand.outcome_tokens")
public func expand_outcome_tokens(outcome: usize) -> usize;

/// Returns the form a mismatched expansion expected.
@host("expand.outcome_form")
public func expand_outcome_form(outcome: usize) -> usize;

/// Returns a refusal's message.
@host("expand.outcome_message")
public func expand_outcome_message(outcome: usize) -> *str;

/// Returns the diagnostics a failed expansion reported.
@host("expand.outcome_diagnostics")
public func expand_outcome_diagnostics(outcome: usize) -> usize;

/// Returns how many diagnostics one failure reported.
@host("expand.diag_len")
public func expand_diag_len(list: usize) -> usize;

/// Returns one diagnostic of a failure.
@host("expand.diag_at")
public func expand_diag_at(list: usize, index: usize) -> usize;

/// Returns the context of the call's name token.
@host("context.call_site")
public func context_call_site_raw() -> usize;

/// Returns the context of the enclosing definition.
@host("context.def_site")
public func context_def_site_raw() -> usize;

/// Returns a fresh context over the enclosing definition site.
@host("context.fresh")
public func context_fresh_raw() -> usize;

/// Joins two contexts of one definition-site family.
@host("context.join")
public func context_join_raw(left: usize, right: usize) -> usize;

/// Removes the current invocation's scopes from a context.
@host("context.strip")
public func context_strip_raw(context: usize) -> usize;

/// Returns how many scopes a context carries.
@host("context.scope_len")
public func context_scope_len_raw(context: usize) -> usize;

/// Returns one scope handle of a context.
@host("context.scope_at")
public func context_scope_at_raw(context: usize, index: usize) -> usize;

/// Returns how many definition sites a context carries.
@host("context.site_len")
public func context_site_len_raw(context: usize) -> usize;

/// Returns one definition-site handle of a context.
@host("context.site_at")
public func context_site_at_raw(context: usize, index: usize) -> usize;

/// Returns a token built from `name` in `context`.
@host("context.ident")
public func context_ident_raw(name: *str, context: usize, span: usize) -> usize;

/// Returns the context a token carries.
@host("context.token")
public func context_token_raw(token: usize) -> usize;

/// Returns `token` with `context` in place of its own.
@host("context.with_token")
public func context_with_token_raw(token: usize, context: usize) -> usize;

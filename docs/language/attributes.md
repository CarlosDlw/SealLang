# Declaration attributes

Status: implemented in the current language version. The built-in registry
contains `@test`, `@bench`, `@cfg(...)`, `@deprecated(...)`,
`@track_caller`, `@supermacro(...)`, `@host("...")`, `@macro_helper`, and
`@derive(...)`.
The first five describe run-time and build-time behavior. The next three are
the macro surface: `@supermacro` declares a compile-time macro, `@host`
declares a host operation, and `@macro_helper` wraps one for macro authors.
`@derive` requests generated implementations.
They are parsed, validated, and stored on the declaration; expansion consumes
them in the macro pipeline.

An attribute is compiler-owned metadata written in a declaration prefix. It
does not allocate storage, change layout, or add run-time metadata. The parser
records the syntax, the attribute registry validates it, and HIR stores the typed
result. `@cfg` is also consumed by the early configuration-selection pass, so a
conditionally excluded declaration never reaches name resolution.

The normative grammar is [`G51`](../spec/grammar.md), the target and validation
rules are [`S78`](../spec/static-semantics.md), and the harness contract is
described in [`testing.md`](testing.md).

## 1. Writing an attribute

An attribute starts with `@`, followed by one identifier. The attribute name is
not a reserved word, so `test`, `bench`, `cfg`, `deprecated`, and `supermacro`
remain valid names away from an attribute prefix. The `@` in a pattern is still the binding
token:

```seal
match value {
  name @ 1 => name,
  _ => 0,
}
```

Here `@` binds `name`; it does not start an attribute.

An attribute belongs to the declaration that follows it. The prefix may also
contain visibility, `cfg`, `deprecated(...)`, `bench`, and `export` modifiers,
and those modifiers may appear before, after, or between attributes:

```seal
@test
internal func uses_a_private_helper() {
  assert(hidden() == 7);
}
```

The canonical style puts the attribute first. Documentation comments must come
before the whole prefix; a comment written between an attribute and the
declaration does not become that declaration's documentation.

Attributes may be written on a module declaration, import, item, named field,
variant, trait method, impl method, or extern member. That is syntax, not a
promise that every attribute is meaningful on every target: the registry
restricts each name to its allowed targets.

### Argument syntax

The ordinary argument form is:

```text
@name
@name(positional, key: value, key = value, path::to::Value, 1, true,)
```

Arguments are comma-separated and may be positional or named. A named argument
may use `:` or `=`; both spellings produce the same node, so the registry sees
one shape. A value is a string, integer, boolean, `::` path, a nested call such
as `capabilities(query, source)`, or a bare `@name` such as the `@rename_all`
in `helper(@rename_all, skip)`. A trailing comma is accepted.

A nested call uses the same argument grammar, so its arguments may themselves
be named, positional, or calls. Only a plain name may take arguments: a
qualified path followed by `(` is `E1017`. Arbitrary expressions, negative,
floating, character, and C string literals remain syntax errors (`E1017`).

`@cfg` is the one attribute with a dedicated grammar. Its single argument is a
configuration condition, using exactly the same parser as `cfg(...)`:

```seal
@cfg(target.os == "linux" && feature("std"))
func platform_entry() {}
```

`@test` and `@bench` are word attributes: they take no parentheses. `@test()`
and `@bench()` are `E2121`.

## 2. Targets

The registry accepts these declaration targets:

| Declaration | `@test` | `@bench` | `@cfg` | `@deprecated` | `@track_caller` |
|-------------|---------|----------|--------|---------------|----------------|
| Module declaration | `E2120` | `E2120` | accepted | `E2120` | `E2120` |
| Import | `E2120` | `E2120` | accepted | `E2120` | `E2120` |
| Free function | accepted | accepted | accepted | accepted | accepted |
| Inherent impl method or associated function | `E2120` | `E2120` | accepted | accepted | accepted |
| Trait impl method | `E2120` | `E2120` | accepted | accepted | `E2120` |
| Trait method | `E2120` | `E2120` | `E2120` | accepted | `E2120` |
| Struct, union, enum, or type alias | `E2120` | `E2120` | accepted | accepted | `E2120` |
| Opaque external type | `E2120` | `E2120` | accepted | accepted | `E2120` |
| Named field | `E2120` | `E2120` | `E2120` | accepted | `E2120` |
| Enum variant | `E2120` | `E2120` | `E2120` | accepted | `E2120` |
| Trait or impl block | `E2120` | `E2120` | accepted | `E2120` | `E2120` |
| Constant or static | `E2120` | `E2120` | accepted | accepted | `E2120` |
| Associated constant in a trait | `E2120` | `E2120` | accepted | accepted | `E2120` |
| Associated constant in an impl | `E2120` | `E2120` | accepted | accepted | `E2120` |
| Extern block | `E2120` | `E2120` | accepted | `E2120` | `E2120` |
| Extern function or extern static at file scope | `E2120` | `E2120` | accepted | accepted | `E2120` |
| Function or static inside an extern block | `E2120` | `E2120` | `E2120` | accepted | `E2120` |
| Macro definition | `E2120` | `E2120` | accepted | accepted | `E2120` |
| Macro call in item position | `E2079` | `E2079` | accepted | `E2079` | `E2079` |

The three macro attributes have their own targets:

| Declaration | `@supermacro` | `@host` | `@derive` |
|-------------|---------------|---------|-----------|
| Free function | accepted | accepted | `E2317` |
| Inherent impl method, trait method, trait item | `E2300` | `E2300` | `E2317` |
| Struct, union, enum | `E2300` | `E2300` | accepted |
| Named field, variant, constant, static, type alias, module, import | `E2300` | `E2300` | `E2317` |

A macro is declared on a free function because it is called with tokens, not
with a receiver, a receiver type, or a variable. `@derive` sits on the
declaration whose generated implementations are requested, so a field or a
variant cannot carry it.

Positional tuple and tuple-variant fields have no attribute slot; attributes
belong on named declarations. A macro definition is an ordinary item for the
prefix: `@cfg` removes it from the module and a call to it is then `E2220`, and
`@deprecated` warns at every call site. A call may carry only `@cfg`; any other
attribute or modifier on a call is `E2079`, because the call is not a
declaration. Write the modifier on the declarations the call generates instead. `@test` and `@bench` always mean a free function;
they do not make an impl method or an associated function callable by a harness.

`@cfg` follows the existing `cfg` target rules. In particular, a variant, a
field, a trait method, and an `extern` block member cannot be conditionally
selected by `@cfg`; place the condition on the enclosing declaration instead.
`@deprecated` follows the existing deprecation rules and is accepted on the
declarations that already carry `deprecated(...)`.

## 3. `@test`

`@test` marks a free function as a test harness entry point. It is compiled and
run only in a test build. It is absent from normal builds before type checking or
code generation, so a normal build does not reject an `assert` or a test-only
helper in its body. Its attribute syntax is still validated before the
configuration removes it.

```seal
@test
func doubles_two() {
  assert(2 * 2 == 4);
}

@test
internal func uses_a_private_helper() {
  assert(hidden() == 7);
}
```

The entry-point contract is:

- the function is a free function;
- it has no generic parameters;
- it has no parameters;
- it returns `()`.

A violation is `E8107`. In a test build the harness may call the function even
when the source gives it `public` or `internal` visibility. It is still omitted
from the public API and from normal-build exports. Its printed name uses the
module path, for example `math::module_tests_are_discovered`.

An explicit `cfg(...)` or `@cfg(...)` on the same declaration still applies, so
both gates must be satisfied:

```seal
@test
@cfg(feature("slow-tests"))
func expensive_test() {
  assert(true);
}
```

A dependency compiled by an integration test keeps its own configuration. The
dependent's `cfg(test)` does not turn on the dependency's test functions.

## 4. `@bench`

`@bench` marks a free function as a benchmark harness entry point. It is the
canonical attribute spelling for the existing `bench func` modifier and has the
same `cfg(bench)` gate, signature, visibility, and discovery rules.

```seal
@bench
func counting_loop() {
  let mut count = 0;
  while count < 1_000 {
    count += 1;
  }
}
```

A benchmark is absent from normal builds and from test builds that do not set
`cfg(bench)`. A function cannot be both a test and a benchmark: `@test` with
`@bench`, or `@test` with the legacy `bench` modifier, is `E2123`. `@bench`
next to `bench func` is the same attribute written twice, so that combination
is `E2122`.

`@bench` is supported only on a free function. The legacy `bench` modifier
remains accepted for compatibility, including in the existing source corpus.
New code should use `@bench`.

## 5. `@cfg`

`@cfg` selects a declaration using the same typed condition language as the
`cfg(...)` modifier. It accepts one condition and supports the same keys,
operators, literals, and `env(...)` validation:

```seal
@cfg(target.os == "linux")
public func platform_pages() -> i32 {
  4_096
}

@cfg(feature("std"))
internal func optional_helper() {}
```

The condition may be written on a module declaration, an import, an item, an
impl method, or a file-scope external declaration. An inactive declaration is
removed before name resolution, type checking, and code generation, exactly as
with `cfg(...)`.

`@cfg` and `cfg(...)` are alternative spellings of the same gate and cannot be
combined on one declaration; the combination is `E2122`. A malformed condition
is a parser error (`E2084`/`E1002`) and never silently evaluates to true.

## 6. `@deprecated`

`@deprecated` attaches migration metadata to a declaration. It accepts the same
entries as the existing `deprecated(...)` modifier:

```seal
@deprecated(since: "0.2.0", note: "use new_api", replacement: "new_api")
func old_api() {}
```

| Entry | Required | Rule |
|-------|----------|------|
| `since` | yes | non-empty semantic version |
| `note` | no | non-empty, at most 256 bytes, no control characters |
| `replacement` | no | non-empty, at most 256 bytes, no control characters |

The entries are named strings. Duplicate entries, unknown keys, positional
arguments, wrong value kinds, and an invalid version are `E2121`. The warning
uses the existing deprecation lint and points at the use site. `@deprecated`
cannot be attached to a module, import, impl block, or extern block; deprecate
the members or the named declaration instead.

`@deprecated(...)` and `deprecated(...)` are alternative spellings and cannot be
combined on one declaration; the combination is `E2122`.

## 6.1. `@macro_helper`

`@macro_helper` marks a function that may call host operations and may only be
called from a macro body or from another helper. It exists for the standard
library wrappers such as `Cursor::new` and `parse_expr`: the body needs the
kernel, but an ordinary program has no invocation to dispatch into.

```seal
impl Cursor {
  @macro_helper
  public func new(stream: TokenStream) -> Cursor {
    Cursor { handle: cursor_new(stream.handle()) }
  }
}
```

A host call inside a helper is accepted, and the helper itself is not lowered to
object code: it is compile-time code, like a macro definition. Calling a helper
from an ordinary body is `E2308`, and taking one as a function pointer is also
`E2308`. A helper may call another helper, because the same rule applies to the
outermost caller. The attribute is accepted on a free function and on an
inherent impl method or associated function, takes no arguments, and appears at
most once (`E2122`).

## 7. `@track_caller`

`@track_caller` makes a function report panics at its caller's source position
instead of the position of the `panic` expression inside its own body. The
function is compiled with a hidden caller-location argument, and every direct
call supplies the position of the call expression:

```seal
@track_caller
func require_positive(value: i32) {
  if value <= 0 {
    panic("expected a positive value");
  }
}

func main() -> i32 {
  require_positive(0);
  0
}
```

The report names `main`'s call, not the `panic` line inside
`require_positive`. The attribute covers every panic that leaves the function,
including a runtime check such as a division by zero or a bounds check.

Its properties are:

- it is accepted on a free function and on a method or associated function of
  an inherent `impl` block;
- it is word-only (`E2121`) and is written at most once (`E2122`);
- it is statically dispatched only: a tracked function cannot become a function
  pointer (`E3099`), because a pointer type has no place for the hidden
  argument;
- a tracked function that calls another tracked function forwards the position
  it received, so a chain reports the outermost Seal call site;
- a closure declared inside a tracked function is an ordinary function, and a
  panic in its body reports the closure's own expression;
- a program entry point is invoked by the process launcher, so a tracked entry
  reports the synthetic `<entry>` position rather than a source location.

The attribute is rejected where the hidden argument cannot reach the function:
a method of a trait implementation (`E2120`), because the vtable slot uses the
trait signature; an exported function (`E2120`), because the C ABI is fixed; and
a `const func` (`E2120`), because compile-time evaluation has no runtime caller.
It also cannot be combined with `@test` or `@bench` (`E2123`), because a harness
entry point has no caller.

The hidden argument is an internal ABI detail: `@track_caller` never changes
layout, drop order, borrow checking, or the value a function returns. Only
calls that the compiler emits for that function carry the extra position.

The `Option` and `Result` extractors (`unwrap`, `expect`, `unwrap_err`, and
`expect_err`) use the attribute, so a failed extraction names the call site in
your code. The insertion methods of `Option` use it for their invariant panic as
well.

Every public standard-library function that can panic carries the attribute:
the `Vec` and `String` operations that check an index or a capacity, the
`str` window that checks a character boundary, and the constructors that panic
when an allocation fails. A panic from one of them names the call in your code,
not a line inside the library. A panic raised by a trait implementation, such as
`Vec` indexing through `Index`, keeps the library position, because the attribute
is rejected where the hidden argument cannot reach the function.

## 8. `@supermacro`

`@supermacro` declares a compile-time macro: a Seal function that runs inside
the compiler and produces tokens. It declares the macro's authority in the same
prefix that declares the function, so the contract is reviewable where the
macro is written.

```seal
@supermacro(api = 1, capabilities(query, source), budget(steps = 20_000_000))
public func tokens_of(input: Invocation) -> Outcome<Expr> {
  // ...
}
```

The argument list is optional and every argument has a default:

| Argument | Shape | Meaning |
|----------|-------|---------|
| `api` | `api = 1` | The API version the macro is written against. |
| `capabilities(...)` | `capabilities(query, source)` | Capabilities beyond the always-on set. |
| `budget(...)` | `budget(steps = 1_000_000, heap_bytes = 8_388_608)` | Raises a limit; the ceiling is fixed. |
| `form` | `form = attribute` | `bang` (default), `attribute`, or `derive`. |
| `helper(...)` | `helper(skip, @rename_all)` | Helper attributes the macro owns. |

The always-on capabilities are `emit`, `query`, `expand`, `diag`, `trace`,
`target`, and `budget`. Only `source`, `config`, and `env` must be declared,
because they read state outside the invocation. A declaration may name an
always-on capability; it cannot name an unknown one, and it cannot repeat one
(`E2302`). `budget` accepts `steps` and `heap_bytes`; a zero value or a value
above the ceiling (`100_000_000` steps, `1_073_741_824` bytes) is `E2302`. A
helper is written as a plain name for a member attribute or as `@name` for an
item attribute; it must be an identifier that is not a built-in attribute, must
not repeat, and needs `form = attribute` or `form = derive` (`E2302`).

Editor completion follows the same grammar. At the start of the argument list
it offers `api`, `capabilities`, `budget`, `form`, and `helper` with their
shapes; inside `capabilities(...)` it offers every capability except the ones
already written in that call; inside `budget(...)` it offers `steps` and
`heap_bytes`; after `form =` it offers `bang`, `attribute`, and `derive`; and
inside `helper(...)` it offers the helper syntax snippet. Once the closing
parenthesis is written, the argument keys are no longer offered. An unfinished
signature after `-> ` still sees the macro prelude, while a completed macro does
not lend its prelude to the next declaration.

The attribute name after `@` completes the built-in attributes and every
attribute-form supermacro visible from the current module, imports, or prelude.
Inside `@derive(...)` it completes the derive-form supermacros from those same
sources and hides the derives already written in that list. When the target
already carries an active attribute or derive group, the name completion also
offers that group's helper attributes: item helpers on the annotated declaration
and member helpers on its fields and variants. A helper is never offered on a
target its declaration does not cover.

The declaration contract is checked in a fixed order, and the first structural
failure is the only one reported:

| Check | Failure |
|-------|---------|
| A free function, not a method, closure, or trait item | `E2300` |
| Exactly one parameter, no receiver, no generic parameters | `E2300` |
| The parameter is a named type that can implement `MacroInput` | `E2301` |
| The attribute and derive forms take `AttributeInput` / `DeriveInput` | `E2301` |
| The return type is `Outcome<M>` for a mode the form produces | `E2301` |

The signature and the body of a `@supermacro` declaration share one scope. Both
see `std::supermacro::prelude` without an import, so the contract types
(`Invocation`, `AttributeInput`, `DeriveInput`, `Outcome`, and the mode markers)
and the body operations (`Expansion`, `quote_text`, `failed`, and the raw token
operations) are written directly. The capability modules (`source`, `config`,
`env`, `target`, `budget`, and `trace`) are prelude names too, so `source::read`
and `config::get` need no import; declaring the capability is what grants the
call, while the prelude only supplies the name. The prelude also carries the
declaration surface: `Decl`, `DeclList`, `items`, `decl_of`, `Node`, the
declaration views and builders, `Visibility`, `BuildError`, and the query result
types `Layout` and `Config`. The resolved type is the one name that stays
qualified: `Ty` in `Outcome<Ty>` is the mode marker, and a macro that names a
resolved type writes
`supermacro::ty::Ty` or imports it from `supermacro::ty`. The macro prelude is
installed only around that declaration: a helper, another function in the same
module, and the code a macro expands to never see it. An import declared in the
file shadows the macro prelude, and the macro prelude shadows the package
prelude. A fully qualified name such as `std::supermacro::Invocation` or
`std::supermacro::Expansion::of` reaches the same declaration, so a preference
for explicit paths never changes meaning. `source::read` reads only a source
file that is already part of the invoking package's build; it is not a general
reader for arbitrary package assets.

A bang macro produces `Expr`, `Item`, `Stmt`, `Ty`, `Pat`, or `Tokens`. The
attribute and derive forms produce `Items`. `Tokens` is the raw escape hatch:
its output is parsed in the position of the call, so one definition can serve an
expression call and an item call. A macro definition may not be `unsafe` and may not
carry `@test`, `@bench`, or `@track_caller`: those describe run-time behavior a
macro does not have (`E2120`). `public`, `internal`, `private`, `@cfg`,
`@deprecated`, and documentation comments are allowed. A second `@supermacro`
on the same declaration is `E2122`.

The two item modes differ in how much a call may produce:

| Mode | Expansion | Position |
|------|-----------|----------|
| `Item` | exactly one declaration | item position |
| `Items` | zero or more declarations | item position |

An item call is expanded where it stands, and its declarations join the module
that made the call. `Item` requires exactly one declaration: two declarations,
an expression, or a trailing token are `E2330` at the token that broke the
grammar. `Items` accepts an empty expansion, one declaration, or any number of
items. An item-mode call anywhere else is `E2311`; expression, statement, type,
and pattern modes keep their own positions.

### 8.1. Reading a declaration

A declaration can be read without re-parsing it. `Node::decl` parses one item
strictly and reports a parse failure at the call; `Decl::from_tokens` is the
lossy form that always returns a declaration, with `UnknownDecl` when the
tokens do not form an item. `Decl::parse` view-casts a node by its syntax kind,
so `is_known` is false only for a node no declaration view claims.

`Decl::node`, `Decl::kind`, and `Decl::to_tokens` expose the wrapped node, its
stable kind tag, and its tokens. The views add typed accessors over the same
node: a struct's fields, a function's parameters and return type, an impl's
self type and items, and a trait's supertraits and items. A cast never
re-parses, so reading a declaration costs no second parse.

`AttributeInput::decl()` and `DeriveInput::decl()` view-cast the node their
`target()` returns. The cast is the same `decl_of` a macro can call itself, so
the typed accessors and the node are two readings of one declaration, never two
parses. `AttributeInput::attribute_span()` points at the invoking attribute;
`DeriveInput::derive_span()` points at the name in the derive group. The old
short names `span()` remain aliases, and `MemberRef::Target()` is the member
reference for the annotated declaration itself.

`Node::text` prints the node. A source-backed node prints byte for byte,
including its documentation comments; a generated node prints its canonical
spelling. `Node::tokens` returns the same range as a stream, and `Decl` adds
`to_tokens` for the common case. This is what lets a macro inspect one part of
a declaration and re-emit the rest unchanged.

`Node::parse_cursor(kind, &cursor)` parses one construct from a cursor and
advances it by the top-level tokens the construct consumed; tokens after it
stay for the caller. The member tags are `9` field, `10` variant, `11`
parameter, `12` generic parameter, `13` where clause, and `14` attribute. A
failed parse is `E2312` at the call and leaves the cursor where it was, which
is what makes a cursor-based parser composable. The fallible cursor helpers
`Cursor::try_expect`, `Cursor::try_delimited`, and `Cursor::parse_as` return a
`Result` for the same reason: an `Err` is a value the body branches on, not a
consumed token.

Every declaration and syntax view implements `Parse`, so a typed parameter can
name the shape it accepts instead of reading a `TokenStream` by hand:

```seal
struct RecordInput {
  name: Ident,
  fields: usize,
}

impl Parse for RecordInput {
  @macro_helper
  func parse(cursor: Cursor) -> Result<RecordInput, ParseError> {
    let name = parse_as::<Ident>(cursor)?;
    let mut fields = match cursor.try_delimited() {
      Result::Ok(fields) => fields,
      Result::Err(error) => {
        return Result::Err(ParseError::of("expected a field list", error.span()));
      }
    };
    let mut count: usize = 0;
    while !fields.is_eof() {
      let _field = parse_as::<FieldView>(fields)?;
      count += 1;
      if fields.eat(39) {
        continue;
      }
      if !fields.is_eof() {
        return Result::Err(ParseError::of("expected `,` between fields", fields.span()));
      }
    }
    Result::Ok(RecordInput { name: name, fields: count })
  }
}
```

A call such as `record!(User { x: i32, y: bool })` binds a `RecordInput` before
the body runs. The name is an `Ident`, the braced list is entered with
`try_delimited`, and each member is a typed `FieldView`. A parse failure is a
`ParseError` value; when a typed parameter returns one, the compiler reports
`E2312` at the invocation with the parser's message and span. A successful parse
advances the cursor, so a typed parameter cannot silently accept an invalid
view. The same implementations back `parse_as::<T>` and the `Node` parser, so the
grammar is one parser rather than a copy per entry point.

### 8.1.1. Resolving a type

A `TyView` reads the tokens of a type as written. `TyView::resolved()` asks the
compiler what those tokens mean at the call site, after imports, aliases, and
the enclosing item's generics have been applied:

```seal
let view = TyView::cast(Node::parse(3, input.tokens()));
let ty = match view.resolved() {
  Result::Ok(ty) => ty,
  Result::Err(error) => return failed(error.message()),
};
```

The answer comes from the pass that is lowering the call, so a name resolves
exactly as the same annotation would at that position. A resolved
`supermacro::ty::Ty` is a value of its own, not a node: `name()` returns the
canonical spelling, `layout()` returns `Option<Layout>` with the size and
alignment the backend would use, and `to_stream()` returns the tokens that write
the type in the call's context, so a macro can splice it into `quote!` without
rebuilding it from strings. `is_copy()`, `needs_drop()`, and `is_sized()` answer
the properties the compiler computes for a value of the type; the first two are
`Result<bool, QueryError>`, because a parameter whose bounds are not in scope
has no answer at this phase.

The mode marker `Ty` (`Outcome<Ty>`) and the resolved type `supermacro::ty::Ty`
are different names. The marker is not re-exported as a value; a macro that
names a resolved type imports it from `supermacro::ty`.

A question with no answer is a `QueryError` value, not a diagnostic: the macro
decides whether to report it. `kind()` is a stable tag — `2` no such name, `3`
ambiguous name, `4` not a type, `5` not available at this phase, `6` unsupported
question, `7` the type has no layout — and `message()` is the compiler's own
explanation. A query never emits a diagnostic and never starts another
expansion: a type whose meaning needs a macro expansion, or a generic parameter
with no enclosing item, is `5` instead of a guess.

### 8.1.2. Reading a definition

`Ty::def()` returns the nominal definition behind a resolved type as an
`Option<Def>`. An alias has already been resolved to its target, so the answer
is the target's definition; a tuple, a pointer, a reference, and an unbound
generic parameter have no definition and answer `Option::None`.

`Def::kind()` returns a `DefKind`, and `DefKind::tag()` is its stable number, so
a macro branches on the tag and never parses a name:

| Tag | Kind | Tag | Kind |
|-----|------|-----|------|
| `1` | struct | `8` | static |
| `2` | enum | `9` | type alias |
| `3` | union | `10` | field |
| `4` | function, method, host function | `11` | variant |
| `5` | trait | `12` | opaque type |
| `6` | impl | `13` | closure |
| `7` | constant | `14` | other |

`Def::name()` returns the declared spelling, or an empty string when the
definition has no source name; a positional field is the common case, and
`Def::has_name()` tells the two apart without comparing strings. A name is for
display and diagnostics: branch on `kind()`, not on the text.

`Def::visibility()` returns the declaration's visibility as a `Visibility`,
whose `tag()` is `0` private, `1` internal, and `2` public.
`Def::attribute_count()` is the number of typed attributes attached to the
declaration; documentation comments are not attributes and are not counted.
`Def::has_docs()` and `Def::docs()` expose the attached documentation text, and
`has_docs()` tells an absent comment apart from an empty one.

`Def::span()` and `Def::name_span()` return the declaration's full source span
and its name span as a `Span`. A span from a definition and a span from a
diagnostic are both read with the `span` helpers, such as `span.start` and
`span.end`; a definition's span is not the span of the error that would report
it.

`Def::resolve(stream)` turns a written path into the declaration it names. The
path takes no generic arguments, because the question is about identity; an
unqualified name resolves in the call's scope, and a qualified path resolves its
module first. A name that a type and a value both use answers with the type.
`Def::declared_type()` returns the type a definition declares: a function's
return type, a field's annotation, an aggregate named with its parameters in
place, or a value's annotation once its initializer has been lowered.
`module_items(stream)` returns a module's own declarations in declaration order;
an empty stream names the module of the call. Imports are names of another
module and are not items of this one. A declaration an expansion generated is
included even though its name is visible only to tokens carrying that
expansion's context. The item list is final only after item expansion settles,
so a question asked while the item fixed point is running is a phase error (`5`)
rather than a prefix.

`Def::const_value()` returns a `Const` for a constant whose initializer can be
read or evaluated at this phase. A literal is read directly; a computed
initializer is evaluated with the ordinary constant evaluator over the value
bodies, which are all lowered before a function body. The accessors are
`kind()`, `as_bool()`, `as_char()`, `as_int()`, `as_uint()`, `as_float_bits()`,
and `as_str()`; `kind()` is `0` unit, `1` boolean, `2` character, `3` signed,
`4` unsigned, `5` float, and `6` string. A value that depends on a body the
phase has not lowered is a phase error (`5`), never an unevaluated tree
presented as a value.

`type_of(expression)` parses the stream as one expression and returns its
inferred type. Type checking runs after the body containing the call has been
expanded, so a well-formed expression is a phase error (`5`) at this phase; a
malformed one is a syntax refusal. The answer is never an inference guess.

The member questions each return a `Result` whose error is a `QueryError`:

| Question | Answer |
|----------|--------|
| `fields()` | the declared fields, in declaration order, for a struct, a union, or a variant |
| `variants()` | the variants, in declaration order, for an enum |
| `methods()` | the methods a type or trait exposes, in declaration order |
| `type_of()` | a field's declared type, in template form |

`fields()` on an enum answers `6` (unsupported): an enum has variants, not
fields. `variants()` on anything but an enum answers `6`. `type_of()` on a
definition other than a field answers `6`. `methods()` on a struct, union, or
enum collects the inherent methods first, in declaration order, then the
methods of its trait implementations, including the defaults it does not
override, with each definition listed once; on a trait it returns the trait's
own methods. A definition that has no member question — an impl, a constant, a
closure — answers `6` rather than an empty list, so "no methods" and "not a
question for this definition" stay distinct.

A `DefList` is read by index: `len()` is the count and `at(index)` returns
`Option<Def>`, with `None` past the end. Both a `Def` and a `DefList` are valid
only for the invocation that produced them; carrying one into a later expansion
is a stale handle (`E2328`).

`type_of()` returns the field's type as it is written in the declaration. For a
field of a generic aggregate, a parameter stays the parameter rather than the
argument at the query's type: `struct Holder<T> { value: T }` answers `T` for
`value`, not the `i32` of `Holder<i32>`. This is what makes the answer usable
while building a declaration that must repeat the field's own type.

`impls_of(tokens)` returns every implementation block of the trait the tokens
name, in declaration order. The tokens are one trait name, without a qualifier
and without arguments: the question is about the trait's identity, not one
instantiation. A trait with no implementation is an empty list. A name that is
not a trait answers `8`, an unknown name answers `2`, and a qualified path
answers `6`. Each element is a `Def` whose `kind()` is `Impl` (tag `6`).

`Ty::implements(tokens)` asks whether the type implements the trait the tokens
name:

```seal
let marker = match ty.implements(quote!(Marker)) {
  Result::Ok(answer) => answer,
  Result::Err(error) => return failed(error.message()),
};
```

The tokens must be one trait name, without a qualifying path. The name is
resolved at the call site with the queried type as `Self`, so `Convert<i32>`
uses the arguments as written and any defaulted argument is filled from the
trait declaration. The answer comes from the same solver that checks a bound:
`true` when one implementation applies, `false` when none does. A qualified path
is an unsupported question (`6`), not a name lookup. The enclosing item's
generics are in scope, so inside `func bounded<T: Marker>(value: T)`, `T`
implements `Marker`. A type that mentions a parameter with no enclosing item to
supply its bounds answers `5` (not available at this phase) instead of guessing.

The possible errors are `2` no such name, `3` ambiguous name, `4` not a type,
`5` not available at this phase, `6` unsupported question, `7` more than one
implementation matches, and `8` the path does not name a trait.

### 8.2. Building a declaration

A builder assembles a new declaration from a name and its pieces. Each builder
starts from a name token (`StructBuilder::new`, `FuncBuilder::new`,
`ImplBuilder::new`, and the corresponding builders for the other declaration
kinds), accepts roles such as a field, a variant, a parameter, a return type, a
body, an impl item, or a visibility, and ends with `build()`:

```seal
let builder = FuncBuilder::new(name.to_token());
let _ = builder.visibility(Visibility::Public);
let _ = builder.param(quote_text("value: i32"));
let _ = builder.return_type(quote! { i32 });
let _ = builder.body(quote_text("{ value }"));
let decl = match builder.build() {
  Result::Ok(decl) => decl,
  Result::Err(error) => return Outcome::Failed(Diagnostic::error(0, error.rule())),
};
```

The builder checks that each piece has the shape its role requires, that a name
is present, that fields and parameters have names and types, that a function has
one body, that generic names are unique, that a where clause starts with
`where` and appears at most once, and that duplicates within the same
declaration are refused. A refused build returns `Err(BuildError)`; the value
names the rule and the span of the piece that broke it, and no declaration is
produced. A successful build returns a `Decl` whose tokens are the declaration
it built.

A piece is either a raw `TokenStream` or a typed value. [`Piece`] is the protocol
behind both: it has one method, `tokens()`, and `TokenStream` implements it, so
every existing builder call keeps its meaning. The typed values are `Field`,
`Param`, `Variant`, `GenericParam`, `WhereClause`, `AttributePiece`, and
`ItemPiece`. Their constructors use the compiler's parsed values where one is
available, so a typed field can be written without formatting its text:

```seal
let builder = StructBuilder::of(name);
let _ = builder.generic(GenericParam::bounded(parameter, quote_text("Copy")));
let _ = builder.where_clause(WhereClause::bound(parameter, quote_text("Copy")));
let _ = builder.field(Field::new(field_name, ty_view));
let _ = builder.field(quote_text("count: usize")); // still a piece
```

`StructBuilder::of(Ident)`, `FuncBuilder::of(Ident)`, and the corresponding
constructors anchor the builder at a parsed name; `new` remains the token form.
A view has the same convenience: `view.builder()` starts at the view's own name,
so a macro can round-trip a declaration it read. Generics and where clauses are
available on the struct, enum, union, function, trait, impl, and type-alias
builders. The builder emits generic parameters in source order inside `<...>`,
then the where clause before the body, `{`, or `=`.

`Piece` is also the extension point for a new typed piece: implementing
`tokens()` is enough for every builder method that accepts it. The typed values
only render tokens; they never mutate a builder or resolve a name.

Builders enforce local syntax only. The rules that need the module or the whole
package stay with the compiler at emission: a generated name may duplicate an
existing one (`E2332`), an impl may target a type outside the package (`E2331`),
and a generated public name may not be caller-visible (`E2333`).

The emission pass reports these failures:

| Code | Failure |
|------|---------|
| `E2330` | the emitted tokens do not parse in the mode's grammar |
| `E2331` | the expansion emits a forbidden declaration: a module, a `@supermacro`, or a foreign impl |
| `E2332` | a generated name duplicates a name in the same namespace |
| `E2333` | a generated `public` or `internal` name is not caller-visible |

An expansion reports what it found with structure, not with a formatted string.
`Outcome` has three variants — `Ok(expansion)`, `Failed(diagnostic)`, and
`Partial(expansion, diagnostic)` — and a `Diagnostic` carries a severity, a
message, labels with their own spans, notes, helps, and one suggestion with
replacement text and applicability. A macro diagnostic carries no compiler error
code: a code names a failure the compiler detected, and this is the macro's own
finding, printed with the spans the macro chose. A span of zero means the invocation, which is
where a label the macro left unplaced points. A macro that wants to report
something and still expand calls `emit` on the diagnostic and returns `Ok`, so a
lint-shaped macro can report several findings in one call. A failed expansion
produces nothing and does not stop a later one.

The grammar, targets, argument contract, shape contract, and namespace
registration are enforced for all three forms. Bang expansion runs in
expression, statement, type, pattern, and item position; an `Item` or `Items`
expansion joins the invoking module and takes part in the fixed point. An
attribute expansion replaces its target and a derive appends after it, in
written order. Every invocation carries its provenance back to the call, and
the declared capabilities are checked where the macro runs.

A definition is compiled as a unit: its own body plus the bodies of the
functions, methods, and helpers it calls, from its own package and from its
dependencies. The pass lowers those bodies on demand, so a macro body may use
the standard library's authoring surface — `Outcome::ok(Expansion::of(input.tokens()))` —
and the local helpers of its package. A body that depends on an expansion of the
definition it is part of closes a cycle, reported as `E2360` with both ends
named; moving the helper out of the code the macro calls breaks it.

### 8.3. `quote!`

A macro body builds the tokens it emits with `quote!`:

```seal
@supermacro
func declare(input: Ident) -> Outcome<Expr> {
  let stream = quote! { { let #input = 42; #input } };
  Outcome::ok(expr(stream))
}
```

The typed constructors are `expr`, `ty`, `pat`, `stmt`, `item`, `items`, and
`raw`. They all wrap `Expansion::of`, which remains the primitive: a body that
already knows the mode can use the typed spelling, and a body that builds an
`Expansion` generically uses `Expansion::of`. `Expansion::items(list)` and
`DeclList::to_expansion()` wrap a built declaration list without losing its
order. `raw` produces `Expansion<Tokens>` for the escape hatch described above.
The unqualified `ty` and `raw` constructors live in the macro prelude; the
surface names `supermacro::ty` and `supermacro::raw` are modules, so a qualified
caller uses `Expansion::ty` or `Expansion::raw` instead.

A template is not an expansion: the body builds a `TokenStream`, one run at a
time, and emits it like any other stream. A maximal run of literal tokens
becomes one `quote_text` call, and every `#name` becomes `quote_join` over the
value's `to_stream` conversion. The constructors are the ones the body sees in
its prelude (`quote_empty`, `quote_text`, `quote_join`).

The literal tokens are lexed by the kernel and carry **the invocation's
context**: a name the template writes resolves at the macro's definition site,
so it binds the generated code and never the caller's binding. A spliced token
keeps the context it was written with, so a name the caller passed still means
what it meant at the call site. The two rules together are what makes a
template hygienic: the generated `x` and the caller's `x` are different names. A
body that needs any other arrangement builds the context explicitly with the
`context.*` operations; the scope-set rule and the operations are in
[`macros.md`](macros.md#57-choosing-where-a-generated-name-resolves).

A hole is a name: a parameter, a local, a constant, or a function item visible
where the template stands. Its value must be a `TokenStream`, `Token`, `Ident`,
`Literal`, or `Path`, or a scalar — `usize`, `i128`, `u128`, `bool`, or `char`.
The hole converts it with `to_stream`, and a scalar becomes its literal: for a
`usize` named `count` holding 40, `#count` splices `40usize`; a `char` holding
`!` splices `'!'`. The value is the source of truth, so there is no text to
escape: a quote or a newline in a character is already the character the macro
holds. A negative integer splices as the sign and the magnitude, and the literal
keeps its type, so `#low` for an `i128` does not fall back to the default
integer.

A template repeats with `#( #values )<separator><terminal>`, where the body is
one hole naming a `StreamList`, which the body builds with `StreamList::new()`
and `push`. The terminal states how many elements are allowed: `*` takes any
number, `+` requires at least one, and `?` takes zero or one and no separator.
The list's streams are spliced once each, with the separator — the template run
between the closing parenthesis and the terminal, empty when there are none —
between iterations and nowhere else. The separator is a run like any other, so
it carries the invocation's context and the span of the tokens it names. An
element count outside the terminal's range is the macro's own diagnostic,
reported at the call site; it is not a silent empty expansion. An empty list contributes nothing for `*` and `?`, so
`quote! { 42 #( #values )* }` is just `42`; a missing terminal and a body with
more than one hole are `E2314`. `*` and `+` may themselves be separators, in
which case the terminal is the last of a run — `#( #values )+*` repeats with `+`
between elements — while `?` is never a separator, because the postfix operators
of the code around the template follow it directly.

The list lives in the kernel rather than in `Vec` because a macro unit carries the
concrete bodies its code reaches, and `Vec`'s methods reach the allocator's
generic machinery, which the unit does not have. `push`, `len`, and `at` are
kernel calls, so a body can build a list wherever it runs. A `*str` has no such
conversion, because turning text into an identifier is exactly the capture this
rule closes, so the splice fails at `to_stream` (`E3027`). A bare `$name` is
refused with the `#` spelling named, and `quote!` outside a body is `E2314`: the
stream it builds is only meaningful while an expansion is running. A template in
a `const` or `static` initializer is `E2314` for the same reason: an initializer
is evaluated before the expansion, so the constructors have nowhere to run.

A splice that lands inside a template group is checked when it is joined. The
stream is flat, so a spliced closer would close the template's group early and
the tokens after it would rebalance outside: the template would read differently
from what it wrote. The macro reports the unbalanced splice at the call —
`a splice inside a group has unbalanced delimiters` — instead of emitting the
rebracketed code. Outside a group the stream has no boundary to escape, so two
holes may still supply an opener and a closer around the template's own tokens.

Every token the template produces carries the span of the expression that asked
for it — the run or the hole in the macro body, never the library function that
builds the stream — so a diagnostic on generated code names the template line.
An empty template (`quote! {}`) is the empty stream.

An item a macro emits keeps the same link back to the invocation. When its
signature or body fails to check, the diagnostic names the macro call under the
generated span even though the generated tokens live in a synthetic file, and
`seal expand` lists the invocation with its position, grants, cost, and output.
This provenance is a property of the run that produced the unit, so it survives
the fixed point and does not depend on the declaration being reparsed.

### 8.4. Expanding another macro

A body can run a macro the caller can see. This is how one form forwards to
another: an attribute that selects a derive, a wrapper that delegates to
whichever macro its argument names.

```seal
@supermacro
func twice(input: Invocation) -> Outcome<Expr> {
  let path = Path::of(input.tokens(), input.tokens().at(0).span());
  let target = match resolve_macro(path) {
    Result::Ok(target) => target,
    Result::Err(error) => return failed(error.message()),
  };
  let attempt: Result<Expansion<Expr>, ExpandError> = expand(
    target,
    quote_text("21"),
    Option::None,
  );
  match attempt {
    Result::Ok(produced) => ok(produced),
    Result::Err(error) => failed(error.message()),
  }
}
```

`resolve_macro(Path)` resolves the path's final segment in the **invoking
module's** scope, the same scope a call written there would use, and returns a
`MacroRef` or a `QueryError` (`kind` `3` is an ambiguous glob import, `2` is
nothing found). A macro body's own private names are not visible to the caller,
so they are not searched.

`macro_info(MacroRef)` describes the declaration without running it: `engine`
(`Declarative` or `Supermacro`), `name`, `form`, `mode`, `api`,
`budget_steps`, `budget_heap`, `span`, and the declared `capability` and
`helper` lists. A wrapper uses the facts to choose a strategy; reading them
costs no execution.

`expand<M>(MacroRef, TokenStream, Option<Decl>)` runs the macro and returns
`Expansion<M>`. The tokens are parsed in `M` at the splice site, so a mode that
does not fit is reported there by the caller's own contract. The attachment is
the declaration an attribute or derive callee reads; a bang callee takes
`Option::None`.

The nested run is the same invocation chain: its steps count against the same
budget, its depth adds to the same limit, and its frames join the same cycle
stack. A cycle is a definition reached again with the same input (`E2315`); a
chain that outgrows its depth or expansion count is `E2326`. Both are reported
at the call, and both also come back as `ExpandError::Limit` or
`ExpandError::Cycle`, because the chain cannot continue past them.

`expand` needs the always-on `expand` capability. The callee runs with its own
declared capabilities and the invoking package's policy; a capability the
policy denies is `E2350`.

Every other failure is a value the body decides what to do with:

| Failure | Meaning |
|---------|---------|
| `NotFound` | The path names no macro in the invoking scope. |
| `Ambiguous` | A glob import makes the name name more than one macro. |
| `WrongForm(Form)` | An attachment was passed to a bang callee, or omitted for an item callee (`E2316`). |
| `Denied(*str)` | The package policy denies a capability the callee needs (`E2350`). |
| `Cycle(*str)` | The chain re-entered a definition with the same input (`E2315`). |
| `Failed(DiagnosticList)` | The callee failed; `len` and `at` expose its diagnostics, ready to `emit`. |
| `Limit(*str)` | The chain would exceed a limit (`E2326`). |

Only a definition the compiler has already compiled can be run from a body. A
group compiles a derive before it runs, and a call compiles a bang macro at its
first invocation, so any macro the program already uses is reachable; a
definition that nothing has compiled yet is `NotFound`. The front end cannot
start a compilation while a body is running, so this is a property of the host
protocol, not a cache detail.

### 8.5. Chain limits and the three heaps

One top-level invocation opens one **chain**. Nested calls made by its body, and
expansions the body asks for programmatically, run on that same chain and share
its allowance. The limits are language constants, checked before the work they
bound, and every refusal names the invocation and the chain path.

| Limit | Value | Code |
|-------|-------|------|
| open invocations (`depth`) | 128 | `E2326` |
| invocations per chain | 4 096 | `E2326` |
| logical heap, peak | 256 MiB default, 1 GiB ceiling | `E2322` |
| emitted tokens | 1 000 000 | `E2324` |
| host calls | 1 000 000 | `E2325` |
| executed steps | 10 000 000 default, 100 000 000 ceiling | `E2321` |
| item expansion rounds | 64 | `E2226` |

The heap counters are three different quantities, and only the first is a
language rule:

| Heap | Owner | Bound | Failure |
|------|-------|-------|---------|
| logical | the chain | `budget(heap_bytes)`: 256 MiB default, 1 GiB ceiling | `E2322` |
| physical | the compiler process | `--macro-memory`: half the memory budget, 256 MiB..4 GiB | `E2335` |
| retained | the expansion memo and query cache | half the memory budget, capped at 512 MiB | eviction, never a diagnostic |

The logical heap is the arena's high-water mark plus the retained output tokens
of the chain, so allocating and releasing memory does not accumulate. The physical heap is a tool guard, not a language budget: `E2335` says the same
program is accepted where the compiler may use more memory, and its note names
`--macro-memory`. When the flag is omitted, the physical cap follows the
resolved `--memory-budget`/`SEAL_MEMORY_BUDGET`/detected budget; explicit
`--macro-memory` pins it for reproducible runs. The retained heap is a cache
policy: the least-recently-used weighted expansion or query result is evicted
under pressure, and a later request recomputes the same tokens, contexts,
diagnostics, and fingerprint.

`--macro-watchdog=<SECONDS>` starts a timer for the whole compilation. On
expiry it requests cooperative cancellation; the running chain stops at its next
step or host call with `E2326`, and the timer never emits a diagnostic itself.

### 8.1 The expansion cache

The front end stores the result of every invocation it runs in the project's
`seal/cache/expand/`, one file per invocation, so a later command replays it
instead of running the macro again. `seal build`, `seal run`, `seal check`
(including the editor on-save checker), and `seal expand` all name that
directory, so the cache is shared across them. The entry is keyed by the invocation's
identity — the compiled definition, the invoking package's policy, the call
position, the argument and target tokens with their contexts, the module and the
spans — so editing anything the macro read is a different entry, never a stale
hit.

An entry holds only what the run produced: its tokens, where each token came
from, its cost, the declared inputs it read, both fingerprints, and its
diagnostics. It holds no definition identifier, module identifier or call span,
because those name one compilation; a hit rebuilds the record from the
invocation it is answering. A file another compiler build wrote, a file whose
checksum disagrees, an entry whose files this build does not have, and an entry
whose token fingerprint does not match are all misses: the invocation runs, so
the cache can only save work, never change a verdict.

The directory is bounded: when it grows past 512 MiB, entries are removed
oldest-first, and a hit counts as a use. A bare `sealc` invocation has no
directory unless `--macro-cache-dir=<PATH>` or `SEAL_MACRO_CACHE_DIR` names
one; `--no-macro-cache` turns it off for one invocation and
`--macro-cache-size=<MIB>` bounds it. In the project commands,
`SEAL_MACRO_CACHE_DIR` overrides the directory or disables the cache with
`off`, and `seal build --no-cache` turns it off with every other reuse of
earlier work. The directory is owner-only, and deleting it is always safe.

## 9. `@host`

`@host("namespace.op")` declares a host operation: a typed function whose
implementation is provided by the macro runtime instead of by Seal code. The
string is a stable, dotted operation name; it must have at least two non-empty
segments and may contain only ASCII alphanumerics and `_` (`E2302`).

The standard library declares its operations in `std::supermacro::raw`; the
shape is a function declaration whose name is the operation's Seal-side entry
point:

```text
@host("token.len")
public func token_len(stream: TokenStream) -> usize
```

A host operation is not a macro. It has no budget, no capabilities of its own,
and no helper attributes; the capability is the one its implementation needs,
checked at the call site. The operation name is the ABI: renaming it breaks
compiled macro code, and the runtime's handler table is checked against the
declarations. Host operations are only accepted in the standard library's macro
package; a `@host` declaration elsewhere is rejected by the macro pipeline
(`E2308`).

## 10. `@derive`

`@derive(A, B)` requests generated implementations for a struct, union, or
enum. Each argument is a path that resolves in the macro namespace, and at
least one path is required (`E2302`).

```seal
@derive(Json, Trace)
public struct Point { x: i32, y: i32 }
```

The standard library provides `Clone`, `Copy`, `Default`, `PartialEq`, `Eq`,
`PartialOrd`, `Ord`, and `Hash` in `std::derive`. The hosted prelude exports them
in the macro namespace, so a program writes `@derive(Clone, PartialEq)` without
an import. See [`stdlib/derive.md`](stdlib/derive.md) for the generated
implementations, the `@default` helper, generic bounds, and the union rules.

The attribute is combinable: `@derive(Json)` followed by `@derive(Trace)` is
the same request as one group, in source order. It cannot be written on a
field, a variant, a function, an impl, or any other non-type declaration
(`E2317`), because the implementations belong to the declaration being derived.

A group runs after the item's custom attribute, on the declaration the attribute
left behind, and every derive in the group reads that same declaration. Each
derive's output is parsed as items and appended after the target in written
order; the target itself stays in place. The group is bound to the declaration
by span: if the attribute removed it, rebuilt it from parts into a new span, or
emitted it more than once, no single item is the target and the group reports
`E2334` instead of silently disappearing. The target the macro receives has the
`@derive(...)` group itself removed, so re-emitting it does not duplicate the
request.

### 10.1 Helper attributes

A derive declares the attributes it reads with `helper(name)` for a member and
`helper(@name)` for the annotated type. The standard `Default` derive uses
`helper(default)` so an enum can mark its default unit variant with
`@default`:

```seal
@supermacro(form = derive, helper(skip, @rename_all))
func Json(input: DeriveInput) -> Outcome<Items> { ... }
```

A derive group owns the union of every derive's declarations. A written helper
is claimed by the group, removed from the macro's view of the target, and
exposed through `DeriveInput::helpers(MemberRef)` at the member it decorates. A
helper written where its declaration does not cover it is `E2319`; a helper
whose name is also a macro in scope is `E2302` at its declaration; a declared
helper that nothing writes warns with `unused_helper`. A helper is visible only
on targets of a group that declares it: anywhere else it is an unknown
attribute (`E2119`).

An attribute macro declares helpers the same way. Before the body runs, the
invocation claims every helper its declaration covers, removes those attributes
from the target, and exposes the same group through
`AttributeInput::helpers(MemberRef)`. `MemberRef::Target()` names the annotated
declaration; `Field(index)` and `Variant(index)` name a member. The rules are
the derive rules: a misplaced helper is `E2319`, a helper that collides with a
macro is `E2302`, a declared helper nothing writes warns once, and a helper
written on a target whose macro does not declare it remains `E2119`. A helper
is removed before `decl()` or `target()` sees it, so re-emitting the target
never duplicates it.

## 11. Validation and conflicts

Attribute validation runs over every parsed declaration before `cfg` selection.
An unknown, misplaced, duplicated, or malformed attribute is therefore reported
even when its declaration is inactive and its body would not be lowered.
Signature validation is later and only runs when the harness is built.

For each attribute occurrence, validation checks the name, target, and argument
shape before duplicate handling. The first applicable error is reported for that
occurrence; a valid sibling attribute remains attached. Attribute order is
source order, and duplicate resolution never depends on hash iteration order.

| Situation | Code | Where |
|-----------|------|-------|
| Missing name, missing delimiter, malformed argument list, invalid value syntax | `E1017` | parser |
| Malformed `@cfg` condition | `E1002` / `E2084` | parser |
| Attribute name is not in the registry | `E2119` | HIR |
| Attribute is not allowed on this declaration | `E2120` | HIR |
| Wrong argument count, named key, value kind, or semantic value | `E2121` | HIR |
| Same attribute written twice | `E2122` | HIR |
| Attribute conflicts with a different attribute or legacy modifier | `E2123` | HIR |
| A `@supermacro` declaration is not a free function, has a receiver, or has the wrong number of parameters or generic parameters | `E2300` | HIR |
| A `@supermacro` parameter or return type does not fit its form | `E2301` | HIR |
| A `@supermacro`, `@host`, or `@derive` argument is unknown, repeated, or out of range | `E2302` | HIR |
| `@derive` is written on something other than a struct, union, or enum | `E2317` | HIR |
| The group's target was removed, rebuilt into a new span, or emitted twice | `E2334` | HIR |
| A helper is written where its declaration does not cover it | `E2319` | HIR |
| `@test` or `@bench` entry point has parameters, generics, or a non-unit return | `E8107` | harness |
| `@track_caller` function used as a function pointer | `E3099` | type checking |
| `assert` outside a test or benchmark build | `E8105` | type checking |

The duplicate rule is also the compatibility boundary: `@test` followed by the
legacy `test` word is `E2122` because both spellings produce the same typed
attribute. The first occurrence is kept for the rest of name resolution, but the
declaration is not accepted while the diagnostic is present. The same rule
applies to `@bench`/`bench`, `@cfg`/`cfg`, and `@deprecated`/`deprecated`.

Malformed syntax recovers at the declaration boundary. An attribute that is
missing its name or closing parenthesis must not consume the following `func`,
`struct`, or other declaration.

## 12. Compatibility and current limits

The following legacy spellings remain accepted:

- `test func` is a word-only alias for `@test`;
- `bench func` is an alias for `@bench`;
- `cfg(...)` is an alias for `@cfg(...)`;
- `deprecated(...)` is an alias for `@deprecated(...)`.

Both spellings have the same target, gate, signature, harness entry, and
diagnostics. New code should use the attribute spelling. Removing the aliases
belongs to a future edition, not to this language version.

`@derive` is an expanding attribute, not an inert one. The registry records it
with `AttributePhase::Expand`, a combinable duplicate policy, and a structured
argument list, without changing the parsing of ordinary attributes. Until the
derive pass is active, a `@derive` group is validated and stored but does not
synthesize implementations; an unknown derive name, by contrast, is reported
when the derive pass resolves it, never silently ignored.

The current limits are:

- codegen attributes such as `noalias` and `noreturn`, and user-defined or
  qualified attributes (`@tool::name`) are not registered;
- attribute imports, reflection, and run-time metadata are not implemented;
- attributes on parameters, statements, and expressions are not part of the
  grammar.

An unknown name is a hard error rather than a warning or a no-op, so a
misspelled annotation cannot silently disappear.

## 13. Adding a compiler-owned attribute

The registry is the source of truth for the name, targets, argument shape,
duplicate policy, configuration gate, processing phase, and typed lowering. A
new inert attribute adds its metadata and lowering to `seal-attributes`, its
`AttributeKind` variant, and its `BUILTIN_ATTRIBUTES` entry. An attribute whose
arguments need nested calls, per-argument diagnostics, or a typed payload uses
`ArgumentSpec::Structured` and reports every offending argument at its own span
instead of the first one at the attribute's span. HIR validates every
parsed declaration and stores the typed result; consumers read that result
instead of re-parsing the source.

An expanding attribute such as `@derive` needs an expansion phase after item
collection, a per-derive registry, name resolution in the declaring module, and
provenance spans for every synthesized item. `AttributePhase::Expand` marks
those entries, and the payload is validated once and stored on the declaration
so the expansion phase consumes it without re-parsing the source. The architectural extension point is documented in
[`../architecture.md`](../architecture.md#extension-points).

Attributes are compile-time metadata only. A new attribute must not add
allocation, layout, ABI, drop order, borrow-check, MIR, const-eval, or
run-time behavior without an explicit design and specification change.

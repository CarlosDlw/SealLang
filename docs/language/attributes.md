# Declaration attributes

Status: implemented in the current language version. The built-in registry
contains `@test`, `@bench`, `@cfg(...)`, `@deprecated(...)`, and
`@track_caller`.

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
not a reserved word, so `test`, `bench`, `cfg`, and `deprecated` remain valid
names away from an attribute prefix. The `@` in a pattern is still the binding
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
@name(positional, key: value, path::to::Value, 1, true,)
```

Arguments are comma-separated and may be positional or named. A value is a
string, integer, boolean, or `::` path. A trailing comma is accepted. Nested
argument lists, arbitrary expressions, and negative, floating, character, and C
string literals are syntax errors (`E1017`).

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

## 8. Validation and conflicts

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

## 9. Compatibility and current limits

The following legacy spellings remain accepted:

- `test func` is a word-only alias for `@test`;
- `bench func` is an alias for `@bench`;
- `cfg(...)` is an alias for `@cfg(...)`;
- `deprecated(...)` is an alias for `@deprecated(...)`.

Both spellings have the same target, gate, signature, harness entry, and
diagnostics. New code should use the attribute spelling. Removing the aliases
belongs to a future edition, not to this language version.

`@derive` is intentionally not registered yet: it is an expanding attribute,
not an inert one. The registry already carries an `AttributePhase` field with
`Inert` and `Expand`; `@derive` will add an `Expand` entry and a per-derive
registry without changing ordinary attribute parsing or target validation. The
current tree does not accept `@derive` and does not synthesize implementations,
so a misspelled or unsupported derive remains a hard `E2119` error rather than a
silent no-op.

The current limits are:

- `@derive`, codegen attributes such as `noalias` and `noreturn`, and
  user-defined or qualified attributes (`@tool::name`) are not registered;
- attribute imports, reflection, and run-time metadata are not implemented;
- attributes on parameters, statements, and expressions are not part of the
  grammar.

An unknown name is a hard error rather than a warning or a no-op, so a
misspelled annotation cannot silently disappear.

## 10. Adding a compiler-owned attribute

The registry is the source of truth for the name, targets, argument shape,
duplicate policy, configuration gate, processing phase, and typed lowering. A
new inert attribute adds its metadata and lowering to `seal-attributes`, its
`AttributeKind` variant, and its `BUILTIN_ATTRIBUTES` entry. HIR validates every
parsed declaration and stores the typed result; consumers read that result
instead of re-parsing the source.

An expanding attribute such as `@derive` needs an expansion phase after item
collection, a per-derive registry, name resolution in the declaring module, and
provenance spans for every synthesized item. `AttributePhase::Expand` reserves
that phase; the current tree deliberately adds no derive stub or partial
expansion. The architectural extension point is documented in
[`../architecture.md`](../architecture.md#extension-points).

Attributes are compile-time metadata only. A new attribute must not add
allocation, layout, ABI, drop order, borrow-check, MIR, const-eval, or
run-time behavior without an explicit design and specification change.

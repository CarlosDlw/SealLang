# Declaration attributes

Status: implemented in the current language version; `@test` is the only
built-in attribute.

An attribute is compiler-owned metadata written in a declaration prefix. It
does not allocate storage, change layout, or add run-time metadata.
The parser records the syntax, the attribute registry validates it, and HIR
stores the typed result. The current registry contains one attribute, `@test`,
which marks a free function as a test harness entry point.

The normative grammar is [`G51`](../spec/grammar.md), the target and validation
rules are [`S78`](../spec/static-semantics.md), and the test harness contract is
described in [`testing.md`](testing.md).

## 1. Writing an attribute

The canonical test declaration is:

```seal
@test
func doubles_two() {
  assert(2 * 2 == 4);
}
```

An attribute starts with `@`, followed by one identifier. The attribute name is
not a reserved word, so `test` remains a valid function, local, or variant name
away from an attribute prefix. The `@` in a pattern is still the binding token:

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

The canonical style puts `@test` first. Documentation comments must come before
the whole prefix; a comment written between an attribute and the declaration
does not become that declaration's documentation.

Attributes may be written on a module declaration, import, item, named field,
variant, trait method, impl method, or extern member. That is syntax, not a
promise that every attribute is meaningful on every target: the registry
restricts each name to its allowed targets.

### Argument syntax

The parser also accepts this shape for a future registered attribute:

```text
@name
@name(positional, key: value, path::to::Value, 1, true,)
```

Arguments are comma-separated and may be positional or named. A value is a
string, integer, boolean, or `::` path. A trailing comma is accepted. Nested
argument lists, arbitrary expressions, and negative, floating, character, and C
string literals are syntax errors (`E1017`).

Argument syntax does not make an attribute available. The current registry has
no attribute that accepts arguments. In particular, `@test` is word-only:
`@test()` and `@test(any)` are `E2121`, and `@test` must be written without
parentheses.

## 2. Targets

The only built-in attribute is accepted on one target:

| Declaration | `@test` |
|-------------|---------|
| Free function | accepted; the function is a test entry point |
| Module declaration | `E2120` |
| Import | `E2120` |
| Impl method or associated function | `E2120` |
| Trait method | `E2120` |
| Struct, union, enum, or type alias | `E2120` |
| Opaque external type | `E2120` |
| Named field | `E2120` |
| Enum variant | `E2120` |
| Trait, impl block, or extern block | `E2120` |
| Constant or static | `E2120` |
| Extern function or extern static | `E2120` |

Positional tuple and tuple-variant fields have no attribute slot; attributes
belong on named declarations. `@test` does not make an impl method or an
associated function callable by the harness. It always means a free function.

## 3. Validation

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
| Attribute name is not in the registry | `E2119` | HIR |
| Attribute is not allowed on this declaration | `E2120` | HIR |
| Wrong argument count, named key, or value kind | `E2121` | HIR |
| Same attribute written twice | `E2122` | HIR |
| `@test` combined with `bench` | `E2123` | HIR |
| `@test` entry point has parameters, generics, or a non-unit return | `E8107` | harness |
| `assert` outside a test or benchmark build | `E8105` | type checking |

The duplicate rule is also the compatibility boundary: `@test` followed by the
legacy `test` word is `E2122` because both spellings produce the same typed
attribute. The first occurrence is kept for the rest of name resolution, but the
declaration is not accepted while the diagnostic is present.

Malformed syntax recovers at the declaration boundary. An attribute that is
missing its name or closing parenthesis must not consume the following `func`,
`struct`, or other declaration.

## 4. Test entry points

An `@test` function is compiled and run only in a test build. It is absent from
normal builds before type checking or code generation, so a normal build does
not reject an `assert` or a test-only helper in its body. Its attribute syntax
is still validated before the configuration removes it.

The harness contract is the existing test contract:

- the function is a free function;
- it has no generic parameters;
- it has no parameters;
- it returns `()`.

A violation is `E8107`. In a test build the harness may call the function even
when the source gives it `public` or `internal` visibility. It is still omitted
from the public API and from normal-build exports. Its printed name uses the
module path, for example `math::module_tests_are_discovered`.

An explicit `cfg(...)` on the same declaration still applies, so both gates must
be satisfied:

```seal
@test
cfg(feature("slow-tests"))
func expensive_test() {
  assert(true);
}
```

A dependency compiled by an integration test keeps its own configuration. The
dependent's `cfg(test)` does not turn on the dependency's test functions. The
full runner and target rules are in [`testing.md`](testing.md).

## 5. Compatibility and current limits

The word `test` at the start of a declaration prefix remains a word-only
compatibility alias for `@test`:

```seal
test func legacy_test() {}
```

The parser normalizes the alias into the same attribute node. Both spellings
have the same target, gate, signature, harness entry, and diagnostics. The alias
does not accept an argument list, is not a general modifier, and is an ordinary
identifier everywhere else. New code should use `@test`; removing the alias
belongs to a future edition, not to this language version.

`bench func` remains a modifier and keeps its `cfg(bench)` behavior. `@bench` is
not implemented. The same is true of every other name:

- `@derive`, `@bench`, and `@deprecated` are unknown attributes (`E2119`);
- `deprecated(...)` is a modifier, not `@deprecated`;
- codegen attributes such as `noalias` and `noreturn` are not source attributes;
- user-defined attributes, qualified names such as `@tool::name`, attribute
  imports, reflection, and runtime metadata are not implemented;
- `@derive` expansion and generated implementations are not implemented.

An unknown name is a hard error rather than a warning or a no-op, so a
misspelled annotation cannot silently disappear.

## 6. Adding a compiler-owned attribute

The registry is the source of truth for the name, targets, argument shape,
duplicate policy, configuration gate, processing phase, and typed lowering. A
new attribute adds its metadata and lowering to `seal-attributes`, its
`AttributeKind` variant, and its `BUILTIN_ATTRIBUTES` entry. HIR validates every
parsed declaration and stores the typed result; consumers read that result
instead of re-parsing the source.

An expanding attribute such as `@derive` needs its own expansion phase and
provenance policy. `AttributePhase::Expand` is reserved for that future work and
does not create a stub in the current tree. The architectural extension point is
documented in [`../architecture.md`](../architecture.md#extension-points).

Attributes are compile-time metadata only. A new attribute must not add
allocation, layout, ABI, drop order, borrow-check, MIR, const-eval, or
run-time behavior without an explicit design and specification change.

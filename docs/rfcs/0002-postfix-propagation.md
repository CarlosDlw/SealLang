# RFC 0002: Postfix propagation

- Status: Implemented
- Implementation: complete
- Date: 2026-11-24
- Supersedes: none
- Superseded by: none

## Summary

Seal gains `value?`, a postfix operator that propagates the failure of an
`Option` or `Result` carrier and evaluates to its success payload. Propagation
is defined by two compiler-owned traits, `Try<Output, Residual>` and
`FromResidual<Residual>`, plus the compiler-owned `ControlFlow` enum. The
standard library supplies canonical `Option` and `Result` implementations and
the explicit `ok_or`, `map_err`, and `ok` conversions. There is no implicit
error conversion.

## Motivation

Before this change, fallible code had to spell every early return:

```seal
func doubled(value: i32) -> Result<i32, i32> {
  let parsed = match parse(value) {
    Result::Ok(inner) => inner,
    Result::Err(error) => {
      return Result::Err(error);
    }
  };
  Result::Ok(parsed * 2)
}
```

The success path is buried under a repeated match and return. The error path is
easy to get wrong when a resource-owning local is live, and nesting several
fallible steps repeats the same boilerplate at every level. The language needed
one expression that moves the carrier once, takes the success payload, and
returns the failure through the ordinary scope-exit rules.

## Guide-level explanation

`?` follows a carrier expression and binds at the postfix precedence level. Its
result is the carrier's success payload:

```seal
func parse(value: i32) -> Result<i32, i32> {
  if value < 0 {
    Result::Err(value)
  } else {
    Result::Ok(value)
  }
}

func doubled(value: i32) -> Result<i32, i32> {
  let inner = parse(value)?;
  Result::Ok(inner * 2)
}
```

`Option` propagates into another `Option`; `Result<T, E>` propagates into a
`Result<U, E>` with the same error type. Changing the error type is explicit:

```seal
func required(value: Option<i32>) -> Result<i32, i32> {
  let number = value.ok_or(9)?;
  Result::Ok(number)
}

func widened(value: i32) -> Result<i32, i64> {
  let number = parse(value).map_err(|code| code as i64)?;
  Result::Ok(number)
}

func optional(value: Result<i32, i32>) -> Option<i32> {
  value.ok()
}
```

A direct `Option?` in a `Result` function is rejected; the diagnostic points at
`ok_or`. A direct `Result?` with a different error type is rejected; the
diagnostic points at `map_err`. No conversion is inferred from the destination.

`?` is not a `main`, test, or benchmark return path. Move the fallible work into
a helper that returns the carrier. A constant context cannot use `?`. Inside a
closure, `?` returns from the closure, not from the enclosing function.

## Reference-level explanation

### Grammar and syntax

`?` is a postfix suffix. `value?.field` is `(value?).field`, `value? + 1` is
`(value?) + 1`, and `value??` is `(value?)?`. The parser records the operand and
the question-mark span. `?` in a type or pattern still means `?Sized` or a
pattern error as before.

### Protocol

```text
Try<Output, Residual> {
  func branch(self: Self) -> ControlFlow<Residual, Output>;
}

FromResidual<Residual> {
  func from_residual(residual: Residual) -> Self;
}

enum ControlFlow<B, C> {
  Break(B),
  Continue(C),
}
```

`Try`, `FromResidual`, and `ControlFlow` are compiler-owned. Declaring a trait
with either trait name is `E2066`; declaring `ControlFlow` is `E2118`. A carrier
has exactly one `Try` implementation; a second implementation for a self type
that unifies with the first is `E2117`, even when the output or residual differs.
`FromResidual` may have one implementation per residual type.

### Selection and typing

For `carrier?`:

1. The carrier type `C` must select one visible `Try<O, R>` implementation or
   bound. None is `E3111`; more than one is `E3115`.
2. The destination type `D` is the return type of the innermost function,
   closure, or trait default body. `D` must implement `FromResidual<R>`.
   Otherwise the expression is `E3112`.
3. The expression has type `O`.

The destination is not chosen from an expected type at the expression. A
carrier whose output, residual, or destination is still an inference variable
after selection is `E3116`. A closure whose return type is still an inference
variable is `E3114`; the checker does not invent a carrier for it.

A generic carrier or destination stays symbolic until monomorphization. The
symbolic calls are substituted with direct `Try` and `FromResidual` calls for
each concrete instance; no unresolved protocol call reaches MIR or code
generation.

### Canonical carriers

The standard library declares these markers in `core::try_residual`
(`std::try_residual` re-exports the module):

```text
enum OptionResidual { Missing }
enum ResultResidual<E> { Err(E) }
```

`Option<T>` implements `Try<T, OptionResidual>` and
`FromResidual<OptionResidual>`; `Result<T, E>` implements
`Try<T, ResultResidual<E>>` and `FromResidual<ResultResidual<E>>`. The markers
are ordinary enums. There is no `Residual` trait, no generic associated type,
and no never type. A context-capturing carrier defines its own payload-bearing
marker.

The explicit conversion methods are inherent:

```text
Option<T>::ok_or<E>(self, error: E) -> Result<T, E>
Result<T, E>::map_err<F, G: Fn(E) -> F>(self, f: G) -> Result<T, F>
Result<T, E>::ok(self) -> Option<T>
```

`ok_or` supplies the error for `Option::None`; `map_err` runs only for
`Result::Err`; `ok` discards the error. All three move the receiver.

### Evaluation, moves, and drops

The operand is evaluated once and moved into `branch`. The result is an ordinary
`ControlFlow` value. `Continue` moves its payload into the `?` result. `Break`
moves the residual into `from_residual` and returns the destination value from
the innermost function or closure. The branch call happens before conversion,
and the conversion happens exactly once.

The early return follows ordinary return rules: every live local in the exited
scope is dropped exactly once, in reverse declaration order, and the moved
operand is not dropped again. A partially moved carrier follows the existing
move rules. A closure owns its exit path, so a propagated failure there drops
the closure's scope and leaves the enclosing function running.

### Constant and entry-point rules

`?` is rejected in a constant initializer and in a `const func` body (`E3113`).
It is also rejected as a `main`, `test func`, or `bench func` return path
(`E3112`) because those entry points have no supported destination carrier. The
helper pattern is the supported form.

### Diagnostics

| Code | Meaning |
|---|---|
| `E2066` | A user declaration uses the reserved `Try` or `FromResidual` name |
| `E2117` | A self type has more than one `Try` implementation |
| `E2118` | A user declaration uses the reserved `ControlFlow` name |
| `E3111` | The carrier has no visible `Try` implementation |
| `E3112` | The destination has no `FromResidual` for the exact residual |
| `E3113` | `?` appears in a constant context |
| `E3114` | The closure result is unresolved at `?` |
| `E3115` | More than one `Try` or `FromResidual` candidate applies |
| `E3116` | The result of `?` still contains inference variables |

### Layout, ABI, and tooling

`ControlFlow` is an ordinary tagged enum with the language layout algorithm. The
carrier and destination keep their existing layout; `?` adds no field, global,
or runtime type metadata. It emits no allocation, panic, or vtable call. A
concrete protocol call uses the normal internal ABI; a generic one is substituted
before code generation, and a `dyn` protocol call is not introduced.

The public API and documentation tools see the canonical residual enums and the
three conversion methods as ordinary public items. The stdlib digest changes
because the sources and the core manifest change.

## Drawbacks

- `?` is new syntax and a new concept. Users must learn carrier selection,
  destination selection, and the explicit conversions.
- One `Try` implementation per self type is restrictive. A type with two useful
  propagation modes needs a newtype.
- There is no implicit `From` conversion. Changing an error type requires
  `map_err` or a destination-specific `FromResidual` implementation.
- The protocol adds two reserved trait names and one reserved type name to every
  package.
- A closure that returns a carrier needs a declared or otherwise fixed return
  type before it can use `?`.
- The stdlib gains three methods and two marker types that must remain
  documented and stable.

## Rationale and alternatives

### Chosen design

A carrier describes its own failure with `branch`, returning an ordinary
`ControlFlow<Residual, Output>`. A destination describes how a residual becomes
itself with `from_residual`. The residual is an ordinary marker type, so
context can be carried without a never type or a generic-associated type.
Conversion stays visible at the call site.

### Alternative: Rust `Try` v2 with `Residual` and `TryType`

This requires generic associated types, the never type, and a residual trait.
Seal does not have those features, and adding them for one operator would
enlarge the type system more than the operator itself.

### Alternative: a full carrier as the residual

`Result<!, E>` and `Option<!>` would make signatures unreadable and expose the
never type. Marker types preserve the error without a hole.

### Alternative: implicit `From` conversion inside `FromResidual for Result`

This hides a user-visible conversion and makes inference and coherence harder.
The explicit `map_err`, `ok_or`, and `ok` methods keep the conversion at the call
site and make the diagnostic actionable.

### Alternative: multiple `Try` implementations per carrier

Choosing an output or residual from context would make `?` ambiguous and couple
the expression to later inference. A newtype is the explicit alternative.

### Alternative: do nothing

Without `?`, every fallible step repeats a match and early return, and nested
fallible code grows quadratically in boilerplate. The language already has
`Option` and `Result`; leaving them without a propagation form keeps the most
common error-handling shape unnecessarily verbose.

## Prior art

Rust's `?` established the postfix propagation shape and the `Try`/`FromResidual`
split. Rust's v2 design uses a `Residual` trait and generic associated types;
Seal adopts the split and rejects the machinery it cannot express. Swift uses
`try` as a prefix marker with `throws` in the signature, which makes propagation
a function-effect declaration rather than a carrier protocol. Kotlin and C# use
exceptions, which require unwinding or a runtime mechanism Seal deliberately
does not have. The postfix form transfers from Rust; the marker residual and the
explicit conversion rule are Seal-specific.

## Unresolved questions

None blocking. The following are deliberately outside this RFC and do not change
the accepted shape:

- try blocks and output construction;
- `?` on `ControlFlow` or `Poll`;
- `main` returning a carrier;
- automatic reference or `dyn Try` carriers;
- iterator adapters built on the protocol.

## Edition and deprecation impact

No new edition is required. `?` is additive syntax and is active in edition
`2026`, the current edition. Existing programs that do not use the suffix keep
their behavior. `Try`, `FromResidual`, and `ControlFlow` are reserved in the
edition 2026 contract; a program that declared one of those names was already
invalid under the reserved-name rules introduced with the protocol. No item is
deprecated.

## Compatibility and migration

Source compatibility: the operator is new, so existing source compiles without
changes. A program that wants propagation adds `?` and, when the error type
changes, one explicit conversion. There is no silent rewrite and no edition
switch.

Manifest, lockfile, and plan compatibility are unchanged. The standard-library
digest changes because `core` gains `try_residual.sl`, `option.sl`, `result.sl`,
and the exposed module list change. A build cache keyed by the digest is
invalidated as for any stdlib change. Rollback is a source edit: replace `?`
with the equivalent match and early return, or revert the stdlib digest and
sources together.

## Security and safety

`?` introduces no `unsafe`, no filesystem, network, process, or secret access,
and no new external input. The safe-code guarantees are unchanged: the operand
is moved once, the residual is moved once, and the early return follows the
existing drop and borrow rules. The checker rejects a destination without the
exact conversion rather than guessing one, and it never reads an uninitialized
carrier or drops a moved value. The feature adds no runtime state that an
attacker can control.

## Testing and acceptance

| Concern | Evidence |
|---|---|
| Parse precedence, nesting, span | `crates/parser/src/tests/exprs.rs::{postfix_question_parses_and_keeps_its_span,repeated_question_suffixes_nest}` |
| HIR protocol shape and coherence | `crates/hir/src/tests/try_protocol.rs` |
| Concrete, generic, closure, const, and destination errors | `crates/typeck/src/tests/try_expr.rs` |
| MIR branch, switch, conversion, early return, drops | `crates/mir/src/tests/try_expr.rs` |
| Borrows, moves, loops, nested scopes | `crates/borrowck/src/tests/try_expr.rs` |
| Generic instance resolution | `crates/mono/src/tests/protocols.rs::generic_propagation_selects_direct_protocol_calls_per_instance` |
| Codegen calls, switch, O0/O2, no runtime helpers | `crates/codegen/tests/try_operator.rs`; `crates/codegen/src/tests/try_expr.rs` |
| Canonical core and std behavior | `crates/cli/tests/stdlib_cli.rs::both_standard_library_examples_run_and_test` |
| Example and acceptance | `crates/driver/tests/examples.rs::try_operator_example_runs_at_both_optimization_levels`; `crates/cli/tests/acceptance.rs::the_try_operator_example_builds_and_runs_in_a_project` |
| Public narrative and rules | `docs/language/stdlib/propagation.md`; `docs/spec/static-semantics.md` S75; `docs/spec/dynamic-semantics.md` D36 |

Negative cases include a missing `Try`, a missing `FromResidual`, two `Try`
candidates, two `FromResidual` candidates, an unresolved result, an unresolved
closure result, constant use, and `?` in `main`, tests, and benchmarks.

## Implementation plan

1. **Syntax and AST.** Postfix `?`, AST node, span, precedence, parser errors.
   Tests: parser expressions. Exit: the node round-trips and `value??` nests.
2. **HIR protocol.** `ControlFlow`, `Try`, `FromResidual`, reserved names,
   signatures, coherence. Tests: HIR protocol. Exit: signatures and `E2117`
   pass.
3. **Type checking.** Carrier and destination selection, conversions, closure
   and const rules, `E3111`–`E3116`. Tests: typeck. Exit: positive and negative
   matrices pass.
4. **MIR lowering.** Branch, switch, residual conversion, early return, moves.
   Tests: MIR. Exit: CFG and drops are observable.
5. **Borrow and drop audit.** Non-`Copy` carriers, loops, nested scopes,
   borrows, monomorphization. Tests: borrowck and mono. Exit: no false positive
   or missed move.
6. **Code generation.** Direct calls, tag switch, no runtime helpers, O0/O2.
   Tests: codegen end-to-end. Exit: behavior and assembly audits pass.
7. **Standard library, examples, docs, acceptance.** Canonical impls,
   conversions, residual markers, example 060, core/std tests, all documents,
   digest, release notes. Tests: CLI stdlib, driver examples, acceptance. Exit:
   every gate is green and the digest verifies.

## Future possibilities

- Try blocks can add a separate output-construction trait; `Try` stays
  propagation-only.
- `ControlFlow` can become an optional carrier with its own marker without
  changing the existing enum.
- A `Poll`-like carrier can add its own marker when async support exists.
- `main` can return a carrier when a termination contract exists; `?` itself
  does not change.
- A future edition may add associated output and residual types with a
  compatibility impl for `Try<O, R>`.
- Iterator adapters can use `Try` plus an explicit output-construction trait
  without widening `?`.

Auto-deref carriers, implicit conversions, and multiple `Try` implementations
per self type remain rejected because they make the destination or conversion
context-dependent.

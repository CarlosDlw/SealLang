# Seal language guide

This directory teaches the language from the user's point of view. Start with
[`overview.md`](overview.md) for the philosophy, goals, and design principles;
the [language specification](../spec/README.md) is the normative definition of
the accepted syntax and behavior. The chapters here explain how to use the
implemented surface correctly, with worked examples and the contracts behind
unsafe operations.

The specification is split into [lexical](../spec/lexical.md),
[grammar](../spec/grammar.md), [static](../spec/static-semantics.md), and
[dynamic](../spec/dynamic-semantics.md) chapters, with a
[conformance matrix](../spec/conformance.md). The guides remain the friendly
on-ramp; when a guide summary and the specification disagree, the specification
wins and the guide is corrected.

## Chapters

| Chapter | Covers |
|---------|--------|
| [`overview.md`](overview.md) | Philosophy, goals, design principles, safe-code guarantees, accepted trade-offs, and the rules for extending the language |
| [`editions.md`](editions.md) | Package-scoped editions, `deprecated(...)` placement, use-site warnings, lint control, API/docs metadata, and removal policy |
| [`attributes.md`](attributes.md) | Compiler-owned declaration attributes: `@test`, `@bench`, `@cfg`, `@deprecated`, `@track_caller`, and `@macro_helper`, their targets and argument rules, legacy aliases, diagnostics, and the expansion point reserved for `@derive` |
| [`copy.md`](copy.md) | Opt-in `Copy` for structs, enums, and unions, generic bounds, fields and variants, `Drop`, references, patterns, loops, statics, and diagnostics |
| [`destructuring.md`](destructuring.md) | Pattern bindings in `let`, `let ... else`, function/method/trait-default/closure parameters and `for`, binding modes, moves and drops, `Self`/alias/generic patterns, custom DST prefixes, editor support, and binding-position diagnostics |
| [`unions.md`](unions.md) | Untagged unions: declaration and field rules, offset-zero layout, active-field analysis, safe and `unsafe` access, writes, moves, borrows, patterns, `Copy`/`Drop`, constants and statics, FFI, and diagnostics |
| [`raw-pointers.md`](raw-pointers.md) | `*raw T` and `*raw mut T`, casts, arithmetic, thin and fat pointees, generic `?Sized` pointees, owned views, `NonNull`, `unsafe`, constants, provenance, diagnostics, and patterns |
| [`sized-bounds.md`](sized-bounds.md) | Default `Sized`, the `?Sized` relaxation, per-instance pointer shapes, storage rules, casts, FFI boundaries, and diagnostics |
| [`dynamically-sized-types.md`](dynamically-sized-types.md) | Custom DSTs: legal trailing unsized fields, the tail set, metadata, layout, structural unsizing, places, drop order, layout queries, raw `len`/`data`, restrictions, and diagnostics |
| [`unsizing.md`](unsizing.md) | Owning unsizing: the compiler-owned `CoerceUnsized` marker, accepted wrappers, structural paths, thin-to-fat rebuilding, moves and copies, constants, diagnostics, and a complete example |
| [`ffi.md`](ffi.md) | Complete guide to C interop: `extern "c"` functions, statics, structs, opaque types, variadics and `c"..."`, function pointers and callbacks, buffers, linking, the safety contract, constant evaluation, diagnostics, and the acceptance matrix |
| [`first-class-functions.md`](first-class-functions.md) | `func` and `unsafe func` types, closures and capture, `move`, `Fn`/`FnMut`/`FnOnce` bounds, coercion, drop and borrow rules, ABI, diagnostics, and limits |
| [`macros.md`](macros.md) | Declarative macros: `macro name -> kind`, matcher fragments, boundaries, and repetitions, template holes and drivers, call positions and the item fixed point, the macro namespace and definition-site resolution, hygiene, generated names with `#name`/`#self`/backticks, generated macros and imports, limits, and the macro diagnostics |
| [`modules.md`](modules.md) | Multi-file packages, module declarations and fragments, absolute imports, visibility, the public API, `cfg` filtering, cycles, and the `--plan` driver |
| [`type-aliases.md`](type-aliases.md) | Transparent aliases, generic substitution and default type arguments, nominal paths, cycles, bounds rejection, cross-package imports and re-exports, and public API rules |
| [`associated-types.md`](associated-types.md) | Trait-declared types chosen per implementation: declarations and bounds, body and header definitions, qualified and shorthand projections, bindings in bounds and trait objects, `?Sized` tails, drop and layout, object safety, diagnostics, and a complete example |
| [`associated-consts.md`](associated-consts.md) | Trait-declared values chosen per implementation: required declarations and defaults, inheritance and overrides, the four read spellings, per-instance evaluation, trait objects, storage, the editor and API surfaces, diagnostics, and a complete example |
| [`deref.md`](deref.md) | The compiler-provided `Deref`/`DerefMut` protocols: `Target`, the `*` operator, method and field/tuple autoderef, reference deref coercions, shared and exclusive access, loans and move rules, `Box` and checked-reference implementations, constants, and diagnostics |
| [`entry-return.md`](entry-return.md) | The entry point's return contract: the `i32` and `()` fast paths, the `EntryReturn` protocol, the `Result` mapping, custom and generic implementations, statuses, and diagnostics |
| [`prelude.md`](prelude.md) | Plan-selected preludes, injected item exports, lookup precedence, opt-out, diagnostics, and versioning |
| [`stdlib/`](stdlib/README.md) | `core`/`std`, `Default`, `Option`/`Result` and their methods, postfix `?` propagation, `ok_or`/`map_err`/`ok`, residual markers, `NonNull`, `drop_in_place`, the `mem` utilities and `mem::forget`, strings, `std::ffi` and C strings, process arguments and environment variables, allocation, `Allocator`, `Box`, `Vec`, the `vec!` and `matches!` macros, the panic and assertion macros, canonical paths, re-exports, moves, and the core/std preludes |
| [`testing.md`](testing.md) | `@test` and `@bench`, implicit `cfg` gating, `assert`/`assert_eq`/`assert_ne`, entry-point rules, unit and integration boundaries, discovery, runner reports, and benchmark measurement |
| [`builtins.md`](builtins.md) | `panic`, `exit`, equality assertions, type-name and type-of queries, size, alignment, field-offset, drop, and value-layout queries, compile-time evaluation, and shadowing |
| [`const.md`](const.md) | `const` values, `static` storage, `const func`, constant methods in inherent impls, trait and destructor restrictions, available operations, diagnostics, and run-time behavior |

## Editions and deprecation

A package selects its compatibility line with `edition` in `seal.toml`; the
current edition is `2026` and it changes no syntax today. Deprecated
declarations stay available and carry `since`, optional `note`, and optional
`replacement` metadata into the public API and `seal doc`. The full guide is
[`editions.md`](editions.md); the syntax and placement rules are also in
[`modules.md`](modules.md#deprecation), and the removal policy is in
[`../rfcs/0001-editions-and-deprecation.md`](../rfcs/0001-editions-and-deprecation.md).

## Project guides

The language guide stops at one package. These chapters cover the project layer
that compiles, tests, documents, and publishes packages:

| Chapter | Covers |
|---------|--------|
| [`../project/manifest.md`](../project/manifest.md) | `seal.toml`, members, targets, sources, profiles, features, dependencies, lockfile, and API exposure |
| [`../project/workspaces.md`](../project/workspaces.md) | The package/module/target mental model, small module layouts, multi-app workspaces, shared libraries, source-set rules, integration tests, and selection recipes |
| [`../project/cli.md`](../project/cli.md) | Every `seal` command, selection rules, metadata, doctor, and exit status |
| [`../project/builds.md`](../project/builds.md) | Action graph, content-addressed cache, sandbox, generators, native libraries, tasks, and remote execution |
| [`../project/dependencies.md`](../project/dependencies.md) | Resolution, lockfile v2, vendor, audit, SBOM, and license policy |
| [`../project/registry.md`](../project/registry.md) | Sparse index, TUF, publishing, namespaces, transparency log, and the reference server |
| [`../project/architecture.md`](../project/architecture.md) | How the project, build, registry, test, documentation, and remote layers fit together |
| [`../project/acceptance.md`](../project/acceptance.md) | The acceptance matrix and the command that proves each line |
| [`../project/ide.md`](../project/ide.md) | Completion and signature help: cursor classes, the member walk, and recovery |
| [`../project/ci.md`](../project/ci.md) | The reusable CI workflows, the shared setup action, and the gates each job runs |
| [`../migration.md`](../migration.md) | Moving from `sealc` and single-file programs to `seal` projects |
| [`../rfcs/README.md`](../rfcs/README.md) | The RFC process, edition policy, and deprecation lifecycle |

## Reading conventions

- Code blocks are fragments that show the smallest context needed for the
  rule. The complete programs are the files under [`examples/`](../../examples/)
  and the end-to-end example at the close of each chapter.
- `T`, `U`, and `V` stand for concrete types. `T` must be `Sized` whenever the
  operation stores or advances by whole values.
- `Same` in a method table means the receiver's pointer type, including its
  mutability and pointee.
- Error codes are stable. Run `sealc explain <CODE>` for the long diagnostic.
- The reference documents remain authoritative when a compiler invariant and a
  guide sentence could be read differently:
  [`../types.md`](../types.md), [`../memory-model.md`](../memory-model.md),
  [`../architecture.md`](../architecture.md), and [`../codegen.md`](../codegen.md).

## Example programs

Every chapter points at a runnable file under [`examples/`](../../examples/).
The acceptance suite compiles each numbered example at `-O0` and `-O2`, runs
it, and asserts the documented exit status. Project examples live in
directories next to them and are built and executed by the same suite.

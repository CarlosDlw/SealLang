# Project examples

The numbered `*.sl` files in this directory are single-file programs compiled by
`sealc`. The directories below are complete `seal` projects that exercise the
module, manifest, build, dependency, and target layers. Each one is built and
run by the acceptance suite; copy it to an empty directory before building so
the example stays free of generated artifacts.

| Example | Demonstrates | Program result |
|---------|--------------|----------------|
| [`multi-module/`](multi-module/) | Module declarations, fragments, absolute imports, and package visibility | exits `42` |
| [`workspace/`](workspace/) | Root project, members, default members, path dependency, public API | exits `42` |
| [`type-aliases/`](type-aliases/) | Transparent aliases, cross-package imports, public re-exports, generic and nominal targets | exits `42` |
| [`features/`](features/) | Per-edge features, two instances of one package, `cfg(feature(...))` | exits `3` |
| [`generator/`](generator/) | Generator target, declared inputs/outputs, generated source compilation | exits `42` |
| [`freestanding/`](freestanding/) | `runtime = "none"`, linker script, `_start`, panic trap | exits `42` |
| [`registry/`](registry/) | TUF-verified registry dependency, vendoring, offline build | exits `42` |
| [`deprecation/`](deprecation/) | `deprecated(...)` metadata, a use-site `deprecated` warning, and its replacement | exits `42` |
| [`stdlib/`](stdlib/) | Hosted standard library, prelude, `vec!`/`matches!`, `Option`/`Result` matches, `core::str`, `mem::forget`, and tests | exits `0` |
| [`core-only/`](core-only/) | `stdlib = "core"`, core prelude, same canonical types | exits `0` |

The numbered single-file programs (`examples/NNN_*.sl`) are checked by
`crates/driver/tests/examples.rs`, and the ones with a documented result also
run at `-O0` and `-O2`. [`058_union.sl`](058_union.sl) is the union tour: safe
active-field reads, unsafe punning, field overwrite, a dropless field moved out
through a pattern, a `Copy`-bounded generic union, layout queries, and a
zero-sized field. It exits `0`. [`059_const_methods.sl`](059_const_methods.sl)
is the constant-function tour: an associated `const func`, a `*Self` const
method, a const method calling another, values evaluated at compile time, and
the same methods called at run time. It exits `65`.
[`060_try_operator.sl`](060_try_operator.sl) is the propagation tour: `?` on
`Option` and `Result`, nested propagation, `ok_or`, `map_err`, and `ok`. It
exits `0`. [`061_offset_of.sl`](061_offset_of.sl) is the field-layout tour:
named, nested, tuple, union, constant, and generic `offset_of` queries. It
exits `0`. [`062_needs_drop.sl`](062_needs_drop.sl) is the destructor-query
tour: primitives, pointers, unsized views, aggregates, unions, constants,
generic instantiations, and a destructor that runs after the query. It exits
`0`. [`063_size_of_val.sl`](063_size_of_val.sl) is the value-layout tour:
sized values, slices, strings, trait objects, raw slice pointers, constants,
generic `?Sized` parameters, and empty values. It exits `0`.
[`064_allocator.sl`](064_allocator.sl) is the allocator-backend tour: a
counting allocator, a refusing allocator, generic `A: Allocator` dispatch,
zero-size allocation, explicit deallocation, and failure as a value. It exits
`0`. [`065_global_allocator.sl`](065_global_allocator.sl) is the `Global`
backend tour: a zero-sized allocator, generic dispatch, aligned blocks,
zero-size allocation, and explicit deallocation. It exits `0`.
[`066_test_allocator.sl`](066_test_allocator.sl) is the deterministic-failure
tour: injected failures, live-block accounting, rollback preservation, and
zero-size attempts. It exits `0`.
[`067_default_type_parameters.sl`](067_default_type_parameters.sl) is the
default-argument tour: a defaulted struct, enum, alias, and trait `Self`
default, partial turbofish on a literal and an associated function, and a bare
impl header. It exits `42`.
[`068_box.sl`](068_box.sl) is the owned-box tour: the default `Global` backend,
custom allocators with drop accounting, safe shared and exclusive views,
extraction, destructor order, allocation failure, raw ownership, leak,
zero-sized payloads, raw addresses, nesting, and the default type argument. It
exits `0`. [`069_dst_structs.sl`](069_dst_structs.sl) is the slice-and-`str`
custom-DST tour: a trailing slice field, structural unsizing, a zero-sized
prefix, dynamic size and alignment, static prefix offsets, raw `len`/`data`,
and `drop_in_place` order for elements and opaque string bytes. It exits `0`.
[`070_dst_trait_tail.sl`](070_dst_trait_tail.sl) is the `dyn`-tail custom-DST
tour: one struct type with two concrete vtables, runtime tail offsets,
vtable-dispatched methods and destructors, and drop order through the tail.
It exits `0`. [`071_variant_constructors.sl`](071_variant_constructors.sl) is
the imported-constructor tour: explicit `Some`, `None`, `Ok`, `Err`, and user
enum imports in expressions and patterns. It exits `0`.
[`072_glob_imports.sl`](072_glob_imports.sl) is the glob tour: a module glob,
an enum glob, a local enum, and an explicit import that shadows the glob. It
exits `0`. [`073_associated_types.sl`](073_associated_types.sl) is the
associated-type tour: a trait declaration, a body definition, `Self::` and
qualified projections, a generic body, a trait-object binding, and a default
method that names `Self::Item`. It exits `42`.
[`074_deref.sl`](074_deref.sl) is the dereference tour: a custom `Deref` and
`DerefMut` pair, reads and writes through `*`, method and field autoderef, and a
`*Wrapper`-to-`*Counter` coercion at a call argument. It exits `42`.
[`075_owning_unsizing.sl`](075_owning_unsizing.sl) is the owning-unsizing tour:
an opted-in pointer wrapper, a two-level `Owner<Ptr<T>>` path, array-to-slice
and concrete-to-trait-object terminals, a nested custom DST, drop accounting,
and a `Copy` wrapper that stays usable after conversion. It exits `42`.
[`076_box_dst.sl`](076_box_dst.sl) is the unsized-box tour: an array coerced to
`Box<[T]>`, a custom allocator with element-drop accounting, copied slice
layouts, `Box<str>` string views, a `Box<dyn Trait>` dynamic call, and raw round
trips that preserve slice and string metadata. It exits `42`.
[`077_entry_return.sl`](077_entry_return.sl) is the entry-return tour: `main`
returns `Result`, `?` propagates an error into that carrier, and the core
`EntryReturn` implementation turns `Ok` into status `0` and `Err` into status
`1`. It exits `0`.
[`078_macros.sl`](078_macros.sl) is the expression-macro tour: a capture, a
repetition with a trailing comma, an empty repetition, nested calls, and the
parenthesized splice that keeps the caller's precedence. It exits `45`.
[`079_macro_items.sl`](079_macro_items.sl) is the item-macro tour: a generated
struct and implementation, a generated `@test`, and a generated macro that
produces a function the module calls. It exits `42`.
[`080_macro_hygiene.sl`](080_macro_hygiene.sl) is the hygiene tour: a template
binding beside the caller's, a private helper reached from the definition site,
and a `#name` the caller can use. It exits `46`.
[`081_macro_identifiers.sl`](081_macro_identifiers.sl) is the identifier-template
tour: generated fields, getters, variants, and a method named from a captured
identifier. It exits `42`.
[`082_associated_consts.sl`](082_associated_consts.sl) is the associated-constant
tour: a required constant, a default the implementation inherits, a default that
names an earlier declaration through `Self`, an inherent constant, the `T::`,
`Type::` and qualified `<Type as Trait>::` spellings, and values evaluated per
implementation. It exits `42`.
[`084_const_generics.sl`](084_const_generics.sl) is the const-generics tour: a
`Buffer<const N: usize>` struct, an array field `[u8; N]`, const arguments as
literals and bare paths, a defaulted const parameter, inference, method and
function reads of `N`, and `bool`/`i32` const parameters. It exits `42`.
[`085_const_exprs.sl`](085_const_exprs.sl) is the type-level const-expression
tour: arithmetic, casts, const-function calls, associated constants, qualified
associated constants, defaulted const arguments, inferred `_` growth, and
layouts built from expressions. It exits `42`.
[`083_env.sl`](083_env.sl) is the process-environment tour: the arguments after
the program path, one variable through `var`, the full table through `vars`, and
the `set_var`/`remove_var` round trip. It exits `0`.
[`086_self_receiver_self_type.sl`](086_self_receiver_self_type.sl) is the
receiver-shorthand and concrete-`Self` tour: `self`/`*self`/`*mut self`
receivers, `Self { ... }` and `Self::Variant` construction, `Self::` patterns,
associated constants and functions, and a generic `Self` constructor. It exits
`42`.
[`087_field_init_shorthand.sl`](087_field_init_shorthand.sl) is the field
initializer shorthand tour: `Person { name, age }` in structs, variants,
unions, generic literals, module-qualified literals, nested literals, and
`Self` construction, mixed with explicit initializers. It exits `42`.
[`088_iterator_default_methods.sl`](088_iterator_default_methods.sl) is the
compiler-owned `Iterator` default-method tour: `all`, `any`, `count`, `fold`,
and `for_each` on custom cursors, including empty and exhausted cursors, and
`count` dispatched through `*mut dyn Iterator`. It exits `42`.
[`089_iterator_option_methods.sl`](089_iterator_option_methods.sl) is the
`Option`-returning iterator tour: `find`, `find_map`, `position`, `last`, `nth`,
and `reduce` on custom cursors, non-`Copy` items, a standard-library byte
cursor, and dynamic `last`/`nth` dispatch. It exits `42`.
[`090_numeric_constants.sl`](090_numeric_constants.sl) is the numeric constant
tour: `MIN`, `MAX`, and `BITS` on every numeric primitive, target-width
`isize`/`usize`, exact floating-point bit patterns, C aliases, legacy
`min_value`/`max_value` functions, and constant-generic and array-length use.
It exits `42`.
[`091_numeric_methods.sl`](091_numeric_methods.sl) is the numeric intrinsic
method slice: overflowing addition tuples, big-endian byte arrays and
conversion, signed casts, widening multiplication, ASCII predicates and
in-place uppercase mutation, and the unsafe ASCII conversion. It exits `42`.

[`092_u8_methods.sl`](092_u8_methods.sl) is the extended integer method tour:
wrapping, saturating, overflowing, strict, and unchecked arithmetic; carry and
borrow tuples; bit inspection; byte order and byte arrays; integer roots and
logarithms; ASCII predicates and case conversion; and in-place ASCII mutation.
It exits `42`.

[`093_destructuring.sl`](093_destructuring.sl) is the destructuring bindings
tour: `let` tuple, struct, and reference patterns; `let ... else` success and
failure paths; function, closure, and trait-default parameter patterns;
generic, alias, and `Self` patterns; and a custom DST prefix through a
reference. It exits `42`.

[`094_pattern_boundaries.sl`](094_pattern_boundaries.sl) is the pattern
boundary tour: values with no structural pattern (`str`, `dyn Trait`, function
pointers, closures, and raw pointers) bind as a whole, while a custom DST
reference destructures its prefix and tail. It exits `42`.

```console
$ cp -R examples/multi-module /tmp/multi-module
$ seal run --project /tmp/multi-module
$ echo $?
42
```

`seal new --template compiler` scaffolds the same module layout used by a small
compiler front end (AST, parser, evaluator). The template is the recommended
starting point for a multi-file executable.

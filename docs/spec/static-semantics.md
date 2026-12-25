# Static semantics

This chapter defines which syntactically valid programs are accepted, what
types and names they have, and which static obligations they must satisfy. It
covers name resolution, type formation, typing, ownership and initialization,
borrowing, pattern coverage, `unsafe`, constant evaluation, and C interop.

The detailed type, layout, and ownership tables in [`../types.md`](../types.md)
and [`../memory-model.md`](../memory-model.md) are normative companions. The
rules below are the acceptance contract; the tables are the complete enumerations
those rules refer to.

## Programs, packages, and modules

**S1. Program unit.** A compilation unit is a package. A package contains one or
more source files, each belonging to exactly one module. A file without a
`module` declaration belongs to the package root. A file with
`module a::b;` belongs to `a::b`; parent modules are implicit.

**S2. Module fragments.** Several files may declare the same module. Their items
share one namespace, so two fragments cannot declare the same name in the same
namespace (`E2083`/`E2102`). An empty module is valid.

**S3. Imports.** An import path is absolute. Its first segment is `root`, a
top-level module of the current package, or a dependency alias from the compile
plan. Every middle segment MUST name a module; the last may name a module, an
item, or an enum variant. An enum item may be the penultimate segment, and the
final name is then one of its variants. A group expands to one binding per
item; `as` renames the binding. A glob is a single final segment that imports
the visible names of a module or every variant of an enum. Imports are
file-scoped and are resolved before bodies, so module cycles are legal.

**S4. Import validity.** A missing root is `E2073`, a missing submodule or item
is `E2070`/`E2002`, a module/item ambiguity is `E2074`, two imports binding the
same local name are `E2078`, and an import colliding with an item or submodule
is `E2077`. A variant path whose prefix is not an enum is `E2108`; an unknown
variant is `E2032`. A glob over a non-module, non-enum target is `E2104`, and
several distinct glob candidates for a used name are `E2105`. `E2076` is
retired. An unused import is the `unused_import` warning, not an error.

**S5. Re-exports.** `public use` and `internal use` alias a target through the
declaring module instead of binding a local name. An alias may name a module,
an item, or one enum variant; a variant alias keeps the canonical enum and
variant identity. A glob re-export is `E2107`. Alias chains are resolved to a
fixed point; a cycle is `E2089`. A re-export cannot widen visibility.

**S6. Visibility.** `private` (the default) is visible in the declaring module
and its descendants; `internal` is visible anywhere in the package; `public` is
visible to other packages when the declaring module is exposed by the package
API. Modules themselves are always internal to their package and take no
visibility modifier. Variants inherit their enum's visibility and trait methods
inherit their trait's. A field has its own visibility. A public field whose type
is not public is `E3104`.

**S7. Lookup order.** Unqualified lookup is per namespace and proceeds from the
innermost local scope outward: locals, the current module's items, the file's
explicit imports, the file's glob imports, then the prelude. An explicit import
or module item that shadows a glob wins without a collision. Two distinct glob
candidates for the same used name are `E2105`; candidates that reach the same
canonical target are one candidate. An explicit import that shadows a prelude
name wins without a collision. A name in the wrong namespace is not a candidate:
a type name does not resolve as a value, a module is not a value (`E2086`), and
a trait name is neither a type nor a value (`E2027`).

**S8. Prelude.** A plan may select one prelude module. Its public item exports
and public variant aliases are visible in every file without an import. Modules
are not injected (`E2101`); duplicate prelude names in one namespace are
`E2102`; a prelude cycle is `E2103`. An enum's variants are not injected merely
because the enum is. `implicit-prelude = false` and `--no-prelude` disable
injection.

## Namespaces, scopes, and definitions

**S9. Namespaces.** There are three namespaces: value (functions, constants,
statics, extern functions, extern statics, locals, parameters, captures, and
imported variant bindings), type (structs, enums, opaque types, type parameters,
primitive names, aliases), and trait (traits). An enum's variants are not module
items; an imported variant is a value binding whose canonical definition is the
enum and variant. A name may exist in more than one namespace without
colliding; a duplicate in the same namespace is an error.

**S10. Local scopes.** A `let` inserts its name after its initializer, so the
binding is not visible in its own initializer. `if`/`while`/`for` bodies do not
leak bindings. An `if let` pattern is scoped to its then block and never its
else branch. A `while let` pattern is scoped to the loop body. A `for` pattern
is scoped to the body. A closure body sees its captures under `Res::Capture`,
never as a local of the enclosing body.

**S11. Definitions.** Every declaration has one stable definition identity. A
function owns one body; a trait default owns one body; a constant and a static
own one initializer. Items are unique per module and namespace. Inherent methods
and associated functions share one namespace per type (`E2017`). `self` is only
a receiver name and MUST be the first parameter when present (`E2016`); the
receiver shorthand and its typed equivalent are defined in S22.

**S12. Item constraints.** A `func` has a body; a trait method has a body or
`;`; an `extern` function has no body or generics. `const` is never `mut`;
`static` takes at most one `mut`. A `const` and `static` require both a type and
an initializer. A block-scope `const func` is not a statement (`E1014`).

**S13. Module position.** A module declaration is at most once and first in its
file; imports precede every non-import item. A module declaration takes no
visibility, `bench`, or `deprecation` modifier (`E2079`), and a `@test`
attribute on it is `E2120`. An `impl` and an `extern` block take no deprecation
(`E2079`). An import takes no `private`, `bench`, or `export` (`E2079`), and a
`@test` attribute on it is `E2120`.

## Types

**S14. Type kinds.** The type language contains the primitive scalars, `bool`,
`char`, `str`, shared and exclusive references, raw pointers, tuples, arrays,
slices, trait objects, Seal function pointers, C function signatures behind raw
pointers, nominal structs, enums, and unions, opaque external types, type parameters,
closures, and the internal `Error`/`Infer` types. `()` is the empty tuple. `!`
is the never type and has no type-position spelling in `0.1`. A type alias is
not a type kind of its own: it is a declaration that expands to one of these
kinds (S61–S65).

**S15. Well-formedness.** Every stored value MUST be `Sized`: locals,
parameters, return values, tuple elements, array elements, and enum payloads.
`str`, `[T]`, `dyn Trait`, and a legal custom DST are unsized and appear only
behind a reference or raw pointer. A named `struct` MAY declare exactly one
trailing unsized field; every earlier field MUST be `Sized`, and the tail MUST
be `str`, `[T]` with a sized element, `dyn Trait`, a `?Sized` parameter, or a
nested legal custom DST. The resulting struct is a custom DST (S76). An enum,
union, tuple, array, `extern struct`, and opaque or C-signature tail cannot use
this form. A struct, enum, or union cannot contain itself by value (`E3016`).
An array's total size must fit the target address space (`E3023`). A type
parameter is `Sized` by default. `?Sized` relaxes that requirement; an explicit
`Sized` bound or a `Copy` bound restores it. A relaxed parameter still cannot be
stored by value: only a pointer to it is sized. `const` and `static` require a
`Sized` type (`E3010`, `E3056`, `E3057`).

**S16. References.** `*T` is shared, non-null, non-owning, and `Copy`; `*mut T`
is exclusive, non-null, non-owning, and `Copy`. They never unify. `*str` and
`*[T]` are two-word fat references; `*dyn Trait` is `{ data, vtable }`. A
reference to a custom DST is two words and carries the metadata of its tail,
recursively. A reference's pointee is always live and initialized for the
loan's lifetime. A reference carries the region of its loan, written as `*'a T`
or inferred; the region names the loan and is never part of type identity.

**S17. Raw pointers.** `*raw T` and `*raw mut T` are nullable, `Copy`, `Sized`,
and provenance-carrying. A sized pointee gives one word; `str`, a slice, a trait
object, or a custom DST gives two words. An opaque type and a C function
signature are unsized but give one word. A pointer to a `?Sized` parameter has no fixed shape
until monomorphization substitutes the argument; operations that need the
metadata are rejected before that point (`E3108`). Raw pointers never unify with
references. A mutable raw pointer may be cast to a shared one; the reverse is
not a safe widening. `*raw extern "c" func(...)` is a read-only C function
pointer.

**S18. Nominal and structural aggregates.** A struct, enum, and union are
nominal: their identity is the declaration, not their fields. A tuple is
structural. A struct, enum, or union is `Copy` only with an explicit
`impl Copy` covering the declaration and every field (of every variant); a tuple
is `Copy` exactly when every element is; an array is `Copy` when its element is.
`Copy` and `Drop` are mutually exclusive (`E3068`).

**S19. Type properties.** `Copy`, `Sized`, and `needs_drop` are derived as in
[`../types.md`](../types.md#type-properties). A struct or enum is `Sized` when
every field of every variant is, except that a named struct with a legal
trailing unsized field is a custom DST and is not `Sized`; a union is `Sized`
when every field is; a tuple when every element is; an array when its element
is. A custom DST is never `Copy`; its `needs_drop` includes its declared
destructor, every prefix field, and its tail. A slice derives `needs_drop` from
its element, `str` is `false`, and a trait object is `true` because its vtable
owns the decision. A union's fields are dropless by construction (S68), so a
union's `needs_drop` comes only from its own `Drop`. Every pointer is `Sized`
even when its pointee is not; a pointer whose pointee is a relaxed parameter
has no layout until substitution.

**S20. Equality and layout.** Type equality is identity after interning. Layout
is deterministic: declaration order, natural alignment, no reordering; enum tag
first, then aligned payload; every union field at offset zero; arrays and tuples
as specified in [`../types.md`](../types.md#layout). A custom DST keeps its
prefix offsets static and places the tail at
`round_up(prefix_size, tail_align)`, with complete alignment
`max(prefix_align, tail_align)` and complete size
`round_up(tail_offset + tail_size, align)`. A `dyn` tail takes its size and
alignment from the concrete vtable, so its offset is a runtime value; a slice or
`str` tail has a static alignment. `offset_of` accepts a sized prefix field and
rejects the unsized tail (`E3122`); `size_of` and `align_of` reject a custom DST
(`E3010`), while `size_of_val` and `align_of_val` apply the formula. Layout is
part of the language, not the host C ABI, except for `extern struct`.

**S21. Generic declarations.** A generic declaration introduces type parameters
and const parameters checked once against rigid parameters. Every use
instantiates with concrete arguments and emits one instance per reachable
`(definition, arguments)` pair. A parameter MAY declare a default type argument
with `= Type` or, for a const parameter, a default const argument with
`= literal-or-earlier-const-parameter-or-braced-expression`. Only struct, enum,
union, trait, and type alias declarations MAY declare one; a function, method,
or impl default is `E3119`. A const parameter type MUST be a concrete scalar
(`E3154`), const arguments and array lengths MUST match their declared scalar
type (`E3155`), and a missing const argument is `E3156`; leaving the type input
list is `E3157`. A braced const argument is checked in a constant context with
enclosing const parameters in scope; closed expressions normalize to their
value, while symbolic expressions remain structural and are compared without
algebraic rewriting (`E3001` on a mismatch). A layout query that needs a
concrete value from a symbolic expression is `E3159`, and a symbolic
expression in an impl header is `E3160`. A const parameter declared by an
implementation MUST occur in its self type or its trait arguments; a parameter
that occurs in neither is `E3159`.

Defaults MUST form a suffix: once a parameter has a default, every later
parameter MUST also have one. A default MAY name only earlier parameters of its
own declaration, plus `Self` in a trait; a non-suffix default or a reference to a
later parameter is `E3119`. A type annotation and a written expression turbofish
MUST supply every parameter without a default, and trailing defaults are filled
from the already-resolved arguments. A missing non-default argument is `E2052`
and an extra argument is `E2053`. An expression with no turbofish infers every
argument; a default is never used as an inference fallback.

A default is lowered once in the declaration's generic scope. An expansion
cycle is `E3119` and leaves the parameter with the error type, so its uses do
not repeat the diagnostic. It MUST satisfy the parameter's bounds under the
owner's parameter environment, reported as `E3120` at the declaration. A const
default is checked for scalar type and range in the same scope and may mention
only an earlier const parameter. A trait default that mentions `Self` defers
only its `Sized` obligation to the use, and a trait object cannot expand such a
default (`E3119`). When the declaration is public, every type named by a
default MUST be nameable outside the package; otherwise the declaration is
`E3121`. Private declarations are unaffected.

Bounds are `Sized`, `?Sized`, `Copy`, or trait bounds. A parameter with a `Copy`
bound is sized even when `?Sized` is also written, and an explicit `Sized` bound
wins over `?Sized`. A relaxed parameter's pointer shape and layout are fixed only
in each instance; the generic body is checked against the rigid parameter and
never selects a shape. A runtime body MAY read a const parameter as a scalar
value of its declared type. There is no specialization, `_` const placeholder,
or post-inference defaulting; a computed const expression is part of the
const-expression feature. An associated type is declared by a trait and chosen
per implementation (S79–S86); it is a type, not a parameter, so it is never
written in a declaration's parameter list. See
[`../types.md`](../types.md#inference-and-explicit-arguments).

**S22. `Self` and receiver shorthand.** `Self` is the implementing type in a
trait or impl. It is rejected outside both (`E2059`). A receiver may be written
in the shorthand `self`, `*self`, `*mut self`, `*'a self`, `*mut 'a self`,
`*raw self`, or `*raw mut self`; it denotes exactly `self: Self`, `self: *Self`,
`self: *mut Self`, `self: *'a Self`, `self: *mut 'a Self`, `self: *raw Self`, or
`self: *raw mut Self` with the same receiver kind, region placement, and
validation (`E1002`, `E3148`, `E2016`). A trait receiver uses `Self`, `*Self`, or
`*mut Self` or the shorthand for those forms; an impl receiver names the concrete
self type or uses the shorthand for it.

Inside an impl whose self type names a concrete struct, enum, or union after
alias expansion and generic substitution, `Self` also constructs and matches
that aggregate: `Self { ... }`, `Self::Variant`, `Self::Variant(...)`, and
`Self::Variant { ... }` follow the concrete type's construction and pattern
rules with the impl's type and region arguments. `Self::CONST` and
`Self::func(...)` resolve associated members of the concrete self type, using
the current trait implementation for a non-nominal self type and primitive
associated members for a primitive. A trait default body has no concrete
aggregate, so constructing or pattern-matching `Self` there is `E2128`, while
`Self::CONST` and `Self::func(...)` keep their symbolic trait meaning. `Self`
with explicit type arguments is `E2053`. `Self` in a non-receiver parameter or
return type is allowed only for static dispatch; a bare `Self` there prevents
the trait from being object-safe. A projection rooted at `Self` such as
`Self::Item` is different: it is dispatchable because the trait object binds the
associated type (S84).

## Traits and implementations

**S23. Trait contracts.** A trait declares methods with optional default bodies
and associated types with no body. An impl MUST provide every method without a
default (`E2022`), define every declared associated type exactly once
(`E3126`/`E3124`), provide nothing else (`E2023`/`E3125`), and match the
receiver, parameters, and return type after substitution and normalization
(`E2024`). A default body is checked once with `Self` and the implicit
`Self: Trait` bound; that bound is also what lets a signature-only method name
`Self::Item`.

**S24. Coherence.** A type implements a trait once. An identical header is
`E2021`; overlapping headers are `E2058`; bounds do not make impls disjoint.
The orphan rule is per package: an impl is valid only when the trait or the self
type is local to the package (with the package's declared foreign exceptions).
References are transparent for ownership: `*T` and `*mut T` are local exactly
when `T` is local, including through nested references. Other composite types
do not make a foreign type local. Supertrait cycles are `E2064`.

**S25. Dispatch.** Lookup order is inherent method, type-parameter bound, trait
impl for a concrete type, then the intrinsic catalog. Two equally applicable
trait methods are ambiguous (`E2028`). A qualified call
`<T as Trait<Args>>::method` selects the implementation by the full trait
reference, including its const arguments. A call through a type parameter
records a symbolic trait method for monomorphization. A call through
`*dyn Trait` loads the method from the vtable; it never searches at runtime.

**S26. Object safety.** A trait is usable after `dyn` only when every method has
a `*Self` or `*mut Self` receiver, no `Self` in another parameter or return
type, no generic method parameters, and no associated function. Supertraits must
also be object-safe. The violation is reported when the `dyn` type is formed
(`E2065`), not when the trait is declared.

**S27. Trait-object coercion.** At an expected `*dyn Trait`/`*mut dyn Trait`
type, a thin reference to a concrete `S` coerces when `S` implements `Trait`.
The reference kind is preserved: `*mut S` never coerces to `*dyn Trait`
(`E3047`); reborrow shared explicitly. Coercion copies two words and allocates
nothing.

## Expressions and typing

**S28. Coercions.** Checked types are equal, except that `!` and `Error` coerce
to any type, a thin pointer to a sized concrete value coerces to a trait-object
pointer of the same kind, a function item coerces to a Seal `func` pointer with
the same signature unless it carries `@track_caller` (`E3099`), and an array
reference coerces to a slice reference. A
`*mut T` reborrows as `*T` where a shared receiver is expected. There is no
implicit numeric conversion and no implicit deep copy.

**S29. Literals.** An unsuffixed integer literal defaults to `i32`; an
unsuffixed float defaults to `f64`. The expected numeric type is adopted when
the literal belongs to the same family; a suffix always wins. A literal must fit
its selected type (`E3011`). Boolean, character, string, and C-string literals
have types `bool`, `char`, `*str`, and `*raw u8`.

**S30. Arithmetic.** `+ - * / %` require both operands to have the same integer
or float type. Integer arithmetic wraps in two's complement, with no overflow
check. Division or remainder by zero panics, as does `MIN / -1` for signed
integers. Shift amounts are masked to the operand width. Unary `-` accepts a
signed integer or float and wraps for the minimum signed value; it is rejected
for unsigned integers. `!` requires `bool`; `~` requires an integer. Bitwise
operators require integers.

**S31. Comparisons and logic.** `==`/`!=` follow the structural equality table
in [`../types.md`](../types.md#equality); references, trait objects, function
pointers, and closures are not comparable. Ordering is defined for numeric
scalars and `char`; floats follow IEEE ordering, and `bool` has no ordering.
`&&`/`||` require `bool` and short-circuit. Conditions of `if` and `while`
require `bool`; there is no truthiness.

**S32. Places and assignment.** A place is a local, parameter, const, static,
dereference, field, tuple field, index, or a parenthesized place. Assignment
requires a mutable place; a `let` binding is immutable unless `mut`, a `*T`
cannot be written, a `const` place is never writable, and a `static mut` place
requires `unsafe`. A simple assignment evaluates its value before the target
place; a compound assignment or update evaluates the target place once before
the value. The target of `++`/`--` must be a writable numeric or pointer place.

**S33. Calls.** A direct call requires the arguments to match the callee's
parameter types exactly, after inference and coercions. The count must match;
an external variadic call accepts additional arguments of FFI-safe types. A
method call checks the receiver form, then the arguments; an associated function
is called through `Type::name`, not as a method (`E2019`). The qualifier may be
a primitive scalar, in which case the trait implementation is selected by the
canonical primitive type; `c_int` and `size_t` select the same implementation
as `i32` and `usize`. A primitive takes no type arguments (`E2053`). A call to
an `unsafe func` requires an enclosing `unsafe` block.

**S34. Blocks and control flow.** A block's value is its tail expression, or
`()` if there is none. `return` has the function's return type; `break` and
`continue` have type `!`; `if` branches unify to one type, with `!` coercing. An
`if` without `else` has type `()`. `match` arms unify similarly. Divergence does
not make later statements unreachable for type checking.

**S35. Struct and enum construction.** A struct literal MUST initialize every
field exactly once; unknown, missing, and duplicate fields are
`E2006`–`E2009`. A bare field initializer `field` is equivalent to
`field: field`: it evaluates one path value in source order and uses the same
name resolution, type checking, and diagnostics as the explicit form. A
positional variant receives exactly one argument per field in
declaration order (`E2038`). Field visibility is checked at the literal. A
unit variant is a path value; a named or positional variant is constructed with
the corresponding literal/call form. Inside an impl of a concrete aggregate,
`Self { ... }` and `Self::Variant...` name the same constructor as the written
self type with the impl's type and region arguments (S22); a trait default or a
non-aggregate self type reports `E2128`, and `Self` outside a trait or impl is
`E2059`.

**S36. Arrays, slices, and indexing.** An array literal's elements unify to one
element type. `[value; N]` requires `value: Copy`, checked even when `N == 0`;
`[]` needs an expected array type (`E3019`). An array type length is a `usize`
literal, visible `const` item or const parameter, or braced constant expression
(`E3155`, `E3158`);
a symbolic length resolves at each concrete instantiation and must fit the
target address space (`E3023`). A symbolic repeat count is legal in a generic
body, and an inferred `_` length takes its value from the expected type or the
argument that types the value.
Built-in indexing requires `usize`, checks constant bounds at compile time
(`E3022`), and runtime bounds before the access. A runtime out-of-bounds index
panics with status 101 and reports the concrete array length for an array
type. A custom
`Index`/`IndexMut` implementation is selected when the base is not an array or
slice. `Index<Key>` fixes the element through its associated type `Output`;
`IndexMut<Key>` extends `Index<Key>` and must be implemented together with it. A
write requires `IndexMut` (`E3054`), while reads use the inherited `Index`
declaration.

**S37. Closures.** A closure's environment holds one field per captured
variable in first-mention order. A default capture is a shared reference for a
read or an exclusive reference for a write; `move` captures the value. The
closure kind is `Fn`, `FnMut`, or `FnOnce` according to its use of captures. A
closure with captures does not coerce to `func` (`E3098`); a capture-free one
does. Calling a closure follows the corresponding `Fn`-family bound.

**S38. Casts.** `value as Type` is accepted only for the numeric pairs and
pointer pairs in [`../types.md`](../types.md#explicit-numeric-casts) and the raw
pointer rules. Numeric casts are infallible, pure, and do not move a non-`Copy`
operand. A cast involving a type parameter is rejected (`E3049`); `bool`,
`char`, enums, aggregates, slices, arrays, tuples, trait objects, `str`, and
`()` have no numeric cast (`E3048`). Pointer-to-integer and integer-to-pointer
casts are only through `usize`/`isize` and never make an address usable as a
checked reference.

## Ownership, initialization, and borrowing

**S39. Ownership.** Every value has exactly one owner. Assignment, argument
passing, and return move unless the type is `Copy`. A moved-from place cannot be
read, assigned, or dropped again. Moving one field or element out of a non-`Copy`
struct or enum leaves the siblings initialized and usable; moving a union field
leaves the union without an active field (S71). Moving the whole aggregate moves
every part. A `Copy` read duplicates bits and leaves the source usable.

**S40. Definite initialization.** Reading a local requires initialization on
every path that reaches the read. Assignments in both branches of an `if` count
only at the join; a diverging branch does not participate. A `while` or `for`
restores the state from before the loop. An uninitialized immutable binding may
be initialized once; reassignment requires `mut`.

**S41. Destruction.** A live owner is dropped exactly once at scope exit, on
`return`, `break`, `continue`, and when overwritten. Locals drop in reverse
declaration order; parameters follow the body's locals; struct fields drop in
declaration order after the struct's destructor; an enum drops only its active
variant; a union runs its own destructor once and never a field's, because
fields are dropless; an array drops elements in increasing index order. A move
transfers the obligation. A custom DST has no automatic value drop because no
unsized value is owned; `core::ptr::drop_in_place` runs its declared destructor
with the fat pointer, then its sized prefix fields in declaration order, then
its tail (slice elements, no `str` elements, a `dyn` vtable slot, or a nested
custom DST's unsized glue). `drop(value)` consumes and drops immediately;
`mem::forget(value)` consumes and deliberately leaks, running nothing. A
`static` is never dropped. A constant cannot drop a value that needs a
destructor (`E4028`).

**S42. Borrowing.** `&place` creates a shared loan of type `*T`; `&mut place`
creates an exclusive loan of type `*mut T`. Shared loans may overlap and allow
reads; an exclusive loan conflicts with every other loan and with reads, writes,
and moves of the same place. A loan's region is inferred from liveness. A
reference may not outlive the storage it borrows. `*mut T` reborrows as `*T` for
a shared receiver.

**S43. Global effects.** A call applies the transitive summaries of the
mutable statics it may read or write. A summarized read conflicts with a live
exclusive loan (`E5011`); a summarized write conflicts with any live loan
(`E5013`). A loan into `static mut` may not escape the function that created it
(`E5012`).

**S44. `Copy` and `Drop`.** A type may implement `Copy` only when every field of
every variant, or every union field, is `Copy` and any type parameter has a
`Copy` bound. A type may
implement `Drop` at most once and only for a nominal aggregate. `Copy` and
`Drop` never hold together. Neither implementation changes layout or ABI.

## Patterns and `match`

**S45. Pattern typing.** A pattern is checked against the scrutinee type. A
pattern appears in a `match` arm, `if let`, `while let`, `for`, `let` or
`let ... else` binding, and function, method, trait-default, or closure
parameter list. A binding introduces a new local; a `@` pattern binds the whole matched value and
then applies the subpattern. Binding modifiers are `mut name`, `ref name`, and
`ref mut name`; any other combination or placement is `E2125`. A literal
pattern must have the scrutinee's type, or a reference to it, because literal
and range patterns dereference every reference layer. A range pattern has two
literals of the same ordered scalar type; an exclusive range's end must be
greater than its start. A string is never a pattern. A reference pattern `&p`
accepts `*T` or `*mut T`, peels exactly one layer with shared access, and gives
the inner pattern shared access; `&mut p` accepts only `*mut T` reached through
exclusive access and gives the inner pattern exclusive access. A reference
pattern applied to a non-reference value is `E2126`, and an exclusive modifier
or `&mut` through a shared or immutable layer is `E2127`. `&` and `&mut` stop
automatic dereferencing at that layer; the inner pattern resumes normal rules.
A struct, tuple, variant, or array pattern follows references structurally
without an explicit dereference; a binding pattern still matches the reference
value itself unless an explicit `&` peels it. `Self` struct and variant patterns
resolve to the concrete self type inside an impl (S22), with the same field,
arity, and coverage rules as the written type; a trait default or non-aggregate
self type reports `E2128`, and `Self` outside a trait or impl is `E2059`. A union
pattern is a named-field pattern with exactly one field (S72). A `match` may have
zero arms; syntax does not reject it and coverage decides whether the scrutinee
type is uninhabited.

**S46. Coverage.** Every `match` is exhaustive (`E3032`) and has no unreachable
arm (`E3033`). A match with zero arms is accepted exactly when its scrutinee
type is uninhabited; for an inhabited type it is non-exhaustive and `E3032`
names an uncovered value. Coverage is computed on the concrete scrutinee type,
with generic fields, array lengths, and slice elements instantiated. Enums and
`bool` are exhaustive once every constructor is covered. Integer ranges
partition the exact width domain, including the full `i128`/`u128` ranges and
the target pointer width for `usize`/`isize`. Character ranges partition the
valid Unicode scalar values and exclude surrogate code points. Or-patterns are
evaluated as structured alternatives without a fixed Cartesian expansion
limit. Floats need a catch-all. Slice patterns partition the runtime length
domain. A guarded arm never contributes coverage. The same coverage engine decides
whether a binding pattern is irrefutable: a `let` without `else` rejects a
refutable pattern with `E3161`, a function or trait-default parameter pattern
with `E3162`, and a closure parameter pattern with `E3163`. A `let ... else`
pattern may be refutable; its `else` block MUST diverge (`E3164`) and binds
neither the pattern's names nor the initializer's bindings. An error type in the
scrutinee or annotation suppresses cascading irrefutability diagnostics.

**S47. Pattern bindings.** Each name is bound once in a pattern (`E2040`); every
alternative of an or-pattern binds the same names with the same types, resolved
binding modes, and mutability (`E2041`). An `@` binding applies to every
alternative of its subpattern. An outer by-value binding of a non-`Copy` value
MUST NOT contain a by-value binding that moves part of the same value (`E2124`).
`mut name` affects only the local's mutability. `ref name` binds a shared `*T`
even for a `Copy` value. `ref mut name` binds `*mut T` and requires exclusive
access at every layer; a shared layer, immutable item, or non-mutable place
rejects it (`E2127`), while an owned temporary may be borrowed mutably for the
arm's lifetime. A guard may read, copy, or shared-borrow any pattern binding and
call shared methods on it, but it MUST NOT move a binding, write through it,
take an exclusive borrow, or consume it by value (`E2045`), because a failed
guard must leave the scrutinee available for the next arm. A `ref` or `ref mut`
binding holds a `Copy` pointer whose value the guard may read or copy; writing
through that pointer or taking an exclusive borrow of the matched place is
rejected (`E2045`), while internal materialization of an exclusive reference
binding's pointer value during the guard is allowed. A failed guard advances to
the next arm, never to another alternative of the same arm, so the guard is
evaluated at most once for the arm that matched. Guards observe the pre-move
state; binding reads lower through the matched source place without
materializing a binding local, and all pattern moves commit only in the
guard-success block.
Matching tests a place in place, so a wildcard, literal, range, or reference
test MUST NOT move the scrutinee. A value scrutinee is materialized once in a
temporary owned by its construct; remaining unmoved data drops once at scope
exit, arm exit, early return, or divergence. A by-value non-`Copy` binding moves
only its bound path, so a moved field is unavailable while sibling fields stay
initialized, and moving the whole value after a partial move is rejected. A
pattern that matches through a reference does not move the pointee: a `Copy`
field or element binds by value, and a non-`Copy` one binds as `*T` when any
reference layer is shared and as `*mut T` only when every layer is exclusive.
That binding local is `Copy`, so a guard may read or copy it without moving the
pointee. A `Drop` aggregate field
cannot move out of the value (`E5014`). An active-field union fact propagates to
a by-value binding and is cleared on a loop or merge that can change it.

A `let` pattern binding is visible only after the initializer (and after the
`else` block when present); the initializer and the `else` block observe the
outer scope. A `let ... else` failure path drops an owned temporary subject
before entering the `else` block while a place subject remains usable there;
the success path binds the pattern names declared with their writability and
binding mode, and the failure path never joins the success path. A `let` without
an initializer accepts only one plain binding (`E3165`) and keeps definite
initialization rules. A function or trait-default parameter pattern is checked
against its parameter type and is an ordinary local binding in the body; a
declaration without a body accepts only a single parameter name or `_`
(`E1021`). A closure parameter pattern is checked after the parameter type is
resolved by annotation, expected signature, or inference (`E3094`), and its
bindings are local to the closure body; a closure parameter pattern cannot write
an unparenthesized top-level or-pattern (`E1023`). Structured parameters keep
one ABI argument per declared parameter; their bindings are not parameters in
the callee's signature.

**S48. Loop patterns.** A `for` pattern over a built-in range, array, or slice
MUST be irrefutable (`E3034`), including its binding modifiers and reference
patterns, using the same coverage check as binding-position patterns; a custom protocol loop may accept a refutable pattern and skip
non-matching items. A `while let` pattern is tested anew every iteration: a
failed match leaves the scrutinee intact and drops a temporary subject once
before exit, while a successful non-`Copy` binding moves only its bound path in
that iteration. Moving a loop-carried path that a later iteration may test is
rejected (`E5005`). A `for` pattern over an owned non-`Copy` array acquires each
element once and moves only the paths it binds; the remaining fields drop once,
and `Copy` or reference elements keep their existing behavior. Reference
patterns and `ref`/`ref mut` bindings follow S45 and S47 in loop patterns:
shared layers reject exclusive access, and a loop-carried reference must not
escape a temporary iteration scrutinee.

## `unsafe`, raw pointers, and C interop

**S49. Unsafe operations.** An `unsafe { ... }` block unlocks exactly: raw
dereference and projection, raw writes and copies, non-wrapping raw pointer
arithmetic and `offset_from`, access to `static mut`, and calls to `unsafe func`.
It does not disable type checking, initialization, moves, borrow checking, or
global effect analysis. An `unsafe func` is a caller contract; its body still
needs its own `unsafe` block for unchecked operations.

**S50. Raw pointer contracts.** A raw access requires a live allocation, an
in-bounds offset, proper alignment, and an initialized value of the pointee type.
`add`/`sub`/`offset` and friends are inbounds and must stay within the allocation
or one past its end; the `wrapping_*` family may compute outside it, but an
access there is undefined. `offset_from` requires one allocation. `copy` allows
overlap; `copy_nonoverlapping` requires disjoint regions. A write through a raw
pointer does not drop the old value. An integer-built pointer has no provenance
and may only be tested, compared, or stored; access through it is outside the
language contract.

**S51. C declarations.** An `extern "c"` function or static is called or read
only in `unsafe`. Its signature uses FFI-safe types: C scalars, `extern struct`,
raw pointers, and opaque `extern type`/`c_void` behind pointers. A Seal struct
without `extern`, a native union, a `bool` field, a zero-sized field, a
reference, a slice, a trait object, or a non-FFI-safe aggregate is rejected at
the boundary (`E3084`/`E3085`). An immutable external static is never written. C storage is
owned and released by C; no Seal drop or allocation is implied across the
boundary.

**S52. C layout.** `extern struct` keeps declaration order and the target C
size, alignment, and field offsets. A nested `extern struct` and an array of
C-safe elements are laid out recursively. `extern type` and `c_void` have no
size, alignment, fields, destructor, or by-value use; they appear only behind a
raw pointer (`E3087`). A C variadic call passes only FFI-safe arguments after
the fixed parameters.

## Constants, statics, and compile-time evaluation

**S53. Constants.** A `const` has no storage: reading it produces a fresh value,
projecting a field reads that part, and `&CONST` materializes a program-lifetime
allocation. A const is always initialized and never writable. Its initializer is
evaluated at compile time and cannot call non-`const` functions, use dynamic
dispatch or a custom protocol, carry `*mut T`, call an external function, read an
external static, or drop a value that needs a destructor. A value dependency
cycle is `E4007`.

**S54. Statics.** A `static` is one allocation for the whole program,
initialized before execution. An immutable static is read-only. A `static mut`
is writable only inside `unsafe`, and a reference into it may not escape the
function that created it (`E5012`). A block-scope static is one allocation per
declaration, shared by every call and monomorphization. A static is never
dropped. A non-`Copy` value cannot be moved out of a static.

**S55. Constant evaluation.** Evaluation is deterministic and bounded. It reads
only source, evaluated values, and the target data model; it never reads the
clock, environment, or host layout. Allocation order, dependency order, step
counting, and diagnostics are deterministic. A reference produced by constant
evaluation names a compiler-owned allocation with an in-allocation offset. An
unknown address (`E4030`), a write (`E4031`), or an invalid read (`E4032`) is
rejected. A reference to a const-frame allocation may not escape (`E4013`).

**S74. Constant methods.** A `const func` may be declared in an inherent `impl`
block. It is an associated function or method with the ordinary inherent
receiver, generic, visibility, `cfg`, `deprecated(...)`, `unsafe`, and body
rules, and its body obeys S53 and S55. A constant context may call it exactly
when it may call a free `const func`: a non-`const` method is `E4011` in an
initializer and `E4018` from a `const func`. Its signature obeys the constant
signature rule, so `*mut T` is `E3062` and a `*mut self` receiver is rejected at
the declaration. A trait declaration does not accept the marker (`E1001`), and
a trait implementation cannot declare a constant method (`E1016`). A destructor
is never constant (`E3069`). At run time a constant method is an ordinary
function: inherent method resolution, monomorphization, code generation, ABI,
and drop behavior are unchanged.

## Deprecation and lint control

**S56. Deprecation metadata.** `deprecated(since: "...", note: "...",
replacement: "...")` marks a function, constant, static, struct, enum, opaque
type, type alias, trait, trait method, inherent method, field, variant, or
extern function or static. `since` is a required semantic version; `note` and
`replacement` are
optional. The metadata is carried in the public API and documentation. A use of
a deprecated declaration warns with the `deprecated` lint at the use site;
uses inside the deprecated declaration itself do not warn. A `cfg`-inactive use
does not warn.

**S57. Lints.** `deprecated` and `unused_import` are individual lints. A lint
has `allow`, `warn`, or `deny` level. Unknown names are `E8112`; `warnings` is
the command-level group for every warning and is not itself a lint name.
`allow` suppresses, `warn` reports, and `deny` turns the diagnostic into an
error. Deny wins over allow when both are supplied for the same lint.

## Diagnostic contract

**S58. Stable codes.** Every rejection has a stable code in its phase range:
`E0xxx` lexical, `E1xxx` syntax, `E2xxx` name resolution and macros, `E3xxx`
type checking, `E4xxx` constant evaluation, `E5xxx` borrow checking, `E6xxx`
code generation, `E7xxx` monomorphization, `E8xxx` driver/project/lint, and
`E9xxx` standard library. Codes are never reused with a different meaning. A
warning is identified by lint name, not by code.

**S59. Spans.** A diagnostic points at the smallest source range that explains
the rejection. The primary span is inside the file being checked; secondary
spans may point at a declaration, an earlier use, or another file. A recovered
tree still has valid spans and IDs, but no recovered program is accepted.

**S60. No safe undefined behavior.** A safe program that satisfies S39–S48 and
S49–S55 has no undefined behavior. Undefined behavior can only be reached
through an unchecked operation whose documented contract is violated; the
contract is part of [`dynamic-semantics.md`](dynamic-semantics.md). A type,
initialization, move, or borrow error is never silently downgraded to a warning.

## Type aliases

**S61. Identity.** A declaration `type Name = Target;` introduces a name in the
type namespace but no new type identity. After substituting its arguments, a use
has the same type, layout, destructor, trait implementations, and ABI as the
written target. An alias never changes a value's ownership or evaluation order.

**S62. Declaration rules.** An alias is a file-scope item. Its name follows the
type-namespace uniqueness rules (S9): a same-name struct, enum, opaque type,
trait, or alias is `E2005` (or `E2083` across module fragments). `public`,
`internal`, `private`, `cfg`, `deprecated(...)`, and declaration attributes have
their ordinary meaning (S6, S56, S78). `@test` and `@bench` are `E2120`, while
`bench`, `export`, and `unsafe` do not apply (`E1001`/`E3071`). The declaration
requires `=` and `;` (`E1002`).

**S63. Expansion and generics.** An alias may declare type and const
parameters and is used with one argument of the matching kind per parameter
unless the parameter has a default; a trailing default is filled, a missing
non-default argument and an extra argument are `E2052`/`E2053`. Lowering
substitutes the arguments into the target with the
same operation used for every generic declaration. An alias default follows
S21: it is part of the declaration, not a later inference step, and a bound on
the alias parameter is still `E2096`. An alias constructor with a written
turbofish fills its trailing defaults; without a turbofish the constructor keeps
ordinary inference (S21). A public alias default is recorded in the API
snapshot: adding a default to an existing parameter is minor, while changing or
removing one is breaking. The target may name a primitive, tuple, reference, raw
pointer, array, slice, function pointer, C signature behind a raw pointer, trait
object, struct, enum, opaque type behind a raw pointer, type parameter, or
another alias. A bound on an alias parameter or a `where` clause on the alias is
`E2096`: a transparent alias has no operations that could enforce it. See
[`../language/type-aliases.md`](../language/type-aliases.md).

**S64. Cycles.** An alias target must have a finite expansion. A reference that
reaches an alias already being expanded is `E2095`, including direct
(`type A = A;`) and mutual (`type A = B; type B = A;`) cycles. An alias that
fails expansion denotes the error type; later uses do not repeat the diagnostic.

**S65. Nominal paths and API.** In a type position a use always expands. In a
constructor, variant path, associated-function path, pattern, or impl header,
the expanded target is used as the nominal type: its fields, variants, methods,
and coherence rules apply. A target that is not a struct or enum in a
nominal-only position is `E2097`. A public alias is part of the package API and
its target must be nameable outside the package; otherwise it is `E3107`, and
the rejected alias does not enter the API snapshot, including through a public
re-export. A public re-export follows S5 and keeps the canonical declaration as
the API target.

**S66. Raw views.** `raw_view(e)` is a builtin unless the name is shadowed by a
user item. It takes exactly one argument and no type arguments (`E2053`,
`E3008`). The argument must have type `*raw T` or `*raw mut T`; any other
source type is `E3109`. The call requires an `unsafe` context (`E3070`). The
result is `*T` for a `*raw T` source and `*mut T` for a `*raw mut T` source;
the source kind is never implicitly converted. The argument is evaluated once.

A sized concrete pointee, `str`, `[T]`, `dyn Trait`, a custom DST, and a named
type parameter are accepted. A parameter is dependent: each instance chooses
the shape, and monomorphization validates the substituted source, loan place,
and result. An instance that resolves to a sized type, `str`, a slice, a trait
object, or a custom DST is accepted; an instance that resolves to an opaque type
or a C function signature is `E3108`. Opaque types, C function signatures, `Never`, the error type, and
unresolved inference in source are `E3109`. The pointee must not be changed by
the operation. A fat result copies the source's length or vtable; the builtin
does not rebuild metadata. The builtin may not appear while a constant is
evaluated (`E4036`).

## Unions

**S67. Declaration.** `union Name { field: Type, ... }` declares a nominal
aggregate in the type namespace, with the same uniqueness, visibility, `cfg`,
`deprecated(...)`, and generic rules as a struct (S9, S21, S56). It declares at
least one field (`E2110`), no variants, and no discriminant. `extern union` is
not a native declaration and is rejected (`E1015`). A union may be the target of
an inherent or trait impl, because it is a nominal aggregate (`E2056` otherwise).

**S68. Fields.** Union fields are named, unique (`E2006`), `Sized` (`E3010`),
and non-recursive by value (`E3016`). Every field type MUST be dropless: a type
that may run a destructor is `E2112`, and a type parameter used as a field MUST
carry a `Copy` bound, which proves it. Field visibility follows the struct
rules.

**S69. Layout.** Every field is at offset zero. The size is the largest field
size rounded up to the strictest field alignment, and the alignment is the
strictest field alignment; a union of zero-sized fields has size 0 and
alignment 1. There is no tag, niche, padding between fields, field reordering,
or target-dependent default.

**S70. Initialization.** A union literal names exactly one field and evaluates
its initializer once (`E2111`); zero fields or several fields is rejected, and
there is no functional-update form. A bare field uses the shorthand from S35. A
literal initializes the union with that field active. A field assignment initializes that field, replaces the stored
value, and makes it the active field; the previous field is not read or dropped.
A whole-union assignment replaces the complete value.

**S71. Active-field proof.** The checker records the proven active field of each
local union. A literal, a field write, a copy of a local with a known fact, a
block or `unsafe` block whose tail establishes the fact, an `if` whose branches
agree, and a `match` whose arms agree establish or preserve a fact. A call, a
function return, a field read through a reference, a `for` item, a closure
capture, and the name of a `const` or `static` erase it. Reading, borrowing, or
moving a field other than the proven one is `E3110` outside `unsafe`; inside
`unsafe`, the access reinterprets the stored bytes. `unsafe` never makes an
uninitialized or moved union readable (`E3011`). An exclusive borrow of the
union erases the fact. A loop keeps a fact only when every path agrees.

**S72. Patterns.** A union pattern names exactly one field and MUST NOT use a
rest (`E2115`); the positional form is a syntax error (`E1011`). Matching reads
the named field: matching a union by value copies or moves according to the
field type, and a move leaves the union without an active field; matching a
union through a reference binds as S47 describes. The pattern obeys S71, so an
unknown union needs `unsafe`, and it is not a runtime test of which field is
active, because there is no tag.

**S73. `Copy`, `Drop`, constants, and FFI.** A union is `Copy` only with
`impl Copy` and only when every field is `Copy` (S44). It may implement `Drop`
once; the destructor runs once for the whole value, a field's destructor never
runs, and moving a field out of a dropping union is `E2114`. A union constant
stores the active field and its value, and a constant read of another field is
`E4037`. A native union is not FFI-safe by value (`E3084`); it crosses a C
boundary behind `*raw` or `*raw mut`.

**S75. Postfix propagation.** For `e?`, the operand type `C` must select exactly
one visible `Try<Output, Residual>` implementation or bound. No implementation
is `E3111`; more than one candidate is `E3115`. The destination type `D` is the
return type of the innermost function, closure, or trait default body, never an
expected type at the expression. `D` must implement `FromResidual<R>` for the
exact residual `R`; otherwise the expression is `E3112`. The expression has type
`Output`, and no implicit `From` conversion is applied. A carrier has one `Try`
implementation (`E2117`), and a destination may select one conversion for each
residual type. An unresolved output, residual, or destination after selection is
`E3116`.

`?` is rejected in a constant initializer or `const func` (`E3113`) and has no
supported destination in an `@test` or `@bench` function (including the legacy
`test func` and `bench func` spellings), or a closure body with an inferred
destination (`E3112`). The process entry point is an ordinary destination: `?`
propagates in `main` exactly when its return type converts the residual, and a
scalar entry reports the ordinary conversion error (`E3112`). A
closure whose return type is still an inference variable is `E3114`; annotate
the closure or constrain its signature. A generic call remains symbolic until
monomorphization, which must substitute the concrete `Try` and `FromResidual`
instances. `Try`, `FromResidual`, and `ControlFlow` are compiler-owned names;
their declarations are `E2066`/`E2118`, and a user-defined `ControlFlow` is not
an additional carrier.

**S76. Custom dynamically sized structs.** A named `struct` MAY declare exactly
one trailing field whose type is unsized; every other field MUST be `Sized`.
The tail MUST be `str`, `[T]` with a sized `T`, `dyn Trait`, a type parameter
declared `?Sized`, or a legal custom DST. An enum variant field, union field,
tuple element, array element, `extern struct` field, opaque type, C signature,
`!`, `Infer`, or `Error` cannot be the tail; a second unsized field or an
unsized interior field is `E3010`. The declaration is checked before bodies.

A pointer to a custom DST is two words. Its metadata is the metadata of the
tail, recursively: `Length` for `str`/slices, `Vtable` for `dyn`, `Dependent`
for a relaxed parameter until substitution, and the nested tail's metadata for a
nested custom DST. A concrete custom DST pointer is never thin or unknown.

Layout uses the static prefix and the metadata-described tail:
`tail_offset = round_up(prefix_size, tail_align)`,
`align = max(prefix_align, tail_align)`, and
`size = round_up(tail_offset + tail_size, align)`. A slice or `str` tail has a
static alignment; a `dyn` tail reads size and alignment from the vtable, so its
offset is a runtime value. `offset_of` accepts a sized prefix field and rejects
the tail (`E3122`); `size_of`/`align_of` reject the type (`E3010`), while
`size_of_val`/`align_of_val` apply the formula. A `?Sized` tail operation that
needs concrete metadata before substitution is `E3108`.

A sized `S<[T; N]>` or `S<Concrete>` may be unsized to `S<[T]>` or
`S<dyn Trait>` only at a pointer boundary. The source and target MUST be the
same struct definition with identical substituted prefix fields; the data
address is unchanged and only metadata is appended. A missing or ambiguous
terminal trait implementation is `E3046`; every other failed structural plan is
`E3047`. No value is copied, allocated, or re-laid-out. A safe array-to-`str`
unsize does not exist; a raw cast MAY reinterpret compatible length metadata as
`str` only when the caller has established the UTF-8 invariant.

A custom DST value is never stored: locals, parameters, returns, `const`,
`static`, enum payloads, union fields, tuple elements, and array elements remain
`Sized` (`E3010`, `E3056`, `E3057`). A prefix field projection is a sized place;
a tail projection keeps the parent metadata and applies the runtime offset. A
borrow of an unsized place is legal only through a dereference or a field of
such a place (`E3024`). Moving or copying the tail is rejected. A custom DST
cannot implement `Copy` (`E3076`); a by-value receiver is `E3010`.

A custom DST has no automatic scope drop because no unsized value is owned.
`core::ptr::drop_in_place<T: ?Sized>` runs its declared destructor with the fat
pointer, then its sized prefix fields in declaration order, then its tail: slice
elements in order, no `str` elements, a `dyn` vtable slot, or a nested custom
DST's unsized glue. A by-value C custom DST and a fat pointer passed to C are
`E3084`. A custom DST value in constant evaluation is `E4027`.

## Variant imports and globs

**S77. Variant constructors, patterns, and glob imports.** A `use` path may end
in one enum variant, either as `Enum::Variant` or as a group member. The enum
item is then the penultimate segment, the final name MUST be one of its
declared variants (`E2032`), and the prefix MUST be an enum rather than a
struct, union, trait, function, constant, or type alias (`E2108`; a type alias
is `E2097`). A variant inherits its enum's visibility: an inaccessible enum is
`E2072`, and a public enum in a non-exposed module is `E2080`. Importing a
variant does not import the enum type, its methods, or its associated
functions. The local name is the variant name or its alias and follows the
ordinary duplicate, module-item, and submodule collision rules.

A module glob imports every visible top-level item, item or variant alias, and
reachable child module of its target. An enum glob imports every variant in
declaration order and does not import the enum type. A glob over any other
target is `E2104`. A glob is legal only as the final segment, never inside a
group, before another segment, or with an alias. Globs silently skip names that
are not visible from the importing file; they never widen visibility or leak a
private or internal target across a package boundary. An empty module or enum
is a legal glob with no candidates.

Lookup per namespace uses locals, the current module's items, explicit imports,
glob imports, then the prelude. A module item or explicit import shadows a glob
without a diagnostic. Two globs that reach the same canonical target are one
candidate; two distinct candidates for a used name are `E2105` at the use site,
with a span for every contributing glob and a deterministic help list. A glob
that contributes no resolved name is an `unused_import`. An import named by an
inactive test, benchmark, or test-conditioned declaration counts as used in the
production configuration, so a test-only import is not `unused_import`.

A unit variant imported as a value is an expression; a positional variant is
constructed with a call. A variant with fields used as a bare value is `E2106`,
and a variant with explicit type arguments on its bare name is `E2109`. Field
validation is identical to the qualified form: a unit variant called with
arguments is `E2039`, a named-field variant called positionally is `E2037`, and
a positional arity mismatch is `E2038`. A variant constructor is not a
first-class function item. Constants, statics, and `const func` bodies use the
same constructors and require no separate evaluation rule.

A single identifier pattern is a path candidate. It resolves through the value
order above; a variant binding becomes a variant pattern, and any other result
or no result becomes a binding. `Ident(...)` ignores locals and resolves only to
a variant, otherwise it is `E2032`. A fielded variant pattern runs the existing
unit, positional, named-field, and arity checks and feeds the same
exhaustiveness analysis as the qualified spelling. `Ident { ... }` is always a
struct pattern, and `Ident @ subpattern` is always a binding.

A public or internal re-export may alias one variant; the alias stores the
canonical enum and variant names and never creates a second definition. The
enum must be visible and the target module exposed under the same rules as the
enum. A chain of variant aliases resolves to the same canonical target, and a
cycle is `E2089`. A glob re-export is `E2107`. The prelude table stores variant
aliases in the value namespace; a collision there is `E2102`, and the variant
does not occupy the type namespace.

No variant import, glob, re-export, or prelude binding has a run-time
representation. Every form lowers to the same variant node as the qualified
spelling, so layout, drop, monomorphization, ABI, and evaluation order are
unchanged.

## Declaration attributes

**S78. Declaration attributes and harness entry points.** Attribute names are
compiler-owned. The built-in table contains `test`, `bench`, `cfg`,
`deprecated`, `track_caller`, `supermacro`, `host`, and `derive`; any other name
is `E2119`. Every attribute is validated on every
parsed declaration before `cfg` selection, so an unknown, misplaced,
duplicated, or malformed attribute in inactive code is still an error; malformed
ordinary argument syntax is `E1017` (G51), and a malformed `@cfg` condition is
`E1002`/`E2084`.

`@test` and `@bench` apply only to a free function. Any other target carrying
them is `E2120`. Each is word-only (`E2121`) and is written at most once
(`E2122`). The legacy `test` word is normalized into the same attribute, so
`@test` next to it is a duplicate (`E2122`). The legacy `bench` modifier remains
a separate representation: combining it with `@bench` is a duplicate (`E2122`),
and combining `@test` with either the benchmark attribute or modifier is
`E2123`.

`@cfg` takes exactly one typed configuration condition and follows the target
rules of the `cfg(...)` modifier: it applies to modules, imports, items, impl
methods, and file-scope external declarations, but not to variants, fields,
trait methods, or `extern` block members (`E2120`). It is written at most once
(`E2122`) and cannot be combined with `cfg(...)` on the same declaration
(`E2122`). An inactive declaration is removed before name resolution.

`@deprecated` takes the named string entries `since` (required, semantic
version), `note`, and `replacement` (optional, non-empty, at most 256 bytes, no
control characters). Invalid arguments are `E2121`. It follows the existing
deprecation targets and cannot be combined with `deprecated(...)` (`E2122`).

`@track_caller` applies to a free function or to a function of an inherent
`impl` block. Any other target is `E2120`, including a method of a trait
implementation, an exported function, and a `const func`; the vtable slot of a
trait method uses the trait signature, the C ABI of an exported function is
fixed, and compile-time evaluation has no runtime caller. The attribute is
word-only (`E2121`), is written at most once (`E2122`), and cannot be combined
with `@test` or `@bench` (`E2123`).

The attribute extends the function's internal ABI with a hidden caller location:
every direct call supplies the position of the call expression, and a panic that
leaves the function reports that position rather than the span of the panic
expression. A tracked function that calls another tracked function forwards the
position it received, so a chain reports the outermost call site. The attribute
changes no layout, drop order, borrow rule, or result value, and a function item
carrying it does not coerce to a `func` pointer (S28, `E3099`).

A `@test` or `@bench` function is a free function with no generic parameters, no
parameters, and a unit return type (`E8107`). Each is compiled and run only in
its matching build (`cfg(test)` or `cfg(bench)`), is omitted from a normal build,
and is not an entry point for `seal run`. Under the matching configuration, the
implementation gives the entry point internal visibility so the generated
harness can call it without exposing it to dependents. The test build defines
`cfg(test)`, and the benchmark build defines `cfg(bench)`, so ordinary `cfg`
rules apply to the function and to its callers. A function with both harness
attributes is rejected rather than selecting one by declaration order.

`@supermacro` applies to a free function and declares a compile-time macro;
any other target is `E2300`. It takes an optional structured argument list:
`api = N`, `capabilities(...)`, `budget(...)`, `form = bang | attribute |
derive`, and `helper(...)`. A capability name must be one of `emit`, `query`,
`source`, `config`, `env`, `expand`, `diag`, `trace`, `target`, and `budget`, and
may not repeat; a budget entry is `steps` or `heap_bytes`, must be positive and
at most `100_000_000` and `1_073_741_824`; `helper(...)` requires a non-`bang`
form, takes plain names for member helpers and `@name` values for item helpers,
and may not name a built-in attribute or repeat a name. An argument that breaks
any of these rules is `E2302`, reported at the offending argument. The
declaration has exactly one parameter and no generic parameters (`E2300`); the
parameter is a named type, the attribute and derive forms take `AttributeInput`
or `DeriveInput` exactly, and the return type is a written `Outcome<M>` for a
mode the form produces (`E2301`): `Expr`, `Item`, `Stmt`, `Ty`, or `Pat` for a
bang macro, and `Items` for the attribute and derive forms. A macro definition
cannot be `unsafe` or carry `@test`, `@bench`, or `@track_caller` (`E2120`), and
a second `@supermacro` on the same declaration is `E2122`. The bound that the
parameter implements `MacroInput` and that `M` names a mode is a type-checking
rule of the macro pipeline, not an attribute rule; the shape rules above are
what the declaration must satisfy before that bound can be checked.

`@host("namespace.op")` applies to a function declaration and names the host
operation that implements it. The argument is one string with at least two
non-empty segments of ASCII alphanumerics and `_`; anything else is `E2302`. The
declaration is accepted only in the standard library's macro package, and
elsewhere it is `E2308`.

`@derive(A, B)` applies to a struct, union, or enum; any other target is
`E2317`. Each argument is a path, at least one path is required (`E2302`), and
the attribute is combinable across occurrences: `@derive(A)` followed by
`@derive(B)` is one group in source order.

The legacy `test` and `bench` words remain word-only compatibility aliases in a
declaration prefix (G51); `cfg(...)` and `deprecated(...)` remain ordinary
modifier aliases. None is a general modifier, and each is an ordinary identifier
outside its listed prefix position.

## Associated types

**S79. Declarations and definitions.** A trait declares an associated type with
`type Name;`, optionally bounded: `type Name: ?Sized;`, `type Name: Copy;`, or
`type Name: Other;`. The declaration is `Sized` by default; `?Sized` relaxes it
and an explicit `Sized` or `Copy` bound restores it. The declaration has no
visibility of its own: it is exactly as visible as the trait. Names share the
trait's method namespace, so a name used by both is `E3124`. An inactive `cfg`
declaration does not exist and requires no definition; a `deprecated`
declaration warns at each projection use and at the definition. A parameter list
on the declaration is `E3123` (G56), and a trait declaration with `= Type` is
`E3123`.

An implementation supplies exactly one definition per declared associated type,
written as `type Name = Type;` in its body or as `Name = Type` in its header.
A missing definition is `E3126`, a definition for an undeclared name is `E3125`,
and supplying both spellings for one name is `E3124`. A definition cannot
repeat the declared bounds (`E3123`), and a `type` item in an inherent impl is
`E3123`. An inactive definition does not satisfy an active declaration. A
definition is lowered in the impl's generic scope with `Self` as the impl's
self type and may name another associated type of the same implementation; a
cycle is `E3129`.

**S80. Projections and equality.** `<T as Trait<Args>>::Name` is a type, and
`T::Name` and `Self::Name` are shorthands for it. A projection's identity is its
declaration, its self type, and its trait arguments (plus the declaration's own
arguments once generic associated types exist). Two projections are equal only
when those parts are equal; a projection and a concrete type are equal only
after normalization (S81). Shorthand resolution requires exactly one trait
reference visible at that position — the parameter environment and its
supertraits for a type parameter, the enclosing trait for `Self` in a trait, and
the principal trait for `Self` in an impl member — that declares the name. Zero
candidates and several candidates are both `E3129`, and the help names the
qualified spelling, which always resolves. A shorthand whose base is a concrete
type is `E3129`; a qualified projection on a concrete base reports `E3129` when
no implementation of the trait exists for that type.

**S81. Normalization.** Normalization is a deterministic query, never an
inference step. It rebuilds a structural type with normalized children and
resolves each projection in order: normalize the self type; for a type
parameter, use the binding the parameter environment or one of its supertraits
provides (`Resolved`), report `Rigid` when the unique declaration is unbound,
`Missing` when no visible trait declares the name, and `Ambiguous` when several
do; for a `dyn` type, use the object's binding for the declaration's trait, or
`Missing`; for any other self type, select the implementation with a full
structural match of the self type and the trait arguments, substitute the
implementation's arguments into its stored definition, and normalize the
result. Zero matches are `Missing` and several are `Ambiguous`. Normalization
is bounded: a repeated `(declaration, self type, arguments)` on the active stack
or a depth beyond 32 reports `Ambiguous`. It reports no diagnostics and returns
the same type identity when nothing changed.

**S82. Equality bindings.** A binding `Name = Type` on a trait path constrains
the projection: a goal `T: Trait<Name = Type>` is proven only by an environment
reference or an implementation that agrees, and a coercion to
`*dyn Trait<Name = Type>` proves the same obligation (`E3131` on disagreement).
A binding set is canonical: sorted by declaration and duplicate-free. A binding
is legal on a bound, a `where` predicate, a supertrait, an impl header, and a
`dyn` type (`E3127` elsewhere). The implementation header stores its bindings in
the implementation's associated-type map, not in the trait reference used for
coherence, so two impl headers that differ only in a binding still overlap
(S86). A header binding must name an associated type of the principal trait; a
supertrait's associated type is `E3125`. The binding's right-hand side is
lowered in the impl's scope with `Self` and must satisfy the declared bounds
(`E3128`).

**S83. Well-formedness of a projection.** A projection is well-formed only when
the goal `self_ty: Trait<Args>` holds, with every binding the trait path carries,
proved by the ordinary solver. Normalization deliberately ignores implementation
`where` clauses, so a conditional implementation can supply a definition while
the goal is still false; the checker reports the failed goal as `E3039` and the
program is rejected. A projection never resolves an inference variable, and an
inference variable never unifies with a projection unless the projection is
identical. `size_of::<T::Item>()` in a generic body is rejected like
`size_of::<T>()`; a `?Sized` projection stored by value is `E3010`.

**S84. Trait objects and bindings.** A `?Sized` associated type may be a
pointer pointee. A trait object must bind every associated type of its principal
trait: a missing binding is `E3130` at the `dyn` type and an unknown name is
`E3125`. A supertrait's associated type must be determined by the principal
trait's declaration (`trait Sub: Trait<Item = i32>`) or by the object's own
bindings; when neither determines it, the supertrait projection is `E3130`. The
object's bindings are part of its type identity, its vtable key, and every
coercion obligation. A `Self`-rooted projection in a parameter or return type is
dispatchable, so `func get(self: *Self) -> *Self::Item` does not make the trait
unsafe for `dyn`. A trait with an associated type whose bound depends on `Self`
is not dyn-compatible and reports `E2065` once per `dyn` use.

**S85. Sized, Copy, Drop, and layout.** Before monomorphization a projection
answers from its declaration: `Sized` unless declared `?Sized`, `Copy` only when
`Copy` is declared, droppable unless it is `Copy`, `PointerMetadata::Thin` when
sized and `Dependent` when relaxed, a legal struct tail only when `?Sized`, and
conservatively as possibly containing a reference, an exclusive reference, and
a raw pointer. One case overrides the declaration: when the self type and the
arguments are concrete and normalization fully resolves the projection, every
query answers from the definition the implementation chooses. Without that, a
struct whose `?Sized` tail is filled with an array would stay unsized in the
instance that has a concrete layout. A projection never changes field offsets,
ABI, vtable layout, or drop order for the same concrete instance.

**S86. Coherence, configuration, and monomorphization.** Two implementations
that differ only in an associated-type header binding overlap and are `E2058`;
the orphan rule is unchanged and applies to a binding that names a foreign type.
Normalization resolves several structural matches as `Ambiguous`, which is the
coherent answer until specialization exists. `cfg` filters each declaration and
definition independently. Monomorphization normalizes every type after
substitution, so a concrete instance never carries a projection; a projection
that still names a parameter is a typed internal error in monomorphization,
layout, code generation, and constant evaluation. An aggregate field keeps the
projection its definition declares, and collection, validation, layout,
unsizing, and code generation resolve it through the implementation's
definition. Type, instance, and vtable hashes include the projection structure
and the `dyn` bindings, so two objects that differ only in a binding never share
a symbol.

## Deref protocols

**S87. Reserved dereference traits.** `Deref` and `DerefMut` are
compiler-provided traits, available in every file without an import. Their
declarations are fixed:

```seal
trait Deref {
  type Target: ?Sized;
  func deref(self: *Self) -> *Self::Target;
}

trait DerefMut: Deref {
  func deref_mut(self: *mut Self) -> *mut <Self as Deref>::Target;
}
```

A source trait named `Deref` or `DerefMut` is `E2066`; the built-in declaration
cannot gain another parameter, associated type, or method, and an implementation
method whose name, receiver, parameters, or return type does not match the
declaration is `E2024`. `Target` is declared once by `Deref` and inherited by
`DerefMut`, so a type has at most one target and cannot choose a second mutable
target. Declaring `Target` in a `DerefMut` implementation is `E3125`; a
`DerefMut` implementation whose inherited target has no corresponding `Deref`
implementation is `E3129`.

An implementation is an ordinary trait implementation. It supplies `deref` and
exactly one `Target` definition, written as `type Target = Type;` in the body or
as `Target = Type` in the header; a missing definition is `E3126`, an unknown
name is `E3125`, both spellings for one name is `E3124`, and a definition that
does not satisfy the declared bounds is `E3128`. `Target` is lowered in the
implementation's generic scope with `Self` as the implementation's self type
and may name another associated type. `Target` may be unsized, including `str`,
a slice, a trait object, or a custom DST. The traits are usable in bounds,
`where` predicates, supertraits, `dyn` types, and generic arguments; a `dyn`
object must bind `Target` or report `E3130`. Coherence and the orphan rule are
the ordinary trait rules, and implementations are recorded in the same tables
as every other trait implementation. The canonical checked-reference and `Box`
implementations are ordinary source implementations in the standard library,
not compiler magic.

**S88. Autoderef order.** A method call or a field or tuple projection resolves
on the receiver or base place first. Checked-reference layers are followed
without a protocol call, then lookup at each type layer tries, in order, an
inherent method, a trait or visible bound method, and a built-in intrinsic
method; the first applicable member wins. Only when a layer has no applicable
member does the search take one `Deref` step to `Target`, and the same order
repeats at the target. A member on the base type therefore always wins over a
same-named member on a target, including when both are traits, and a `Box`
method such as `as_ref` wins over a same-named method on the boxed value.

A shared receiver or read path uses `Deref` at each step. An exclusive receiver,
a write, or an exclusive borrow path uses `DerefMut` at every step: a missing
`DerefMut` is `E3133`, and a base binding that is not writable is `E3029` for a
method receiver and `E3017` for a field or tuple write. A by-value method or
read that would move a non-`Copy` target out of its owner is `E3134`. A cycle
or a chain longer than 16 steps is `E3132`. A missing field names the innermost
target (`E2007`), and a base that cannot have fields at all, such as a raw
pointer, is `E3015`. Every selected step remains part of the place, so
assignment, initialization, union active-field analysis, and borrowing observe
the real path. Patterns and the `Index`/`IndexMut` protocols do not follow a
`Deref` chain; a raw pointer is never peeled, so its field access stays an
explicit `(*pointer).field` under `unsafe`. A constant context rejects a step
that needs a custom implementation with `E4017`, or `E4021` inside a `const
func`.

**S89. The dereference operator.** `*operand` evaluates its operand once. A
checked reference yields a place of its pointee with the operand's shared or
exclusive kind. A raw pointer yields its pointee under the ordinary `unsafe`
rules. Any other type resolves `Deref` for a read, a shared borrow, or an
exclusive borrow that only reads, and `DerefMut` for a write or an exclusive
borrow; the protocol call borrows the operand, its returned reference is a
temporary, and the place is projected through that temporary. A shared-only
implementation rejects a write or exclusive borrow with `E3133`, a missing
implementation is `E3012`, and reading a non-`Copy` target by value is `E3134`.
Writing through a custom implementation also requires a writable base binding
(`E3017`). The autoderef limit and cycle rule of S88 apply (`E3132`). Built-in
reference and raw-pointer dereferences keep their existing rules and record no
protocol call. A custom dereference in a constant initializer is `E4017` and in
a `const func` is `E4021`.

**S90. Deref coercions.** At an expected-type boundary, a checked reference to
a `Deref` implementor coerces to a checked reference to its target. `*T` becomes
`*U` when repeated `Deref` steps from `T` reach `U`, and `*mut T` becomes
`*mut U` through `DerefMut`. Both sides must have the same reference kind: a
shared source never becomes `*mut`, and an owned value never coerces without a
borrow. Checked-reference layers are peeled without a call; every custom step
runs once, in order, and its result becomes the next reference. The chain is
bounded at 16 steps and a cycle is `E3132`; a chain that ends on another type is
the ordinary `E3001` mismatch. Generic and associated-type targets normalize
before the conversion is chosen.

The chain composes with the existing unsizing conversions: a reference to a
`Deref` target may become a trait object or a custom DST pointer, and a direct
unsizing of the source wins over following `Deref`. Coercions apply wherever an
expected type is checked, including call arguments, return values, `let`
annotations, struct and variant fields, and the tail of a block. A coercion
that needs a custom step in a constant initializer is `E4017`, and in a `const
func` is `E4021`.

## Owning unsizing

**S91. The owning-unsizing trait and implementation shape.**
`CoerceUnsized<Target>` is a compiler-provided marker trait with the fixed
declaration `trait CoerceUnsized<Target> {}`. It declares no method, associated
type, or supertrait, and the name is reserved: a source declaration of that name
is `E2066`, and a use with a missing or extra `Target` argument is `E2052`. The
trait is usable in bounds, impls, and generic code. An implementation authorizes
a conversion but never proves one; type checking still derives the structural
plan of S92.

An implementation is accepted only when all of the following hold:

- `Self` and `Target` are two sized instantiations of the same struct
definition, not of different structs, enums, unions, tuples, arrays, or custom
DSTs;
- after substituting both instantiations, exactly one field differs;
- every sibling field has the same type on both sides;
- the changed field is either a pair of pointers of one family and mutability
(`*T`/`*T`, `*mut T`/`*mut T`, `*raw T`/`*raw T`, or `*raw mut T`/`*raw mut
T`) or a pair of nested wrappers that itself satisfies this rule and has an
accepted `CoerceUnsized` implementation.

A changed field that fails one of those conditions is `E3135`. The marker does
not make an enum, union, tuple, array, or trailing-unsized wrapper convertible.

**S92. The structural owning plan.** For a source and target accepted by S91,
the compiler builds one plan from the changed field to a pointer terminal. The
plan records the changed field index at every wrapper level, followed by the
existing pointer-unsizing path. A nested wrapper pair is accepted only when its
own `CoerceUnsized` implementation proves. At the terminal, the source pointer's
pointee MUST be sized, the target pointer's pointee MUST be unsized, both
pointers MUST have the same family and mutability, and the pointer-unsizing plan
MUST be one of:

- an array viewed as a slice of the same element type;
- a concrete type viewed as a trait object, with the object's trait arguments
and associated-type bindings satisfied by the concrete type.

A generic or associated-type pointee is normalized before the plan is built.
The changed-field path is limited to sixteen wrapper levels; a repeated wrapper
instantiation pair is a cycle. A missing or invalid plan is `E3047`, while a
cycle or an over-limit path is `E3136`. Reverse, thinning, enum, union, tuple,
array, and arbitrary generic coercions have no plan.

**S93. Owning-unsizing coercion sites, ownership, and constants.** At an
expected-type boundary, a source and target that are different instantiations
of one struct coerce when the `CoerceUnsized` proof and the S92 plan both
succeed. The sites are the ordinary coercion sites: call arguments, return
values, `let` annotations, struct and variant field values, and the tail of a
block.

A non-`Copy` source is moved exactly once. A `Copy` source is copied and remains
usable. Every unchanged field is copied, including zero-sized fields; the
target wrapper is a fresh aggregate containing the converted pointer and those
copied fields. The conversion allocates nothing, copies no pointee, runs no user
code, and does not drop the source. The target owns the same pointee value and
is dropped once through the ordinary ownership rules.

Owning unsizing is rejected in a constant context with `E3137`, both in a
constant initializer and in a `const func`. A missing top-level implementation
is the ordinary type mismatch `E3001`; an ambiguous or recursive trait proof is
`E3046`; an invalid structural plan is `E3047`; and the cycle or depth failure
is `E3136`.

## Entry return

**S94. The entry-return contract.** A native executable has one process entry
point: the free function named `main`, or the function a target selects with
`entry` (D22). The entry point MUST be a non-generic free function with
no parameters; a parameterized entry is `E6001` and a generic definition is
`E7003`. Its declared return type is normalized and classified as one of:

- the unit form, when the type is `()`;
- the integer form, when the type is `i32`;
- the converted form, when the type satisfies exactly one concrete
  implementation of the compiler-provided `EntryReturn` protocol.

`i32` and `()` are direct forms: they are accepted without any implementation
and are not implementors of `EntryReturn`, so they work in a program with no
standard library and a bound `T: EntryReturn` never accepts them. An unresolved
returned type — a type parameter, an inference variable, a projection that did
not normalize, or `Error` — suppresses entry-return resolution, and the earlier
diagnostic is not repeated.

The protocol has the fixed declaration
`trait EntryReturn { func into_exit_code(self: Self) -> i32; }`. It declares no
supertrait, generic parameter, associated type, or default body, and its name is
reserved: a source declaration of that name is `E2066`. The receiver is `Self`
by value, so the protocol is not object-safe and forming `dyn EntryReturn` or
`*dyn EntryReturn` is `E2065`. An implementation is an ordinary trait
implementation: it is checked by the ordinary implementation, coherence, and
receiver rules, and it may not be `@track_caller` (`E2120`).

Resolution runs in type checking after the entry body has checked, from the
checked signature and the ordinary trait solver; it never re-infers a type and
never inspects a body. Overlapping implementations are rejected by coherence
(`E2021`) before resolution, and a self-dependent proof is rejected by the
ordinary trait-proof rules. The selected concrete `into_exit_code` instance is
recorded, and code generation performs no trait lookup of its own (D41). A
return type with no applicable implementation is `E6001` at the entry
definition. The help names the accepted forms, and it suggests implementing
`EntryReturn` only when the return type is a local nominal type. A selected
entry follows the same contract as `main`; only the diagnostic names the
selected definition.

`?` in the entry body follows S75: the destination is the entry's own return
type, so a carrier entry accepts `?` and a scalar entry reports `E3112`. A
`@test` or `@bench` harness is not a process entry: it keeps its unit-return
rule (`E8107`) and never applies this contract. `!` is not a type in this
version, so `func main() -> !` is `E1004` before any entry rule applies.

## Declarative macros

**S95. The macro namespace, imports, and visibility.** Macros occupy their own
namespace. A macro, function, type, module, and value MAY share one spelling,
and a macro call resolves only a macro. A macro definition is an ordinary item
for item-existence, visibility, documentation, and API purposes: a duplicate
name in one module is `E2001`, an access to a private macro is `E2002`, and a
`public` macro is part of the package API.

An unqualified call resolves in order: the current module's macros, the file's
`use` imports (single and glob), and then the package prelude named by the plan.
A qualified call resolves its module prefix like any other module path and
looks the final segment up in that module, including its public re-exports. A
`public use` re-exports a macro exactly like an item. A call that resolves to no
macro is `E2220`, whose note lists the macro names in scope; a name that exists
only in another namespace is still `E2220`.

**S96. Definition validation and rule order.** Every check that needs only the
definition is performed when the definition is compiled: the rule count, matcher
token count, matcher shape, capture kinds and uniqueness, boundaries, repetition
shapes and depth, template parse and hole placement, identifier templates,
duplicate matchers, fingerprints, and lints. The corresponding diagnostics are
`E2200`–`E2210`, `E2241`–`E2243`, and `E2228`; no call can fail for a reason
visible at the definition.

Rules are tried in source order and the first rule that consumes every argument
token wins. A rule that matches only a prefix does not match. Two rules whose
matchers normalize to the same tokens are `E2210`, because the second could
never run. When no rule accepts the arguments the call is `E2222`, which labels
up to three closest rules with how far each matched and what it expected.
`unused_macro_capture` warns about a capture never used in its template (`_` is
exempt), and `unreachable_macro_rule` warns about a rule after the catch-all
`$( $t:tt )*`.

**S97. Capture boundaries and fragment parsing.** A capture is parsed by the
fragment parser for its kind. The engine selects the longest fragment that
parses and stops before the token the matcher expects next, so a comma inside a
nested generic argument does not split a `ty` capture. A multi-token capture
with no following literal token or group has no boundary and is `E2202`; a
self-delimiting kind needs none. A `tt` capture consumes exactly one token
tree. Matching never types, resolves, or evaluates a captured fragment; the
fragment is parsed only.

**S98. Template typing and repetitions.** The template is parsed in the
declared output grammar at the definition, with each hole standing for one value
of its kind. A template that is not exactly one fragment of that kind is
`E2206`; a hole in a position its kind cannot occupy is `E2207`. An `expr` or
`pat` hole is parenthesized on emission, so the caller's precedence cannot
change across the splice; every other kind is spliced as written. A `tt` hole
is emitted verbatim and reparsed in the output grammar; tokens that do not parse
there are `E2223` at the hole.

A template repetition is legal only when it uses at least one capture bound at
or above its own depth (`E2205`), and two drivers of one repetition MUST have
the same element count (`E2228`). A capture bound shallower than the repetition
repeats its single value unchanged; a capture bound deeper cannot drive it.
Template nesting and matcher nesting share the sixteen-level limit.

**S99. Hygiene and definition-site paths.** Every expansion allocates a fresh
mark, and a token's syntax context is the pair (definition site, mark). Tokens
the template writes carry that context; tokens a capture supplies keep the
caller's context. Consequently:

- a name the template introduces is private to the expansion and cannot be
  named by the caller (`E2002`);
- a captured name continues to name the caller's binding even when the template
  introduces the same spelling;
- each expansion has distinct private names, so two expansions of one macro do
  not collide with each other or with a source item of the same name.

Every literal name in a template resolves beside the definition: the
definition's module, that file's imports, and that package's prelude, checked
against visibility there. A captured path resolves at the call site. A generic
parameter written literally in a template names the definition's parameter;
a captured one names the caller's. A definition-site item that is not visible to
the caller is still reachable from the template; the reverse is not true.
`#name` and `#self` emit a name in the caller's context, and a backtick template
builds one caller-visible identifier from fixed text and `ident` captures. A
`public` or `internal` generated declaration whose name stays private is
`E2242`. `#` not followed by an identifier or `self` is `E2241`.

**S100. Generated items, imports, and macros.** An item macro's declarations
belong to the module that made the call. They are lowered before any body in
that module, so a function written earlier may use a name a later call
generates. Item calls are expanded to a fixed point: a call naming a macro that
does not exist yet is deferred, a round ends when no call makes progress, and
the calls still pending are `E2220`. The round limit is 64 (`E2226`), and a
non-repeating growth chain is `E2226`. A generated declaration is an ordinary
declaration afterwards, with one exception: a `module` is `E2243`, because the
module tree is built from source before expansion.

An import inside a generated unit behaves like a source import, except that a
non-public import binds only for that expansion's context. A public import is a
re-export, joins the module's API, and MUST name a caller-reachable item
(`E2242`). A generated glob re-export is `E2107`. A macro declared by a
generated unit belongs to the invoking module and is callable from the next
expansion onward; its body resolves the declarations of the unit that declared
it before the context of the template it came from. Its matcher and template
are fixed at that declaration, so they never capture caller tokens (`E2208` for
an unbound `$name`). A private generated macro can recurse by spelling its own
name and is otherwise private.

**S101. Limits, cycles, and determinism.** The limits are language constants,
identical in every mode, package graph, and optimization level: 256 rules per
definition, 4 096 matcher tokens, 16 levels of repetition nesting, 128 nested
expansions per call, 4 096 invocations per supermacro chain, 1 000 000 emitted
tokens, 10 000 000 matcher steps, and 64 item rounds. Each limit is charged
before the work it bounds, so reaching it is a completed diagnostic (`E2225`,
`E2224`, `E2205`, `E2326`, `E2226`), never a partial expansion, stack overflow,
or panic. The emitted-token and matcher-step budgets are shared by every nested
call of one top-level expansion.

Expansion is deterministic: marks come from a counter, rules and captures are
ordered, and no decision depends on hash iteration or thread count. Two clean
builds of one source produce the same tokens, contexts, diagnostics, traces,
and artifacts.

**S102. API identity, fingerprints, and lints.** A public macro appears once in
the API snapshot with its output kind, one fingerprint per rule template, and
one fingerprint for the definition. The definition fingerprint covers the
matcher and template tokens, not a generated body. Documentation renders the
macro from the snapshot without expanding it. Compatibility classifies an
appended rule as a minor change and any other rule, template, kind, or name
change as major. The two definition lints are `unused_macro_capture` and
`unreachable_macro_rule` (S96).

**S103. `cfg`, `deprecated`, and attributes.** A definition accepts `@cfg`,
`@deprecated`, and doc comments. A definition disabled by `@cfg` is absent from
the module and a call to it is `E2220`. A deprecated macro warns at every call
site; the warning is attached to the call, not to the expansion. A call accepts
`@cfg` and no other attribute or modifier (`E2079`); a disabled item call
produces nothing and is not resolved. A generated declaration may carry
`@cfg`, `@deprecated`, `@test`, `@bench`, or `@track_caller`, and the ordinary
rules of those attributes apply to it.

**S104. No runtime representation.** A macro has no value, address, layout, or
symbol. Expansion produces ordinary items and expressions before type checking
and code generation; after expansion there is no macro in the HIR, MIR, object
file, or debug information. A macro cannot be called at run time, overloaded by
signature, or converted to a function pointer, and the expansion adds no
indirection of its own.

## Associated constants

**S105. Declarations.** A trait declares an associated constant as required
(`const NAME: Type;`) or defaulted (`const NAME: Type = value;`). The declaration
has no visibility of its own: the trait's visibility publishes it, and a
modifier in a trait body is `E2079`. It declares no parameters and no qualifier
(`E3123`, `E2079`). A `@cfg` that evaluates false removes the declaration before
name resolution, so the trait requires no definition for it. `@deprecated(...)`
on a declaration MUST warn at each read and at the definition, and `@test`,
`@bench`, and `@track_caller` are `E2120`. A trait MUST NOT declare one name
twice, and MUST NOT declare a constant and a method with one name (`E3141`); an
associated type MAY share the spelling because a type and a value are different
namespaces.

**S106. Definitions and defaults.** An implementation of a trait MUST define a
value (`const NAME: Type = value;`) for every required declaration the trait
makes (`E3138`) and MUST NOT define a name the trait does not declare (`E3139`).
An implementation MAY override a default; its value is then the one every read
of that type observes. A form without a value in an implementation, inherent or
not, is `E3142`. An implementation MUST define each name at most once (`E3141`).
A default is inherited, not copied: an implementation that omits the name
observes the default's value with its own `Self` and trait arguments
substituted, so a default that reads `Self::NAME` sees the implementation's
value.

**S107. Type equality and sizedness.** The definition's type MUST equal the
declaration's type after substituting `Self` and the trait's arguments
(`E3140`). The comparison is type equality after projection normalization, with
no coercion and no inference leak. The type a definition writes MUST be `Sized`
(`E3057`); the declaration MAY name an unsized type, which no definition can then
satisfy.

**S108. Selecting a read.** `Type::NAME` selects an inherent constant of `Type`
first, then the constant a trait the type implements declares. When more than one
implemented trait declares the name the read is ambiguous (`E2028`) and the help
names the qualified form of S110. A name no member of the type owns is `E2018`.

**S109. Bound-rooted reads and `Self`.** `T::NAME` resolves through the bounds
visible at that position and their supertraits; zero candidates and several
candidates are `E2018`. `Self::NAME` in a trait body denotes the projection for
the current self type. In an impl body it resolves as the concrete self type's
`Type::NAME` (S108), including an associated constant implemented for that type.
`Self::NAME` outside a trait or impl is `E2059`.

**S110. Qualified reads and trait objects.** `<Type as Trait>::NAME` selects the
declaration of `Trait` for `Type`; a base that does not implement the trait, or
that does not declare the name, is `E2018`, and a base that is the trait name is
`E2027`. A read whose resolved self type is a trait object is `E3143`: the object
erases the concrete type, so no value exists for the erased `Self`. Associated
constants do not affect object safety and take no vtable slot.

**S111. Constant context and instances.** The value expression is a constant
context with the rules, limits, and diagnostics of a module-scope constant
(`E4xxx`). A read in generic code is a projection until monomorphization; each
`(definition, arguments)` instance the program reaches is evaluated once with the
arguments substituted, and collection and evaluation iterate until no read
introduces a new instance. A read whose instance remains open over a parameter is
an error, never a guessed value. A cycle, including one that crosses
implementations, is `E4xxx` with both ends named. Values, diagnostics, snapshots,
and doc pages are ordered by definition and declaration order, never by hash
iteration, so a build is reproducible.

**S112. Public surface.** An associated constant is part of its trait's public
surface: the API snapshot records `name`, `ty`, `has_default`, documentation, and
deprecation in declaration order, and `seal doc` renders the declaration under
its trait. Compatibility classifies adding a required constant, removing one,
renaming one, changing its type, and removing its default as major, and adding a
constant with a default or giving one a default as minor.

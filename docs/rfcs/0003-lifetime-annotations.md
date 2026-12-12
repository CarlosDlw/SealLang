# RFC 0003: Region annotations

- Status: Implemented (phases 1-9 implemented and verified)
- Implementation: phases 1-9 implemented and verified; each phase records its
  decisions and its evidence below. A coverage-guided fuzzer and a `seal test`
  harness for the standard library are not available in the tree.
- Date: 2026-12-11
- Supersedes: none
- Superseded by: none

## Summary

Seal infers every region today. This RFC lets a programmer **name** a region in
a signature and in an aggregate declaration, so a function can say which
argument its result borrows from, a struct can say which owner its fields
borrow from, and the compiler can check the body against that promise. The
annotation is additive: an unannotated signature keeps exactly today's
inference, including today's conservative call site, so no existing program
changes meaning and no edition is needed.

## Motivation

The borrow checker reasons about a call through the callee's signature, and the
signature cannot say which parameter the result borrows from. The checker
therefore gives the result the union of the loans of every reference argument
(`crates/borrowck/src/holds.rs:587`). Four valid programs are rejected by that
single rule today:

```sl
func second(x: *i32, y: *i32) -> *i32 { y }

func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  let p = second(&a, &b);
  a = 5;                 // E5001: cannot assign to `a` because it is borrowed
  *p
}
```

`a` is not borrowed by `second` at all. The same shape appears through a
method receiver:

```sl
impl Holder {
  func pick(self: *Holder, other: *i32) -> *i32 { &(*self).value }
}

let p = h.pick(&other);
other = 9;               // E5001: `other` is frozen by a borrow it never had
```

The worst case is a result that borrows nothing:

```sl
func name_of(other: *i32) -> *str { "constant" }

let s = name_of(&other);
other = 9;               // E5001: the result is `'static`, yet `other` is frozen
```

An exclusive parameter freezes an unrelated exclusive argument the same way
(`E5008`). Each case forces a rewrite of a correct program — a redundant `let`,
a copy, or a second function — and the rewrite hides the ownership intent from
the next reader.

The opposite direction is equally wrong: the callee is unconstrained. A function
declared to return its first parameter may return the second, and the compiler
accepts it. Nothing records the intent, so nothing can check it, and every
caller pays for the missing information.

The cost is not only rejected programs. A signature is the only part of a
function a caller sees; without region names it cannot express — in source, in
hover, in generated documentation, or in a diagnostic — which owner a returned
reference keeps alive. Rust reached the same conclusion for `impl Trait` and
made the capture set part of the signature (`+ use<'a>` in Rust 2024) precisely
because "callers must be able to figure this out based solely on the type
signature, without looking at the function body".

Regions are also invisible to every tool: there is no answer to "what does this
reference borrow from?" in a hover, an inlay hint, or a signature help entry.

## Guide-level explanation

### The problem the syntax solves

A function that returns a reference borrows from one of its arguments. Write the
name of that argument's region after the `*`, and declare the name in the
parameter list:

```sl
func first<'a>(x: *'a i32, y: *i32) -> *'a i32 {
  x
}
```

`'a` is a **region parameter**. It is not a type: it names the set of loans the
caller passes in the arguments that mention it. The return type says the result
borrows from `x` and from nothing else, so a caller may use `y`'s owner freely:

```sl
func main() -> i32 {
  let mut a = 1;
  let mut b = 2;
  let p = first(&a, &b);
  b = 5;                 // fine: the result does not borrow from `b`
  a = 7;                 // error: `a` is the owner the result borrows
  *p
}
```

An argument the result cannot borrow from needs no region at all. When the
result may borrow from either of two arguments, both name the same region:

```sl
func either<'a>(x: *'a i32, y: *'a i32, take_x: bool) -> *'a i32 {
  if take_x { x } else { y }
}
```

Now both arguments are frozen while the result is live, which is exactly what
the body does. Independent inputs get independent names, and an aggregate names
one region per field, so it can record which owner each field uses:

```sl
struct Held<'a> {
  value: *'a i32,
}

func wrap<'a>(value: *'a i32) -> Held<'a> {
  Held { value: value }
}
```

The declaration says the field borrows from the region the struct is
instantiated with. `Held<'a>` is not a different type for any type check: the
region is a contract, not a type argument, and it is erased before layout and
code generation.

### What elision keeps meaning

Everything that compiles today keeps compiling with its current meaning. An
omitted region on a parameter is a fresh inferred region. An omitted region on
the **result** means "may borrow from any input" — exactly what the compiler
assumes today. An annotation narrows that promise; it never widens it and never
turns an accepted program into a rejected one.

```sl
func pick(x: *i32, y: *i32) -> *i32 { x }   // unchanged: result may borrow both
func pick<'a>(x: *'a i32, y: *i32) -> *'a i32 { x }  // narrowed to `x`
```

`'_` writes an inferred region explicitly. In a parameter it is the inferred
region of the body; on the result of a function with exactly one input region it
is that region, with no input region it is `'static`, and with several inputs it
is an error, because the intent is ambiguous.

### Errors

Returning a reference that does not belong to the declared region is a compile
error:

```sl
func first<'a, 'b>(x: *'a i32, y: *'b i32) -> *'a i32 {
  y                       // error[E5018]: `y` borrows from `'b`, but the result
}                         //                promises `'a`
```

The diagnostic points at the expression and at the signature, and its
suggestion writes the signature the body implements:

```
help: declare the returned region as `'b`, or make `'b` outlive `'a`
```

### Outlives bounds

A function may return a `'b` reference as `'a` when `'b` outlives `'a`:

```sl
func widen<'a, 'b: 'a>(x: *'a i32, y: *'b i32) -> *'a i32 {
  y
}
```

At a call site, `'b: 'a` means the loans passed for `'b` are a subset of the
loans passed for `'a`; the checker verifies that inclusion.

### Concepts

- **Region**: a name for a set of loans. `'static` is the set of loans into
  program-lifetime storage. `'_` is an inferred region.
- **Region parameter**: a name declared in a function, aggregate, trait, impl,
  or alias, scoped to that item; a macro-emitted name is hygienic.
- **Contract**: the statement a signature makes about which loans may reach the
  result, checked in the callee and consumed at every call site.
- **Erasure**: regions are removed from the type before layout, ABI, and
  monomorphization; they never change representation.

## Reference-level explanation

### Grammar

```
RegionParam    := "'" Ident
Region         := "'" Ident | "'_" | "'static"
LifetimeList   := "<" RegionParam ("," RegionParam)* ("," TypeParam)* ">"
Type           := "*" Region? Type
                | "*mut" Region? Type
                | "*raw" Type
                | "*raw" "mut" Type
                | Path ("<" RegionArgs "," TypeArgs ">")?
                | "dyn" TraitPath ("+" Region)?
Function       := "func" Ident LifetimeList? "(" Parameters ")" ("->" Type)?
Aggregate      := ("struct"|"enum"|"union") Ident LifetimeList? ...
```

Regions precede type parameters in a list. A `where` clause accepts
`Region ":" Region` predicates beside type predicates. `*raw` never takes a
region. `'static` is a reserved region name and cannot be declared. A region
name is tokenized as one token (`'a`), disambiguated from a character literal
by the closing `'`: `'a'` is a character; `'a` is a region.

### Name resolution and typing

- A region name resolves in the item's scope: the item's own region parameters,
  the enclosing `impl`'s, and `'static`. Every name carries the
  `SyntaxContextId` it was written with, exactly like a type parameter
  (`GenericParamDef.ctx`), so a macro template's `'a` cannot capture a caller's
  `'a`.
- A region parameter that appears in no parameter or result type is `E3146`. A
  duplicate name is `E3147`. An undeclared name is `E3144`.
- A region in a position that has no reference (`*raw`, a scalar, an opaque
  type) is `E3148`.
- Types are interned with their regions: `TyKind::Ref { kind, region, pointee }`,
  `TyKind::Adt { adt, args, regions }`, `TyKind::Dyn { trait_def, args,
  bindings, region }`. `regions` is the empty list for a non-generic
  declaration.
- **Every structural comparison erases regions first**
  (`TyCtxt::erase_regions`): unification, trait selection, method lookup,
  `Copy`/`Sized`/`needs_drop`, layout, template matching, and monomorphization
  keys. `*'a T` and `*'b T` are the same type for all of them. Equality of
  types is therefore independent of regions, and no variance or subtyping
  relation is introduced.
- A region annotation never changes which values type check. It changes which
  loans the borrow checker associates with which place.

### Region semantics

A region denotes a set of loans:

- `'a` on a parameter `x` denotes the loans that the caller's argument carries.
  Inside the callee the set is symbolic (`RegionSym('a)`): a parameter's own
  loan is a pointee loan, outside the frame, and the region labels it so the
  contract can talk about it.
- `'_` on a parameter is a region variable of the body; the checker resolves it
  to the loans that reach the place, using the existing may-hold and liveness
  analyses.
- `'static` denotes loans into program-lifetime storage: `static`, `const`, and
  promoted constants.
- An aggregate instance `Held<'a>` maps each field's declared region through the
  instance's region list; a construction `Held { value: &x }` binds the
  instance's `'a` to the region of the operand.
- A function-pointer type quantifies its free regions universally: `func(*'a T)
  -> *'a T` is `for<'a> func(*'a T) -> *'a T`. `for<'a>` may be written
  explicitly; a region bound from an enclosing scope inside a function-pointer
  type is `E3151`.

### Contract checking in the callee

The returned value may carry only loans that belong to a region named by the
result type, directly or through an outlives bound:

```
loans(return) ⊆ ⋃{ loans('a) | 'a named by the result } ∪ loans('static)
```

`'b: 'a` makes `loans('b) ⊆ loans('a)`, so a `'b` loan is admissible where `'a`
is promised. A violation is `E5018` (wrong region) or `E5021` (`'static`
promised, shorter loan returned). The diagnostic always carries the expression
span and the signature span that disagree, and a suggestion that compiles.

### Call-site mapping

For a call to a region-annotated function:

1. For each region parameter `'a`, collect the region of every argument type
   that mentions `'a` (through `Ref.region` or `Adt.regions`). This is the
   caller-side meaning of `'a`.
2. Substitute those regions into the callee's result type. The call's
   destination type therefore names the caller's real regions, and the value
   carries exactly the loans those regions carry.
3. Check every outlives bound as an inclusion of the mapped sets (`E5019`).

An unannotated result keeps today's rule: the union of every argument's loans.
This is the compatibility guarantee. The rule governs the references a
signature spells -- `-> *T`, `-> (T, *U)`, `-> *[T]` -- because that elision is
the signature's own promise.

A result type that names no region and carries no reference of its own -- a
field of an aggregate whose region is elided where the aggregate is declared --
is a different question. The signature says nothing about it, so the call site
reads the callee's body instead (`crates/borrowck/src/sources.rs`): the
parameters whose references can reach the returned value are the only ones whose
loans travel with the result, and the union stays for a callee without a body in
the current unit. The answer is a sound over-approximation -- a load through a
reference carries every parameter -- so it can only accept programs the union
rejected, never reject one it accepted.

Two refinements keep the model from keeping a loan on a copied value:

- A destination type that mentions no reference cannot carry a loan, even when
  its regions are elided. `mentions_reference` (`crates/borrowck/src/regions.rs`)
  decides that case, so a call that returns a plain value -- `clone` over a type
  parameter, for instance -- releases its receiver when the call ends instead of
  at the result's last use.
- An argument whose type is a type parameter is a value, not a reference. The
  callee receives no access to the caller's storage through it, so the exclusive
  check does not treat it as an exclusive argument. A concrete reference at a
  call site is still checked as before.

### Aggregate contracts

- Construction binds each declared field region to the region of the operand
  that initializes it; a mismatch is `E5020`. An assignment that writes one field
  is held to the same contract, because the field keeps its promise for the whole
  life of the value.
- Reading a field yields the field's instantiated region; the loan it carries
  comes from the value, so no new analysis is needed.
- `enum` payloads and `union` fields follow the same rule. Tuple and array
  elements are not named by a region list and keep the region of whatever they
  hold.
- A type alias `type View<'a> = *'a T` is transparent: the alias is expanded
  before resolution of its regions.
- Region arguments are written before type arguments (`Pair<'a, T>`), and a
  turbofish or a qualified member takes type arguments only: `E3152`.

### Layout, ABI, and monomorphization

Regions never reach layout, ABI, vtables, or code generation. The region list
of an aggregate is erased before instantiation, so `Held<'a>` and `Held<'b>`
produce one monomorphic instance and one layout. `size_of`, `align_of`,
`offset_of`, FFI lowering, and debug info are unchanged. A debug assertion in
codegen rejects a type that still carries a non-erased region.

### Constant evaluation

A `const` or `static` value has program lifetime. A reference stored in one has
region `'static`. A `const` cannot produce a reference with a shorter region;
that is already `E4028`-class behavior and is reported as `E5021` when a
region annotation makes the promise explicit.

### FFI

An `extern "c"` function may write regions in its pointee types; they are
accepted, erased, and **not checked**, because C makes no guarantee the checker
can rely on. Documentation states this. A region does not change the C ABI.

### Traits and trait objects

- A trait may declare region parameters and methods may use them.
- `dyn Trait + 'a` states the region of the object's data. Because `*dyn Trait`
  is already a reference, `+ 'a` is redundant for the borrow itself; it is
  accepted and checked when it constrains data reachable through the object.
- A method with a region that is not a parameter of the trait is universally
  quantified at the call, like a function-pointer binder.
- Regions are erased from vtable identity, so object safety is unchanged.

### Lending built-in traits: `Deref`, `DerefMut`, `Index`

These traits are built into the compiler rather than declared in the standard
library (`crates/hir/src/builtin`), so there is no written trait signature to
annotate. Their **implementations** are written in the library and gain the
region that says the result borrows the pointee:

```sl
impl<T: ?Sized> Deref for *T {
  type Target = T;
  func deref<'a>(self: *'a *T) -> *'a T { *self }
}
```

The result borrows the pointee, not the outer reference. `Index` follows the
same shape (`-> *'a Output`). The checker already treats a canonical
`Deref`/`DerefMut` call as a view of the receiver's pointee; the annotation makes
that rule a checked contract on the implementation (`E5022` when an
implementation disagrees with the built-in shape), and the call site carries
only the pointee's loan.

### Built-in functions

Compiler-intrinsic functions have internal signatures, use `RegionKind::Erased`,
and cannot carry a written region; the language surface for them is unchanged.

### Closures

A closure has no written signature in this RFC, so it has no written regions.
A capture by reference gives the environment a fresh inferred region, and the
loan stays with the environment exactly as it does today. Calling a closure
whose result borrows from an argument is precise only when the closure's type is
written as a function pointer (the previous section); a bare closure value keeps
today's inferred precision. An explicit `for<'a>` binder on a closure is left to
a later RFC and does not change this model.

### Supermacros

A region is a name with the same hygiene rules as a type parameter: the token a
template emits carries the template's `SyntaxContextId`, so `'a` written inside
a macro definition cannot capture a caller's `'a`, and `'a` written at the call
site stays the caller's. `supermacro::Ty` remains an opaque handle; nothing in
its accessor set changes:

- `Ty::name` and `Ty::to_stream` print a region as written and print `'_` for
  an inferred one, so a macro that rewrites an annotation keeps the contract.
- `raw::query_ty_name` and `raw::query_ty_source` are the only operations that
  observe a region; no new `ty.*` operation is required.
- `@supermacro(signature(...))` describes fragments (`format?`, `expr*`,
  `field*`), not type parameters; it does not gain a region form.

A macro that emits a whole signature (`internal func f<'a>(...)`) writes the
region tokens into the expansion, and the HIR resolution treats them exactly as
tokens written by hand, with the expansion's context.

### Diagnostics

| Code | Meaning |
|---|---|
| `E3144` | region name is not declared |
| `E3145` | `'_` on the result of a function with several input regions |
| `E3146` | region parameter is unused |
| `E3147` | duplicate region parameter |
| `E3148` | region written where no reference exists |
| `E3149` | `'static` declared as a parameter |
| `E3150` | malformed outlives bound |
| `E3151` | function-pointer type captures an outer region |
| `E3152` | region argument count or position is wrong |
| `E5017` | result borrows from a region the signature does not name |
| `E5018` | result borrows from a different named region |
| `E5019` | call does not satisfy an outlives bound |
| `E5020` | field holds a value from another region |
| `E5021` | `'static` promised, shorter loan returned |
| `E5022` | trait method region does not match its declaration |

Every contract diagnostic carries two spans and a machine-checked suggestion.
`sealc explain` gains the new codes.

### Tooling

- Hover renders `*'a T` and marks `'_` as inferred.
- Signature help shows the declared regions and, for an unannotated signature,
  says that the result may borrow from any input.
- An inlay hint shows the inferred region of a reference when it is not written;
  the hint is off by default in `release` builds of the IDE and on by default in
  development.
- Completion offers `'a` names in scope and `'static`.
- A diagnostic at a call site that is only blocked by a conservative signature
  names the signature and offers the annotation that would unblock it.

## Drawbacks

- **Syntax and a new concept.** Every function signature now has a place to
  write a region, and a reader must learn that a region names a set of loans.
  The concept is small but real; the guide must teach it without borrowing
  Rust's vocabulary of "lifetime as a scope".
- **Compiler surface.** `TyKind::Ref` gains a field (186 occurrences,
  tests included), `TyKind::Adt` and `TyKind::Dyn` gain a region list, and every
  structural
  comparison must go through erasure. Regions also multiply interned types: the
  same `Held` written with two regions is two `TyId`s. Interning already dedups
  structurally; the cost is bounded by the number of distinct region
  combinations in a crate, and phase 1 measures it before the surface exists.
- **Risk of noise.** An annotation that is more restrictive than necessary turns
  a valid program into a rejected one. The elision rules are chosen to avoid
  that, but a careless author can still write `-> *'a T` where the body needs
  `'b`. The compiler's suggestion must be exact.
- **No subtyping and no variance.** Because regions do not participate in type
  identity, a value of `Held<'long>` is accepted where `Held<'short>` is
  expected; soundness does not rest on a subtype relation but on the loans the
  value actually carries, which the checker follows into and out of memory.
  A reference to callee frame storage written into caller storage is still
  rejected at the store (`E5004`). Diagnostics therefore speak in loans rather
  than in region subtyping, which is a different mental model from Rust's.
- **Not a fix for everything.** A closure still captures a whole local, two
  methods that touch disjoint fields still borrow all of `self` (the callee
  sees only the signature), and a self-referential struct is still impossible.
  This RFC does not claim otherwise.

## Rationale and alternatives

**Chosen: regions are names for loan sets, checked where loans are visible.**
The checker already computes, for every place, the set of loans it may hold, and
its analysis is flow sensitive. A region is a name for one of those sets. This
keeps the feature inside the phase that can prove it, needs no subtyping, and
cannot reproduce the class of unsoundness that variance introduces.

**Rejected: regions in type identity with Rust-style subtyping and variance.**
That design needs a subtyping relation, variance inference, placeholder
regions, a leak check, and a canonicalization step; it is where Rust's worst
soundness bug lives (variance plus implied bounds on nested references,
rust-lang/rust#25860). Seal has no owning pointer, no `Box<dyn>` default, no
auto traits and no GATs, so the machinery would buy nothing the loan set does
not already provide.

**Rejected: annotations only on functions.** A struct that stores a reference is
an API boundary too; without `Held<'a>` the field's contract is invisible and
every function that passes a `Held` falls back to the union rule.

**Rejected: mandatory annotations.** Requiring a region on every signature
would reject 132 standard-library functions and every existing program. The
feature has to be additive to be adoptable.

**Rejected: Rust's rule that eliding an output region with several inputs is an
error.** That rule exists because Rust has no sound default; Seal has one — the
union — and it is what the compiler already assumes. Keeping it is both the
compatibility guarantee and the honest description of today's behavior.

**Rejected: fixing only the analysis (Polonius-style) without syntax.** The
analysis is already flow sensitive; the remaining gap is informational and
inter-procedural. No analysis can invent which parameter the callee's body
borrowed from; only the signature can say it.

**Rejected: `borrow(x)` or keyword-based naming instead of `'a`.** It reads
worse in a type (`*borrow(x) T`), does not compose with `&`-less reference
syntax, and has no ecosystem precedent. `'a` is the market standard, is one
token, and the lexer already distinguishes it from a character literal.

**Rejected: regions as type parameters.** It would make `Held<'a>` and
`Held<'b>` different instantiations for monomorphization and layout, which is
useless work and a source of code-size blowup.

**Rejected: no outlives bounds.** Without `'b: 'a`, a function whose result may
borrow from either of two arguments cannot be written at all; the two cases
would need two functions.

## Prior art

**Rust.** The closest system, and the source of every lesson this design uses.
Non-lexical lifetimes made regions flow-sensitive only inside a body; Polonius
alpha (nightly, 2026) extends that to outlives relationships, while Seal's
checker is already flow sensitive over loans. Rust's elision rules (three rules,
with `&self` preferred) are the origin of the miselision reports (internals
6205, rust-lang/rust#42287), which this RFC avoids by never preferring `self`.
Rust's variance rules (`&'a T` covariant, `&'a mut T` covariant in `'a` and
invariant in `T`, `dyn Trait + 'a` covariant in `'a`, `fn(T)` contravariant)
are the specification this RFC deliberately does not need. Drop check
(RFC 769, RFC 1238) and `PhantomData`/`#[may_dangle]` are the price of a
generic `Drop`; Seal's drop is already a use of the value, so the loan stays
live through the destructor without a parametric rule. Higher-ranked bounds
(RFC 387, RFC 3216) exist to quantify over caller-chosen regions in function
pointers and closures; this RFC adopts implicit universal quantification for
function-pointer types and keeps explicit `for<'a>` available. Return-position
`impl Trait` capture rules in Rust 2024 (`+ use<'a>`) are the clean statement of
the principle that a signature must be self-describing. Rust's lifetime
usability studies (Coblenz et al. 2021; arXiv 2301.02308; REVIS arXiv
2309.06640) motivate the two-span diagnostics and the inlay hints.

**Cyclone.** A region-based language with explicit region names and
region-polymorphic functions, where regions are used to reclaim memory rather
than to prove aliasing. It establishes that named regions compose, but its
regions are allocation lifetimes, not loan sets, so the typing rules do not
transfer.

**Polonius.** The formulation "origins are sets of loans, related by subset" is
the formal core this RFC borrows; the contract check is a subset check between
named sets.

## Unresolved questions

None blocking. The decisions below are recorded so review can challenge them
explicitly rather than rediscover them:

1. **Region-list position in `TyKind::Adt`.** Chosen: a dedicated `regions`
   list beside type `args`. Alternative: a hybrid `Substs` holding both. The
   dedicated list keeps `SubstsId` (and therefore monomorphization) untouched.
2. **`for<'a>` surface.** Chosen: free regions in a function-pointer type are
   universally quantified implicitly; explicit `for<'a>` is accepted and
   printed by the IDE when it helps. Alternative: require `for<'a>` always;
   rejected as noise for the common case.
3. **`dyn Trait + 'a`.** Chosen: accepted and checked only when it constrains
   data reachable through the object; it never becomes a silent `'static`
   default.
4. **Trait region parameters.** Chosen: allowed, since generic associated types
   do not exist yet and a trait that lends data needs a place to name the
   region. Object safety is unchanged because regions are erased from vtable
   identity.
5. **FFI.** Chosen: regions are accepted, erased and not checked in an
   `extern "c"` signature; documented as documentation-only.
6. **Closure signature binders.** Chosen: out of scope for this RFC; closures
   keep inferred signatures. A later RFC can add `for<'a> |...|` without
   changing the region model, because a closure type is an ordinary aggregate.

## Edition and deprecation impact

No new edition and no deprecation. An unannotated program keeps its exact
meaning, so the feature is edition independent. The memory model's decision D5
("regions are inferred") is rewritten to "regions are inferred by default and
may be named by the programmer"; that is a documentation change that follows
the implementation, not an edition boundary. No existing surface is removed.

## Compatibility and migration

- **Source.** Every existing program compiles with its current meaning. The 132
  standard-library signatures that return references are untouched unless a
  later phase chooses to annotate them for precision; annotation is a separate,
  reviewable change.
- **Manifest, lockfile, compile plan, registry, ABI.** Unchanged. Regions are
  erased before layout and monomorphization, so no artifact changes shape.
- **Migration.** Optional and incremental. A user who hits a conservative call
  site annotates the callee; the compiler's suggestion writes the annotation.
  Removing the annotation restores today's behavior, so rollback is deleting
  text.
- **Tooling.** The IDE renders regions; an old tool that ignores them reads the
  signature exactly as it does today (regions are trailing metadata in the
  rendered type).

## Security and safety

This feature does not add `unsafe`, I/O, network, process, or secret handling.
The safe-code guarantee is unchanged:

- An unannotated signature keeps today's conservative rule, so no program gains
  a weaker check.
- An annotated signature is checked in the callee, so a wrong annotation is
  rejected instead of being trusted by callers. The call site can only become
  *less* restrictive than the union when the callee proved the corresponding
  region does not reach the result.
- Erasure cannot hide a loan: regions are erased from types, never from the
  loan table. The checker still sees every loan, every live place, and every
  conflict.
- FFI regions are not a guarantee; they are documentation, and the RFC says so
  in the guide and in the reference.

## Testing and acceptance

The matrix is by concern and by layer. Every row names the layer that proves it.

| Concern | Layer | Evidence |
|---|---|---|
| `'a` token versus character literal | lexer unit | `'a'`, `'\''`, `'a`, `'a1`, `'_'`, `'_` |
| Region grammar and spans | parser unit | each form above, malformed lists, round trip |
| Name resolution and hygiene | HIR unit | declared, undeclared, duplicate, unused, macro-emitted `'a`, shadowing |
| Erasure and type equality | ty unit | `*'a T` vs `*'b T` equal; `Adt` with regions equal; layout equal |
| Guards on erasure | mono/codegen unit | codegen receives no non-erased region |
| Contract accepted | borrowck integration | body returns the named parameter |
| Contract rejected | borrowck integration | body returns the other parameter (`E5018`) |
| `'static` contract | borrowck integration | return static (ok), return local (`E5004`/`E5021`) |
| Call-site precision | end to end | the four false-positive programs in Motivation now compile and run |
| Compatibility | end to end | whole existing suite; `examples/stdlib` 408 tests |
| Struct contract | typeck + borrowck | `Held<'a>` construction, field read, wrong initializer and wrong assignment (`E5020`) |
| Outlives bound | borrowck + end to end | `'b: 'a` accepted, call-site subset failure (`E5019`) |
| Trait object | end to end | `dyn Trait + 'a` dispatch, contract preserved |
| Function pointer | end to end | `func(*'a T) -> *'a T` call, implicit `for<'a>`, captured region (`E3151`) |
| Lending trait | end to end | `Deref`/`Index` implementation checked against `-> *'a Target`, and the returned view keeps only the pointee's loan |
| Closure capture | end to end | capture by reference and a result that borrows from the environment |
| Supermacro | driver | a macro that emits `'a` cannot capture the caller's `'a`; `to_stream` prints the region |
| FFI | typeck + codegen | region accepted, ABI identical, no contract check |
| Determinism | driver | byte-identical output across runs and across clean/incremental builds |
| IDE | ide unit | hover, signature help, inlay hint, completion |
| Docs | doc test | `docs/language/lifetimes.md` examples compile; explain pages exist |

A test that only compiles is not evidence of behavior: every contract row
asserts the exact diagnostic code, both spans, and the suggestion text, and
every accepted row runs the program and checks its result.

Acceptance is the Definition of Done of the implementation plan below, plus a
clean `cargo fmt`, `cargo clippy --release --workspace --all-targets` and
`cargo test --release --workspace`, the stdlib suite, and `seal stdlib verify`
with an updated digest.

## Implementation plan

Eight phases in dependency order. Each phase names the files and symbols it
touches, the tests that prove it, and the state that lets the next phase start.
No phase leaves a `TODO`, a stub, a crash, or a public surface that a later
phase makes correct.

### Phase 1 — Region representation and erasure (no surface)

**Status:** implemented and verified. `crates/ty/src/region.rs` owns
`RegionKind`, `RegionParamId`, `RegionVid`, `RegionList`, `erase_regions`,
`same_type`, `substitute_regions` and `is_region_erased`; `TyKind::Ref`,
`TyKind::Adt` and `TyKind::Dyn` carry their region or region list; substitution,
normalization and inference preserve regions on rebuild and ignore them on
comparison; monomorphization erases at `Specialize::specialize`, validation
rejects a surviving region (`MonoValidationError::RegionType`), and code
generation asserts erasure. Evidence: `cargo test --release --workspace` green,
`seal test --project examples/stdlib` 408 passed, `stdlib verify` matches.

**Implementation**

- New `crates/ty/src/region.rs`: `RegionKind { Static, Param(RegionParamId),
  Infer(RegionVid), Erased }`, `RegionParamId { def, index, name }`,
  `RegionVid`, and the interned `RegionList` used by aggregates and object
  types. The name is carried for rendering only and is the identifier without
  the leading `'`, exactly as `ParamTy` carries its declared name.
- `crates/ty/src/kind.rs`: `Ref { kind, region, pointee }`, `Adt { adt, args,
  regions }`, `Dyn { trait_def, args, bindings, region }`.
- `crates/ty/src/ctxt.rs`: new `ref_ty_with_region`, `adt_ty_with_regions`,
  `dyn_ty_with_region`, `region_list`/`region_list_items`, and the
  region-bearing field accessors; `ref_ty_with`, `adt_ty_with`, and
  `dyn_ty_with` keep their signatures and build the erased form, so the 186
  existing construction sites are untouched. New `erase_regions(TyId)`,
  `same_type(TyId, TyId)`, `substitute_regions`; `substitute` preserves
  regions. Until phase 2 opens the surface, every reference the compiler builds
  internally uses `RegionKind::Erased`, so nothing observable changes.
- `crates/ty/src/infer.rs`: `unify` compares `same_type` and never relates
  regions; `template.rs` and `normalize.rs` key their tables by erased type.
- `crates/ty/src/display.rs`: print `'static`, a named region by its index, and
  `'_` for `Infer`/`Erased`.
- `crates/mono/src/substitute.rs` and `crates/codegen/src/*`: call
  `erase_regions` at the boundary; debug-assert that no `Param`/`Infer` region
  reaches codegen.
- Every `TyKind::Ref`/`Adt`/`Dyn` match outside the new module adds the new
  fields (matching `..` where the region is not read).

**Tests**

- Unit tests in `crates/ty/src/tests` for: interning keeps `*'a T` and `*'b T`
  distinct while `same_type` is true; layout, `is_copy`, `is_sized`,
  `needs_drop` and `contains_reference` ignore regions; erase is idempotent and
  commutes with substitution; an aggregate with two region lists has one layout.
- A `seal-mono` test builds a generic function with a region-bearing reference
  and asserts exactly one instance and one layout, with no region in
  `MonoMir`.
- The whole existing suite, plus the determinism tests in
  `crates/driver/src/tests/determinism.rs`.

**Exit criteria**

`cargo test --release --workspace` green, `seal test --project examples/stdlib`
408 passed, no observable change in any artifact, and no region reaches
monomorphization or code generation.

### Phase 2 — Region syntax and function contracts (vertical slice)

**Status:** implemented and verified. `TokenKind::Lifetime` distinguishes `'a`
from `'a'`; the AST carries `Region`, `RegionParamDecl`, `RegionOutlives`, and
`TypeKind::Pointer.region`; the parser accepts `<'a, 'b: 'a, T>`, `*'a T`,
`*mut 'a T`, `'_`, `'static`, and `where 'a: 'b`; HIR resolves names with
hygiene, records `RegionParamDef` (with its span) and `Generics::outlives`, and
reports `E3144`-`E3150`; `crates/borrowck/src/regions.rs` checks the return
contract (`E5017`, `E5018`, `E5021`) and the call-site outlives bound
(`E5019`), and `holds.rs` filters a call result by the regions the callee's
signature relates to its arguments. Evidence: `crates/driver/tests/regions.rs`
(13 tests, including the four motivating programs), `cargo test --release
--workspace` green, `seal test --project examples/stdlib` 408 passed.

**Implementation**

- `crates/lexer/src/token.rs`, `scan.rs`: `TokenKind::Lifetime`; `'` followed by
  an identifier that is not terminated by `'` is a region token; `'a'`,
  `'\''`, `'\u{1F600}'` remain characters.
- `crates/ast/src/ty.rs`, `generics.rs`: `Region { name, ctx, span }`,
  `TypeKind::Pointer { region, pointee, mutable }`, region parameters in
  `GenericParams`, `RegionParamDecl { name, ctx, bounds, span }`,
  `WherePredicate::Outlives { longer, shorter, span }`.
- `crates/parser/src/types.rs`, `generics.rs`: parse `<'a, 'b: 'a, T>`, `*'a T`,
  `*mut 'a T`, `'_`, `'static`, `where 'a: 'b`; precise spans for E3144–E3150.
- `crates/hir/src/generics.rs`, `lower/generics.rs`, `signature.rs`: a
  `RegionParamDef` with `ctx` and index, flattened after the parent `impl`'s
  parameters; resolution in the item scope; the signature records them beside
  the type parameters.
- `crates/hir/src/lower/types.rs` and `generics.rs`: `lower_region` resolves
  every written region in the item scope (`'_` allocates a fresh
  `RegionKind::Infer`, `'static` is fixed, a declared name becomes
  `RegionKind::Param`), `register_generics` records the region parameters and
  rejects a duplicate or a `'static` declaration, and `lower_owner_bounds`
  records inline and `where` outlives bounds in `Generics::outlives`.
- `crates/hir/src/lower/bodies.rs`: the signature check reports an unused
  region parameter (`E3146`) and `'_` on a result with several input references
  (`E3145`).
- `crates/borrowck/src/regions.rs`: the return contract is a forward dataflow
  over the MIR. Each local carries the set of regions its value may hold; a
  borrow carries the region of its reference type, a call carries the regions of
  the arguments its signature relates to the result, and an aggregate carries
  the union of its operands. At `Return`, every region must be named by the
  result type, be covered by an outlives bound, or be `'static`.
- `crates/borrowck/src/holds.rs`: a call to an annotated callee stores only the
  loans of the arguments whose declared types mention a region the result names;
  an unannotated callee keeps the union of every argument.
- `crates/borrowck/src/report.rs` and `crates/error-codes/src/lib.rs`: `E3144`,
  `E3145`, `E3146`, `E3147`, `E3148`, `E3149`, `E3150`, `E5017`, `E5018`,
  `E5019`, `E5021`, each with two spans and a compiling suggestion.

**Tests**

- Lexer and parser units for every form and every malformed variant, including
  `'a'` versus `'a`, `'_'` versus `'_`, and a character literal that contains
  an identifier-like character.
- HIR: declared, undeclared, duplicate, unused, macro-emitted `'a`, shadowing.
- Driver end to end: the four Motivation programs compile and return the
  expected value; the contract violations produce exactly `E5017`, `E5018`,
  `E5019`, `E5021` with the documented spans; an unannotated signature keeps
  its union behavior; `'_` on the result of a multi-input function is `E3145`.
- `cargo test --release -p seal-driver --test stdlib_macros` (macros that emit
  signatures keep working), and `seal test --project examples/stdlib`.

**Exit criteria**

A programmer can write a region-annotated function, get the precise call site,
and get a checked contract; unannotated code is byte-for-byte unaffected.

**Decisions taken during implementation**

- The contract is checked in the borrow checker, not in the type checker: the
  checker already computes, for every place, the loans it may hold, and the
  region a value carries is exactly that set. The type checker only resolves the
  written names.
- `E5019` compares the owners the arguments borrow from, not the argument
  positions: two arguments that borrow the same owner satisfy the bound, and two
  arguments that borrow different owners do not.
- `RegionParamDef` carries the declaration span, so `E3146` points at the
  parameter the author must remove.

### Phase 3 — Aggregates, aliases, methods, and impls

**Status:** implemented and verified. An aggregate, a union, an enum, and a type
alias declare region parameters; every occurrence of the type names its region
list positionally, `Held<'a>` being one entry and `Pair<'a, 'b>` two. A struct
literal, a variant call, and a union literal bind the list from three sources in
order: written arguments (`Held::<'a> { ... }`), then the expected type of the
binding, then the regions of the initializers. Region arguments may not appear
in a turbofish or after the member of a qualified path; that is `E3152`, the same
code a wrong argument count uses, because `E3151` stays reserved for the
function-pointer binder of the phase that introduces it.

**Implementation**

- `crates/ast/src/generics.rs`: `GenericArgs` stores the region list ahead of
  the type arguments and bindings, matching the declaration order.
- `crates/parser/src/generics.rs`: region arguments parse before type arguments
  and are `E1002` after them, so the positional reading is the only one.
- `crates/hir/src/lower/generics.rs`: `lower_region_arguments` resolves written
  regions, `instance_region_arguments` fills an instance whose arguments are not
  written with one erased region per parameter, `report_region_argument_count` is
  `E3152`, and `check_region_parameters_used` is `E3146` for an aggregate field
  and for an alias target.
- `crates/hir/src/lower/aliases.rs`: expansion applies the written region list to
  the alias target, so `type View<'a> = *'a i32` yields `*'a i32` and the field
  that names it keeps the contract.
- `crates/ty/src/region.rs`: `substitute_regions` and `apply_region_list` replace
  a parameter only when the parameter belongs to the type being substituted, so
  a nested aggregate keeps its own list; `is_region_erased` treats an instance
  list of erased entries as erased.
- `crates/typeck/src/checker/aggregate_regions.rs`: the checker binds the literal's
  list, keeping the written regions and filling the rest from the expected type
  and then from the initializers, where a literal or a constant is `'static`.
- `crates/borrowck/src/regions.rs`: `check_aggregate` proves each initializer
  against the field's declared region (`E5020`) and `check_field_write` proves
  the same for an assignment that writes one field, because a field keeps its
  promise for the whole life of the value. A field read yields the field's own
  region, and a destructor keeps that region live to the drop site.
- `crates/mono/src/validate.rs`: a monomorphic aggregate erases its field types
  before validation, since an instance carries no contract and its fields cannot
  either.

**Decisions**

- The contract is checked in the borrow checker, not in MIR lowering: MIR
  lowering emits no diagnostics, and the region of an initializer is a fact the
  borrow checker already computes. The check therefore lives where the data it
  needs lives.
- An instance whose arguments are not written carries one erased region per
  declared parameter instead of the declaration's parameters, so no type names a
  parameter that is not its own. Substitution is owner-aware for the same reason.
- A field write through a place is checked as well as a construction. Without it
  a field could hold a borrow its type never promised, and the precise field read
  this phase introduces would trust a broken promise.
- A write into one field of a local joins the field's regions with what the
  local already carried: the analysis tracks a local as a whole, so the join is
  the sound over-approximation.

**Tests**

- `crates/driver/tests/regions.rs`: construction, field read, wrong initializer
  (`E5020`), wrong assignment (`E5020`), two independent regions, a `'static`
  promise satisfied by a literal and violated by a frame borrow, an enum payload,
  a union field, an alias, a method of `impl<'a>`, a generic `Pair<'a, T>`, a
  region argument count mismatch (`E3152`), an unused aggregate parameter
  (`E3146`), a turbofish region (`E3152`), and a destructor that keeps the borrow
  live (`E5001`).
- `crates/parser/src/tests/generics.rs`: region arguments before type arguments,
  rejected after them.
- `crates/ty/src/region.rs`: owner-aware substitution, an instance list of erased
  regions.
- The full suite and the stdlib.

**Exit criteria**

Every aggregate form carries a contract that the checker proves at construction
and at every field write, and consumes at field access, with no layout change.

### Phase 4 — Traits, trait objects, function pointers, closures

**Status:** phase 4 implemented and verified, slices 4a-4f. The
phase is split into slices 4a-4f below, in dependency order. Each slice ends
implemented, tested, and committed on its own.

**Already true when the phase starts** (verified against the compiler at the
end of phase 3): `trait Fetch<'a> { ... }` registers `'a` in the trait's
`Generics` and parses; `impl<'a> Fetch<'a> for Data` lowers and matches the
implementation; region parameters on methods of an impl already work. What is
missing is every consumer of that list: bounds, trait objects, pointer types,
and the call sites.

**Known defects to fix inside this phase**

- D1: `trait_types_compatible` (`crates/hir/src/lower/items.rs`) compares two
  `TyId`s with `==` instead of `TyCtxt::same_type`, so an implementation whose
  signature is identical to the declaration still reports `E2024`. Reproduced
  with `impl<'a> Fetch<'a> for Data` in phase 3.
- D2: `reject_trait_region_arguments` (`crates/hir/src/lower/generics.rs`)
  reports `E3152` for `T: Fetch<'a>`. Slice 4b replaces it with the lowering the
  bound needs.
- D3: `E5022` is documented here but has no constant in
  `crates/error-codes/src/lib.rs` yet; the code and its `ALL` entry arrive with
  slice 4b.

#### Slice 4a — Region lists on trait references and objects

**Status:** implemented and verified. `TraitRef` and `TyKind::Dyn` carry the
list, every region operation handles it, and every producer still writes an
empty list, so no behavior changed.

**Decisions**

- `TraitRef` compares and hashes by `trait_def`, `self_ty`, `args`, and
  `bindings` only, in a manual `PartialEq`/`Eq`/`Hash`. Deriving the traits would
  put the region list in the identity of selection, coherence, and vtables; the
  manual form keeps those region-blind by construction instead of by discipline.
- The list keeps its length when erased: one erased entry says the instance
  promises nothing at that position, which is what a field or method type reads.
- `collect_regions` reports the object's own region and the entries of its list,
  because both describe the data the value reaches.

**Implementation**

- `crates/ty/src/generics.rs`: `TraitRef` gains `regions: RegionList`, with
  `new` keeping `RegionList::EMPTY`, `with_regions`, and a manual
  `PartialEq`/`Eq`/`Hash` that ignores the list, so selection, coherence, and
  vtable lookup stay region-blind by construction.
- `crates/ty/src/kind.rs`: `TyKind::Dyn` gains `regions: RegionList` beside the
  existing `region`, which stays the region of the reachable data.
- `crates/ty/src/ctxt.rs`: `dyn_ty_with_regions(trait_def, args, bindings,
  regions, region)` is the constructor; `dyn_ty_with` and `dyn_ty_with_region`
  delegate with an empty list. `dyn_trait_refs` and `instantiate_supertrait`
  carry the list into the `TraitRef` they build.
- `crates/ty/src/region.rs`: `erase_regions`, `is_region_erased`,
  `collect_regions`, and `substitute_regions` handle the new list, through two
  helpers: `erase_region_list` and `substitute_region_list`. `same_type` keeps
  comparing erased forms.
- `crates/ty/src/{display,infer,normalize,substs}.rs`: every match on
  `TyKind::Dyn` that destructures fields adds the list and passes it on; display
  renders `dyn Trait<'a> + 'b`.

**Tests**

- `crates/ty/src` unit tests: two trait references that differ only in the
  region list are equal and hash equal; erasing a list keeps its length; a
  substitution replaces an owner's region inside the list; a `Dyn` with an empty
  list interns to the same `TyId` as the old constructor produced.

**Exit criteria**

`seal-ty` builds with the new lists and every existing test passes; no behavior
changes, because every producer still writes an empty list.

#### Slice 4b — Bounds and implementation headers name regions

**Status:** bounds, supertrait references, impl headers, and trait paths in
queries now carry the written list, `E2024` no longer fires on an identical
signature, and `E3146` covers a trait. `E5022` is defined but not emitted yet;
see the open item below.

**Decision — `E5022` compares region positions**

Two sides of an implementation name their own declarations, so a region cannot
be compared by identity: the trait's `'a` and the implementation's `'a` are
different `RegionParamId`s that promise the same thing. The check therefore
compares the position of each region parameter, in the order the type lists
them, and compares `'static` and an erased region by themselves. A method that
writes the trait's second region where the trait declares the first is `E5022`;
a method that repeats the declared position passes. `E2024` still owns every
structural difference, and it fires first.

**Implementation**

- `crates/hir/src/lower/generics.rs`: `LoweredTraitPath` gains `regions`;
  `lower_bound_trait_path` lowers the list with `instance_region_arguments`
  instead of calling `reject_trait_region_arguments` (removed), and builds
  `TraitRef::new(...).with_regions(list)` for a bound, a supertrait, an impl
  header, and an object.
- `crates/hir/src/lower/items.rs`: `check_trait_method` instantiates the
  declared signature with the impl header's region list through
  `substitute_regions(trait_def, ty, list)`, then compares with regions
  preserved, so a method that writes a different region for the same parameter
  is `E5022`, and one that writes the declared region passes. `D1` is fixed by
  comparing with `same_type` where the regions are already equal.
- `crates/hir/src/lower/generics.rs`: `check_region_parameters_used` (`E3146`)
  covers a trait whose region no method signature mentions.
- `crates/error-codes/src/lib.rs`: `E5022`, with its `ALL` entry and the
  contiguity test updated.

**Tests**

- Driver tests: `T: Fetch<'a>` with a matching return (`E5018` gone, program
  runs); an impl that writes `*'b` where the trait declares `*'a` (`E5022`); a
  trait region parameter that no method uses (`E3146`); a region argument count
  mismatch on a trait (`E3152`); the existing `E2024` tests still pass (`D1`).

**Exit criteria**

A generic function whose bound names a region returns the value at that region
and the borrow checker proves it; the implementation must declare the same
contract.

#### Slice 4c — `dyn Trait + 'a`

**Status:** implemented and verified. `*'a dyn Fetch<'a> + 'a` parses, lowers,
dispatches, and keeps its contract: a view read through the object lives only
while the owner does. An object that writes no region keeps the erased contract
and runs unchanged.

**Decisions**

- The region lives on `TraitPath`, not on a new `TypeKind::Dyn` shape, so every
  existing site that reads a trait path keeps working. Only the `dyn` lowering
  reads it; a bound rejects it with `E3152`, because a requirement names a trait
  and not data.
- The `dyn` lowering clears the field before it reuses the path, so the bound
  check the object still runs does not report the object's own region.
- Monomorphization compares a dynamic call's parameters and result with
  `same_type`. The declaration names the trait's regions and the call site names
  the object's, so an identity comparison rejected every call through an
  annotated object; the comparison now erases them, as every structural
  comparison does.

**Implementation**

- `crates/ast/src/ty.rs`: `TypeKind::Dyn` carries the trait path and an optional
  region, because `dyn Trait + 'a` names two things: the trait's arguments and
  the region of the reachable data.
- `crates/parser/src/types.rs`: `parse_dyn_trait_path` accepts one trailing
  `'region` and keeps rejecting a second trait; anything else after `+` stays
  `E1002`. `TypeKind::Dyn` is updated at every construction site.
- `crates/hir/src/lower/types.rs`: the object is built with
  `dyn_ty_with_regions`, and a written `+ 'a` fills `region`; an omitted one
  stays erased.
- `crates/typeck/src/checker/dynamic.rs`, `coerce.rs`: an unsizing cast to
  `dyn Trait + 'a` requires the value's region to satisfy `'a`, and the object
  type keeps the written region.
- `crates/borrowck/src/regions.rs`: `collect_regions` already reads `Dyn.region`,
  so a value of type `*dyn Trait + 'a` carries `'a`; a call through it maps the
  receiver like any other argument.

**Tests**

- Driver tests: `*dyn Fetch + 'a` dispatch with a contract; the returned view
  freezes only the owner at `'a`; a dynamic call cannot free an argument the
  result uses; a `dyn Trait` without a region keeps the erased contract.

**Exit criteria**

A trait object states the region of the data it reaches, the checker proves it at
the cast, and dispatch keeps that contract with an unchanged vtable layout.

#### Slice 4d — Function pointers, `for<'a>`, and `E3151`

**Status:** implemented and verified. `for<'a>` parses and lowers. The pointer
is universal over its regions: the stored type carries none of them, and a
region from the declaration around the type is `E3151`.

**Decisions**

- The binder lives on `TypeKind::FnPtr` as `for_regions`. The lowering pushes
  its names on a stack that region lowering consults first, so a bound name
  lowers to an erased region. `lower_region` stays the only place that resolves
  a name, so `'static`, `'_`, and an undeclared name keep their rules.
- A region that survives the binder names the declaration around the type. The
  pointer would then be tied to one caller's loan, which the type cannot
  promise, so the lowering reports `E3151` and points at the type.
- A call through a pointer keeps the rule of a direct call: the result carries
  the arguments' regions. That is conservative, and it does not need an
  identity for a region the pointer erases.

**Implementation**

- `crates/ast/src/ty.rs`: `TypeKind::FnPtr` carries the regions its `for<...>`
  binder declares, empty when unwritten.
- `crates/parser/src/types.rs`: `for<'a, 'b> func(...)` before a function-pointer
  type; `for` on a C signature (`FnSig`) is `E1002`.
- `crates/hir/src/lower/types.rs`: a pointer type is its own region scope. A
  written binder declares its names there; without one, the binder is implicit
  and binds every region the pointer type names. A region that resolves to an
  enclosing declaration is `E3151`, because the pointer would capture a caller's
  loan without naming it.
- `crates/ty/src/fn_ptr.rs`: `FnPtrDef` keeps the parameter and result types as
  written, so they already carry regions; identity and `matches` erase them.
- `crates/mir`, `crates/borrowck/src/regions.rs`: a call through a function
  pointer maps its regions like a direct call, using the callee's signature.

**Tests**

- Driver tests: a pointer type with `for<'a>` and one without; a pointer called
  twice with different regions keeps each call's loans separate; a pointer type
  inside `func f<'a>` that names `'a` is `E3151`.

**Exit criteria**

Every function-pointer type states its own regions, and a call through one maps
regions exactly like a direct call.

#### Slice 4e — Calls through a bound, a `dyn`, and a closure

**Status:** implemented and verified. Every dispatch form carries the contract
of its declaration. A call through a bound substitutes the bound's regions, a
dynamic call substitutes the object's, and a closure result names the loan of
its environment.

**Decisions**

- The mechanism of slices 4a-4c already routes a bound call and a dynamic call
  through `same_type` and the call-site mapping of slice 2, so this slice adds
  no new path. Its work is the proof: five driver tests cover the bound, the
  object, two calls that choose different regions, a closure, and a loan that
  is not attributed to another variable.
- A closure that returns a reference to a captured value keeps the loan of its
  environment. A later write to the owner is `E5001`, and a write to an
  unrelated variable is accepted.
- Monomorphization accepts a trait-method call without comparing signatures and
  validates a closure instance by identity, so neither needs an erasure here.
  The dynamic case erased in slice 4c is the only one that compared a
  signature.

**Implementation**

- `crates/typeck/src/checker/{call,method,dynamic}.rs`: a trait-method call
  substitutes the bound's region list into the method signature, and a dynamic
  call does the same from the object type.
- `crates/borrowck/src/regions.rs`: `check_contract` and the call-site mapping
  cover `CallTarget::TraitMethod` and the closure forms beside `Direct`, so the
  result names only the regions the callee's signature names.
- `crates/hir/src/lower/closure.rs`: a capture by reference gets a fresh region,
  and its loan lives in the closure environment; a closure that returns a
  reference to a captured value keeps it only while the environment lives.
- `crates/mono/src/validate.rs`: a monomorphic instance erases the regions of a
  trait-method instance and of a closure signature, as it already does for an
  aggregate.

**Tests**

- Driver tests: a region-bearing trait method called through a bound; the same
  through `dyn`; a closure that returns a reference captured from its
  environment, accepted while the environment is alive and rejected after it;
  the closure's captured loan is not attributed to an unrelated variable.

**Exit criteria**

All dispatch forms carry and check regions, and no closure call leaks a region
from its environment into the result.

#### Slice 4f — Standard library call sites and documentation

**Status:** implemented and verified. `Deref`, `DerefMut`, and `Index` declare a
region, and a view returned through a dereference names the owner's loan: a
write to the owner while the view lives is `E5001`.

**Decisions**

- The region lives on the compiler-provided trait, through
  `create_region_trait`, which adds the parameter with `Generics::with_regions`.
  Every check that reads a trait declaration then sees a normal region
  parameter, and the implementations write the same contract a source trait
  would.
- The receiver stays `*Self`; the contract is on the return, `*'a Target` or
  `*'a Output`. A region on the receiver would name the same loan twice.
- The implementations write the region: `impl<'a, T: ?Sized> Deref<'a> for *'a T`
  for checked references, and the `Box` and `String` forms name the region of
  their receiver. `Box::deref` returns `*'a T` from `self.as_ref()`.
- `stdlib/stdlib.toml` digest moved with the files.

**Implementation**

- `stdlib/core/src/ptr.sl`, `boxed.sl`, `string.sl`, `vec.sl`: annotate the
  `Deref`, `DerefMut`, and `Index` declarations and implementations, so a
  canonical view is a written contract rather than a built-in exception. Update
  `stdlib/stdlib.toml` if the digest covers these files.
- `docs/rfcs/0003-lifetime-annotations.md`: record each slice's decisions and
  set the phase status.

**Tests**

- `seal test --project examples/stdlib` (408 tests at the end of phase 3), plus
  a new stdlib test that reads through a `Deref` view and frees the owner after
  the view ends.

**Exit criteria**

Every dispatch form and function-pointer type carries and checks regions, the
standard library uses the feature at its canonical call sites, and object safety
and vtable layout are unchanged.

### Phase 5 — `'static`, globals, FFI, and the raw layer

**Status:** implemented and verified.

**Decisions**

- `'static` already worked in every position this phase names: an aggregate
  field (`view: *'static i32`), a return type, and a `const` that holds a
  reference to another constant. The phase proves them and keeps them.
- A C signature carries no region: the header accepts `<'a>`, and the
  declaration checks nothing about it. The region is accepted and then erased;
  it does not change the ABI. The type itself still follows the C rules, so
  `E3084` rejects a checked reference, `E3148` rejects a region on `*raw T`, and
  `E3093` stays for a type parameter, which C cannot specialize.
- A function that returns a reference to a local is `E5004`, as before.

**Implementation**

- `'static` in every type position, including aggregate fields and function
  pointers; a `static` or `const` value has `'static` regions.
- `crates/const-eval`: a reference in a constant is `'static`; a shorter region
  in a `const` is rejected with `E5021`.
- `crates/typeck/src/checker/ffi.rs`: a region in an `extern "c"` signature is
  accepted, erased, and not checked; documented in `docs/language/ffi.md`.
- `*raw T` rejects a region with `E3148`; `static mut` keeps `E5012`.

**Tests**

- Returning a static (accepted), returning a local (`E5004`/`E5021`), a const
  holding a reference, an `extern "c"` signature with a region and an unchanged
  ABI, a raw pointer with a region (`E3148`), and `static mut` return.

**Exit criteria**

Program lifetime is expressible and checked everywhere it is meaningful, and
neither FFI nor raw pointers gain a guarantee they did not have.

### Phase 6 — Tooling

**Status:** implemented and verified.

**Decisions**

- `crates/ty/src/display.rs` writes every region in source spelling:
  `'static`, `'_`, and a declared name. An erased region writes nothing, so a
  type that carries no contract keeps the spelling it had before regions.
- Every surface that prints a type goes through that renderer, so hover,
  signature help, completion detail, and inlay hints show `*'a T` without a
  second formatter. The `seal-ide` suite passes unchanged.
- `sealc explain` prints the new codes from the catalog, so `E3151` and the
  other region codes carry their guide text with no extra table.
- Completion offers the region names in scope after a quote. A caret that
  follows a quote is `CursorContext::Region`, classified before the rules that
  suppress a position; `scope::collect_regions` then pushes the item's regions,
  `'static`, and `'_`. A value position offers none, so a quote in an expression
  still completes nothing.
- The inlay hint of a type writes the region through the renderer, so an
  inferred region shows as `'_` and a declared one by name. A second hint beside
  the type would repeat it.

**Implementation**

- `crates/ty/src/display.rs` and `crates/ide/src/{hover,signature,inlay_hints,completion}`:
  render `*'a T`, mark `'_`, show the contract in signature help, offer region
  names in completion, and add an inlay hint for an inferred region.
- `crates/lsp/src/convert.rs`: the same through the protocol.
- `sealc explain`: the new codes with the guide-level text.

**Tests**

- IDE snapshot tests for hover, signature help, inlay hints, completion and
  rename; LSP conversion tests; `sealc explain E5018` and friends.

**Exit criteria**

The contract is visible wherever a type is shown, and an inferred region is
discoverable without reading the body.

### Phase 7 — Standard library annotations, documentation, and specification

**Status:** the chapter and the example are written; the memory-model and spec
sections that still say regions cannot be written are not corrected.

**Decisions**

- `docs/language/lifetimes.md` is the chapter: where a region is written, the
  two names every scope accepts, the checks that report a region problem, and
  the erasure rule that keeps a region out of type identity and code
  generation.
- `examples/stdlib/tests/lifetimes.sl` covers a static view, a holder that takes
  one, a `Deref` view, and an exclusive write. It checks clean.
- The standard library writes the contract where it matters: `Deref`,
  `DerefMut`, `Index`, and `IndexMut` declare a region (phase 4f), and their
  implementations name the receiver's. `ptr.sl`, `boxed.sl`, and `string.sl`
  carry the annotated forms, and the digest moved with them.

**Implementation**

- Annotate the standard-library signatures where the contract matters, starting
  with `core::mem`, `core::slice`, `std::vec`, `std::string`, `std::fmt`,
  `std::io`, and `std::boxed`; each annotation is reviewed as a contract, and
  the digest in `stdlib/stdlib.toml` is updated.
- New `docs/language/lifetimes.md`; rewrite D5 in `docs/memory-model.md`,
  S16/S42 in `docs/spec/static-semantics.md`, the table in
  `docs/language/overview.md`, the reference in `docs/types.md`, and the
  grammar entry; set this RFC's status to `Implemented` with evidence.
- A stdlib example (`examples/stdlib/tests/lifetimes.sl`) and a doc test that
  compiles every example in the new chapter.

**Tests**

The whole suite, `seal test --project examples/stdlib`, `seal stdlib verify`,
the doc tests, and a diff review that no annotated signature changed a behavior
(a program that compiled before still compiles and returns the same value).

**Exit criteria**

The language is documented end to end, the standard library uses the feature
where it matters, and the memory model and spec no longer claim that regions
cannot be written.

### Phase 8 — Diagnostics hardening and regression corpus

**Status:** the actionable suggestion and the compile-fail corpus are in place;
the parser fuzz pass over region tokens is not.

**Decisions**

- `E5001` on a view adds a second help that writes the annotation:
  `func f<'a>(value: *'a T) -> *'a T`. A reader who cannot move the assignment
  needs to know that the callee promised more than the caller needed.
- The corpus is `crates/driver/tests/regions.rs`: one compile-fail case for each
  check the phase added (`E3093`, `E3084`, `E3144`, `E3148`, `E3151`, `E3152`,
  `E5001`, `E5004`, `E5022`), with the exact span and message.
- A deterministic robustness pass over malformed region tokens lives in
  `crates/driver/tests/robustness.rs`: an unterminated name, a trailing comma, a
  duplicate name, a broken binder, and an empty list all reach a diagnostic
  without a panic. A coverage-guided fuzzer is not set up.

**Fixes found in review**

- MIR validation compared two type ids directly when it checked a trait-object,
  an unsizing, or an owning-wrapper conversion. A region is not part of type
  identity, so a callee that names one -- `impl<'a, T: ?Sized> Deref<'a> for
  *'a T` -- returns `*'a Circle` while the caller's place holds the erased
  `*Circle`. The two are the same type and the ids differ, so a valid deref
  coercion to a trait object was reported as an internal error and the standard
  library suite could not run. The check now uses `same_type`, and the internal
  error names the body, its item and its location.
- `'_` on a result is resolved where the signature is built
  (`crates/hir/src/lower/bodies.rs`): `'static` with no input reference, the
  single input's region with exactly one, and inferred when several inputs make
  it ambiguous (`E3145` already reports that case). Before the fix the name
  promised nothing and a result that named the one input was rejected.
- A function pointer is universal over its regions and holds no loan. Its
  signature no longer adds regions to the value, and a stored pointer no longer
  looks like a reference that borrows. A call through it therefore continues
  the arguments it passes, and the MIR validator compares the call by shape,
  which also removes the internal error that the region substitution caused.

**Implementation**

- The actionable suggestion: when `E5001`/`E5008` fires at a call site whose
  callee is unannotated and has several reference inputs, the diagnostic names
  the signature and writes the annotation that would unblock the program.
- Compile-fail corpus for every new code, with exact spans and suggestions;
  snapshot tests in the driver; `sealc explain` pages reviewed.
- A fuzzing pass over the parser for region tokens and malformed lists.

**Tests**

Compile-fail snapshots, the fuzz target, the suggestion compiles, and the full
suite.

**Exit criteria**

Every new diagnostic is documented, stable, and actionable; no accepted program
emits a misleading region message.

### Phase 9 — The call site reads the callee's body when the signature cannot

**Status:** implemented and verified.

**Problem.** A result type can carry a reference that its own signature does not
spell: the payload of an error type declared as `enum Error { Name(*str) }`
carries one, and the region is elided where the type is declared. The call site
kept the union of every argument, so a call that borrows a local attached that
local's loan to a value that holds no reference. The loan then escaped the frame
and `E5004` rejected a correct program:

```sl
func plain_free(bag: *Bag) -> Result<(), Error> {
  let _ = bag;
  Result::Ok(())
}

func build() -> Result<(), Error> {
  let bag = make();
  let _ = plain_free(&bag)?;   // E5004: cannot return a reference to `bag`
  Result::Ok(())
}
```

A `Drop` on the local added `E5002` for a move the program never makes, and an
error payload of `String` passed while a payload of `*str` or `*u8` did not: the
union was decided by whether the type contained a reference at all.

**Decisions**

- The callee's body decides whenever it is in this unit, and it decides by
  field: `crates/borrowck/src/sources.rs` summarizes, for every body, which
  parameter positions may reach each field of the returned value. Only those
  arguments' loans travel with that field, so a value that continues `other` in
  its success field keeps no loan in its error field. This is what makes `?` and
  `match` precise: `bag.chain(view)?` binds a value that borrows `bag`, and the
  error path of the same expression does not.
- The rule covers the references a signature spells too. `-> *T` names no
  region, so the body says which argument it returns; the union of every
  argument is not needed to answer that question when a body exists.
- The summary is a may-analysis over parameter positions and field paths: a copy
  keeps what it copies, an aggregate records each field on its own path, a call
  takes the arguments its callee's summary names for the matching field, and a
  read through a pointer carries every parameter, because the pointee could hold
  a reference to anything the caller owns. A borrow of the pointee names the
  pointer's own source instead: `&(*self).value` continues `self`, not every
  argument. The answer is therefore a sound over-approximation of the same
  question the union answered, and can only accept programs the union rejected.
- A callee with no body in this unit -- a dependency, an external function, a
  function pointer, a symbolic bound -- answers `Unknown`, and the call site
  falls back to its signature: the regions the result names, or the documented
  union of every argument. Nothing is guessed. This is why `-> *'a T` still
  matters across a package boundary: the annotation is the only witness there.
- Summaries are a fixed point over the call graph, so a recursive callee
  converges upward instead of recursing.
- The pass runs once per program before the per-body checks and costs no second
  may-name analysis: it reads MIR only.

**Tests**

- `crates/borrowck/src/tests/sources.rs`: a callee that returns no reference
  does not freeze its argument, in free-function and method form; a callee that
  copies the argument's reference still freezes it (`E5004`); a literal result
  carries nothing; a recursive callee reaches both answers; a function pointer
  keeps the union; a signature that spells a reference follows the body it
  returns.
- `crates/borrowck/src/tests/try_expr.rs`: the reported program with `?` is
  accepted.
- `crates/driver/tests/regions.rs`: the reported program builds and exits `0`
  end to end; `?` and `match` over a result that carries a borrow are accepted,
  and the same call without `?` keeps the loan.

### Definition of done

- [ ] All eight phases implemented, tested and committed, each with its exit
      criteria met.
- [ ] `cargo fmt --all -- --check` and
      `cargo clippy --release --workspace --all-targets -- -D warnings` clean.
- [ ] `cargo test --release --workspace` green.
- [ ] `seal test --project examples/stdlib` green and `seal stdlib verify`
      matches the recorded digest.
- [ ] The four Motivation programs compile, run and return the documented
      values, and the contract violations are rejected with the documented
      codes, spans and suggestions.
- [ ] Unannotated code is unchanged: no existing test, example, or stdlib
      signature changed meaning.
- [ ] No region reaches layout, ABI, vtable identity, monomorphization or code
      generation (asserted in code and in a test).
- [ ] Documentation, spec, grammar, memory model, `seal explain`, hover,
      signature help and inlay hints all describe the shipped behavior.
- [ ] The RFC status is `Implemented` with the evidence above.

## Future possibilities

- **Generic associated types and lending iteration.** Regions in associated
  types are the natural next step; the region list on `Projection` is reserved
  for it, and the model (loans, not points) already supports the check.
- **Closure binders.** `for<'a> |x: *'a T| ...` can be added without touching
  the region representation, because a closure type is an ordinary aggregate.
- **Self-referential types.** Out of scope: they need pinning or an `unsafe`
  construction contract, not a region name.
- **Region canonicalization.** If interned region combinations prove costly in a
  large crate, a canonical erased key for query caches is a pure optimization
  behind `same_type`; it changes no surface.
- **Explicit variance annotations.** Not needed by this design. If a future
  owning pointer or a trait-object coercion requires subtyping, the erasure
  boundary is the place to introduce a relation without changing the syntax
  already shipped.

# Dynamic semantics

This chapter defines what an accepted program does when it runs: evaluation
order, values, memory, layout, calls, destruction, panics, and the boundary of
defined behavior. It is the contract a backend must preserve at every
optimization level.

The model is deliberately small. There is no garbage collector, no reference
counting, no unwinding, no hidden allocation, and no threads in language `0.1`.
Every cost and every lifetime is visible in the source or in the static
obligations of [`static-semantics.md`](static-semantics.md).

## Values and evaluation

**D1. Value model.** A value is one of: a scalar (`bool`, `char`, integer,
float), a reference or raw pointer (thin or fat), an aggregate (struct, enum,
tuple, array), a closure environment, a function pointer, or unit. A place
denotes storage holding a value. Reading a place produces its value; writing a
place replaces it. A `Copy` read duplicates bits; a non-`Copy` read in a
move context transfers ownership and leaves the source uninitialized.

**D2. Left-to-right evaluation.** Except for the assignments below, operands are
evaluated left to right before the operation that consumes them. Function
arguments are evaluated left to right. Method calls evaluate the receiver first,
then the arguments left to right; the method body runs after all arguments are
evaluated. A struct literal evaluates fields in source order; an array literal
evaluates elements in source order. A tuple literal evaluates elements in source
order.

**D3. Assignment order.** A simple assignment evaluates the right-hand value
before the target place, so `grid[0] = grid[0] + 1` finishes the read before
`IndexMut` borrows the base. A compound assignment or `++`/`--` evaluates the
target place once first, reads the old value, then evaluates the right-hand side.
The place is not evaluated twice.

**D4. Short-circuiting.** `&&` evaluates its left operand; the right operand is
evaluated only when the left is `true`. `||` evaluates the right operand only
when the left is `false`. The result is always `bool`, and the skipped operand
has no effects.

**D5. Conditions and matches.** An `if` condition is evaluated once. A `match`
scrutinee is evaluated once, then patterns are tested in source order; the first
matching arm whose guard is true runs. An `if let` scrutinee is evaluated once.
A `while let` re-evaluates its scrutinee before every test. A `while` condition
is evaluated once per iteration. A `for` source is evaluated once; both range
bounds are evaluated once, before the first iteration.

**D6. Indexing and slicing.** An index expression is evaluated once and
bounds-checked before the access. A slice range evaluates its bounds once, in
source order, then checks `start <= end <= length`; a violation panics. A
constant out-of-range array index is a compile-time error, not a runtime panic.
An array or slice element access is a place and follows the ordinary read/write
rules.

**D7. Calls and returns.** A call evaluates the callee (unless it is a direct
function item), then the arguments, then enters the body. `return` evaluates its
value and exits the function, running the drops of every exited scope. Falling
off a function body returns its tail value; a body without a tail returns `()`.
A diverging expression (`return`, `break`, `continue`, `panic`, `exit`) does not
produce a value.

**D8. Closures.** Creating a closure captures the places named in its body in
first-mention order. A default capture stores a reference; `move` stores the
value (copying a `Copy` value, moving a non-`Copy` one). Calling a closure
evaluates its arguments and runs the lifted body with the environment as the
receiver. A closure with no captures has a zero-sized environment.

**D9. Integer arithmetic.** Signed integers are two's complement. `+`, `-`, `*`,
unary `-`, and compound arithmetic wrap modulo `2^N`; overflow is defined and
does not panic. Division and remainder panic on a zero divisor, and signed
`MIN / -1` panics. Shift counts are masked to the operand width (`count &
(N-1)`), so a shift by `N` is a shift by zero. Bitwise operators act on the
two's-complement bits.

**D10. Floating point.** `f32` and `f64` are IEEE 754 binary32 and binary64.
Arithmetic, comparisons, and conversions follow IEEE semantics, including NaN
and signed zero. An ordered comparison is false when either operand is NaN;
`!=` is true when either operand is NaN. Floating arithmetic does not trap.

**D11. Equality.** `==` and `!=` compare values, never addresses, and never move
their operands. The structural rules are the table in
[`../types.md`](../types.md#equality). `*str` compares length then bytes;
slices compare length then elements; structs compare fields in declaration
order; enums compare the active variant and its fields. References, trait
objects, function pointers, and closures are not comparable. A `NaN` is not
equal to itself; `-0.0 == 0.0` is true.

**D12. Casts.** A numeric cast reads its operand once and writes only the
destination. Integer narrowing keeps the low bits; widening sign-extends a
signed source and zero-extends an unsigned one. Float-to-integer truncates
toward zero, maps NaN to zero, and saturates at the destination bounds.
Integer-to-float rounds to nearest, ties to even. Float narrowing rounds to
nearest, ties to even, and overflows to infinity. A cast never allocates,
panics, or creates a loan.

## Memory

**D13. Storage classes.** Values live in locals (stack or an equivalent
backend-managed frame), in `static` storage with program lifetime, in
compiler-owned constant allocations, or in explicitly allocated heap storage.
Seal has no implicit heap allocation. The allocation primitives (`seal_alloc`,
`seal_dealloc`, and the standard-library wrappers) are ordinary calls with an
explicit ownership contract.

**D14. References.** A live `*T`/`*mut T` is non-null, properly aligned, and
points to initialized storage of its pointee type for as long as the loan is
live. A reference is a borrowed view, not an owner: copying or moving it does
not copy or destroy the pointee. `*mut T` grants exclusive access; `*T` grants
shared access. The static borrow checker is the proof of D14 for safe code.

**D15. Raw pointers and provenance.** A raw pointer carries an address and, for
a fat pointer, a metadata word. A pointer formed from a reference keeps that
allocation's provenance. `usize`/`isize` casts and `addr`/`expose_addr` observe
an address but do not create a usable provenance; an integer-built pointer may
be compared, tested for null, and stored, but an access through it is outside
the language contract. `with_addr` preserves metadata; `offset_from` requires
both pointers to belong to one allocation. A custom DST pointer carries its
tail's metadata recursively; `len` reads it only when it is a length, and
`data` discards it. Non-wrapping arithmetic is inbounds; wrapping arithmetic may
leave the allocation but an access through the result is still constrained by
D16.

**D16. Undefined behavior.** The following are undefined behavior when reached
through an unchecked operation in `unsafe` or across a foreign boundary:

- dereferencing or writing through a pointer that is null, misaligned, outside
  its allocation, or points to uninitialized or already-freed storage;
- reading or writing a value of the wrong type, or violating the aliasing
  contract of an exclusive reference;
- calling a function through a pointer with the wrong signature or ABI;
- violating a C function's documented ownership, lifetime, or aliasing contract;
- forming a reference that is not valid under D14, or letting a loan outlive its
  storage;
- accessing a `static mut` outside `unsafe`, or through a reference that escaped
  its allowed scope;
- executing a program whose safe static obligations were bypassed by an
  incorrect external declaration.

Undefined behavior is not a runtime error with a specified message. The
compiler may assume it does not occur when optimizing. Safe Seal code that
satisfies the static semantics cannot reach it.

**D17. Dropping.** When a scope exits normally, its locals are dropped in
reverse declaration order, followed by parameters. A struct runs its declared
destructor and then drops fields that need it in declaration order; an enum
drops only the active variant's fields; a union runs its own destructor once and
drops no field, because every field is dropless (D35); an array drops elements
in increasing index order. A custom DST has no automatic scope drop because no
unsized value is owned. `drop_in_place` runs its declared destructor with the
fat pointer, then its sized prefix fields in declaration order, then its tail:
slice elements in increasing index order, no `str` elements, a `dyn` vtable drop
slot, or a nested custom DST's unsized glue. A moved value is not dropped at the
source. `drop(value)` drops immediately; `mem::forget(value)` consumes the value
and runs no destructor, so its resources leak. A `static` is never dropped. A
panic does not unwind and does not run the destructors of frames it abandons.

**D18. Overwrite.** Assigning to an initialized place whose type needs a
destructor drops the old value before storing the new one. A path-dependent drop
site is guarded by a flag that moves and drops clear and assignments set. A
definitely dead drop site is removed.

## Layout and ABI

**D19. Language layout.** Layout is exactly the algorithm in
[`../types.md`](../types.md#layout): natural alignment, declaration order, no
reordering, enum tag first, deterministic padding. A union has no tag: every
field is at offset zero, and its size is the largest field rounded up to the
strictest field alignment (D32). A custom DST keeps the prefix offsets static
and places its tail at `round_up(prefix_size, tail_align)`, with complete size
`round_up(tail_offset + tail_size, max(prefix_align, tail_align))`; a `dyn` tail
reads its size and alignment from the concrete vtable, so its offset is a
runtime value. Layout does not depend on the host C compiler except for
`extern struct`. A zero-sized value occupies no bytes but has alignment 1; a
`static` of zero-sized type still has a distinct address. A pointer whose
pointee was a relaxed parameter is a concrete thin or fat pointer after
substitution: `?Sized` erases to that specialized value and adds no dictionary,
type tag, allocation, or runtime metadata word.

**D20. Internal ABI.** Seal function pointers and calls use the internal Seal
ABI, not the C ABI. A `func` value is one pointer-sized word; a closure is an
inline environment plus its lifted code. Passing a value follows the move/copy
rules, not C's by-value conventions. The internal ABI is stable for one compiler
version and is not an external contract.

**D21. C ABI.** An `extern "c"` declaration uses the target's C ABI. C scalars
map as in [`../types.md`](../types.md#c-scalar-types); `extern struct` uses C
layout and is classified according to the target ABI when passed by value. A
Seal struct without `extern`, a reference, a slice, a trait object, `bool` as a
field, or a zero-sized field is not C-safe. C function pointers are read-only
and always behind `*raw`. No `noalias`, `readonly`, or `nounwind` promise is
inferred for an external declaration.

**D22. Entry point and exit.** A hosted executable starts at the platform entry
and runs the language entry point: `main` by default, or the function a target
selects with `entry`. A freestanding target runs `_start` and has no runtime. A
language entry point takes no parameters; a missing or differently shaped entry
point is `E6001`. A normal return from the entry point produces the process
exit status (S94):

- `()` exits with `0`;
- `i32` exits with the returned integer, unchanged;
- a type implementing `EntryReturn` is passed to its selected
  `into_exit_code` implementation, and the returned `i32` is the status. `core`
  implements the protocol for `Result<T, E>`: `Ok` exits with `0` and `Err`
  exits with `1`, and neither payload is printed.

`exit(code)` terminates immediately with `code`, including from inside the
conversion. `panic(message)` and a failed bounds/division check terminate with
status `101` on a hosted target and trap on a freestanding target. No
destructors run during termination, because Seal has no unwinding. The
termination report names the source position of the panic site; inside a
function that carries `@track_caller`, it names the position supplied by the
call that entered the function instead (S78).

## Constants and statics at run time

**D23. Static initialization.** Every `static` allocation exists before
execution and is initialized from its compile-time value, including
relocations. An immutable static is read-only after relocation. A zeroed
`static mut` may live in BSS. Reading a static produces its value or a
reference to its storage according to the place context; moving a non-`Copy`
value out of a static is rejected statically.

**D24. Constants.** A `const` has no storage of its own. Reading it produces the
evaluated value; `&CONST` materializes a program-lifetime allocation. A constant
value is the same at compile time and run time, including NaN and signed zero.
A constant cannot observe an address (`E4030`), write (`E4031`), read an invalid
raw location (`E4032`), call an external function, or read an external static.

**D25. Determinism.** For the same source, plan, target, and optimization
settings, the observable behavior and generated artifact are deterministic. The
compiler does not read the clock, environment, locale, host layout, or hash
iteration order when deciding language semantics. `seal verify-repro` checks two
independent builds byte for byte.

## Concurrency and effects

**D26. No threads in the language.** Language `0.1` has no thread creation,
atomics, or shared-memory synchronization primitives. A C callback may run on a
foreign thread, but borrowed Seal data must remain valid under the C contract;
Seal does not infer synchronization. When threads arrive, safe `static mut`
access must move behind atomics or locks, or gain a `Sync`-style contract.

**D27. Observable effects.** The observable effects of a program are its exit
status, bytes written through the standard streams and FFI, volatile external
state, and the sequence of panics. Allocation addresses and internal layout are
not observable in safe code. `expose_addr` is the explicit way to observe an
address; it is a raw-pointer operation and its result may differ between runs
and builds.

## Compile-time and run-time agreement

**D28. Same rules.** Constant evaluation implements the same arithmetic,
equality, layout, and drop rules as run time. A constant initializer and the
same expression at run time agree, except that an address observed at run time
may differ and constant evaluation rejects observations it cannot make
deterministically.

**D29. Optimization.** Every optimization level preserves D1–D28. `-O0` and
`-O2` may differ in timing and code size, never in language-visible results.
A `noalias`-style attribute is emitted only when the compiler has proved the
corresponding exclusivity; it is never a promise that unsafe code must uphold.

**D30. Type aliases are erased.** A type alias has no run-time representation.
After generic substitution, every operation on an alias is an operation on its
target: layout, field offsets, drop glue, dispatch, symbol names, and ABI are
the target's. An alias cannot change evaluation order, allocate, copy, or
introduce a runtime check.

**D31. Raw views copy the pointer representation.** A `raw_view` has no run-time
representation of its own. Producing the result copies the source pointer's
bits; a sized pointee is exactly one pointer word, while `str`, a slice, a trait
object, and a custom DST copy the two-word `{ data, metadata }` pair. There is no
allocation, pointee copy, length recomputation, UTF-8 check, vtable construction
or selection, metadata rebuild, or runtime check. The source is evaluated once,
and its value is not modified. A dependent instance fixes the representation
with its concrete argument: one word for a sized pointee and the existing
`{ data, metadata }` pair for `str`, a slice, a trait object, or a custom DST.
Substitution
never reruns the copy or rebuilds metadata, and an opaque or C-signature
instance is rejected before code generation.

The returned reference follows the ordinary reference rules from the moment it
exists. The checker records a loan on the source pointer's synthetic pointee,
not on a separate owner, so conflicting views of the same pointer are rejected
before code generation. The unsafe caller owns the remaining contract:
non-null, aligned, initialized storage, valid bytes, and liveness for every use.
A view may escape the frame because the pointer may name program-lifetime
storage. D29 applies unchanged: `-O0` and `-O2` preserve these results.

## Unions

**D32. Layout.** A union places every field at offset zero. Its size is the
largest field size rounded up to the strictest field alignment, and its
alignment is that strictest alignment; a union of zero-sized fields has size 0
and alignment 1. There is no tag, discriminant, niche, or per-field offset to
compute, and no field is reordered. Nested and generic instantiations follow the
same rule after substitution.

**D33. Construction and overwrite.** A union literal evaluates its one
initializer once and writes the resulting value at offset zero; the remaining
bytes are not observably part of the value. A field write replaces the storage
and makes that field the active one for later accesses in the same analysis; the
previous field's bytes are not read and no destructor runs for it, because the
fields are dropless. A whole-union assignment first drops the old value (running
its own destructor, if any) and then stores the new value.

**D34. Access and moves.** Reading the proven active field yields the stored
value of that field. Reading another field inside `unsafe` reinterprets the same
bytes; the result depends on the target's representation, so safe code never
observes it and portable code never relies on it. Moving a field copies its
bytes out and leaves the union without an active field, so a later read is a use
of an uninitialized value. Code generation emits no tag test or check for a
field access: the projection is a byte offset of zero, and the checker is the
only source of validity.

**D35. Destruction, constants, and FFI.** A union's own destructor runs exactly
once for the whole value, at the same points a struct's destructor runs; no
field destructor ever runs. A union constant is represented by its active field
and its value, never by reinterpreting an image: reading the active field is
accepted, and reading another field is rejected before evaluation (`E4037`). A
`static` union is initialized from an image whose active field is written at
offset zero and whose remaining bytes are zero, so two builds of the same source
produce identical images. A native union never crosses a C boundary by value
(`E3084`); behind a pointer the bytes are the C view, and the caller owns the
contract.

**D36. Postfix propagation.** A `?` evaluates its operand once and moves it into
`Try::branch`. If `branch` returns `ControlFlow::Continue(value)`, the `?`
expression yields `value` and execution continues. If it returns
`ControlFlow::Break(residual)`, the residual is passed once to
`FromResidual::from_residual`, and that destination value is returned from the
innermost function or closure before the next expression runs. The branch call
happens before any conversion, and the conversion happens exactly once. The
early return follows the ordinary return rules: every live local in the exited
scope is dropped in reverse declaration order, and a move into `branch` leaves
the operand place uninitialized. `?` inside a closure exits that closure and
returns its destination value; it never returns from an enclosing function. No
allocation, panic, vtable dispatch, or runtime type metadata is introduced by
the propagation itself, and a constant context does not evaluate `?`.

**D37. Variant imports, globs, and re-exports are erased.** A variant import, a
module or enum glob, a variant re-export, and a prelude variant binding have no
run-time representation. `Some(10)` evaluates exactly like `Option::Some(10)`:
the arguments are evaluated left to right, the active variant and its payload
are stored by the ordinary enum layout, and no lookup, allocation, or runtime
type metadata remains. A unit variant such as `None` is the same value as the
qualified spelling. Imported patterns perform the same tag test and payload
projection as qualified patterns, so matching order, moves, drops, and
exhaustiveness are unchanged. Removing or adding an import never changes a
symbol name, layout, ABI, optimizations, or the result at `-O0` or `-O2`.

**D38. Associated types are erased.** A projection has no run-time
representation. Monomorphization substitutes the concrete type the
implementation chooses before layout, so the instance that runs contains only
that type: the same field offsets, size, alignment, ABI, drop glue, and
instructions as if the definition had been written directly. Resolving a
projection allocates nothing, dispatches through no vtable, and reads no runtime
type metadata. An aggregate whose field or unsized tail is a projection is laid
out from the resolved definition, and a `dyn` object carries the binding only in
its compile-time type and vtable key, never as an extra word. A projection that
survives monomorphization is an internal invariant violation, not a program that
runs with a guessed layout. `size_of_val` and `align_of_val` read the concrete
metadata of the instance exactly as they do for a written type.

## Deref calls

**D39. Deref calls have no representation of their own.** Every custom
dereference is an ordinary call to the implementation's `deref` or `deref_mut`
function. The operand is evaluated once and borrowed, and each step of a chain
runs exactly once, in source order, from the base to the target. The returned
reference is an ordinary temporary holding the receiver's loan; a read or write
projects through it, a method call passes it as the receiver, and a coercion
passes the final reference to its destination. Built-in checked-reference and
raw-pointer stages emit no call. A chain that ends at a trait object dispatches
the selected method through the vtable at its target layer, exactly as a
direct call on that object would; the chain itself adds no dispatch, allocation,
or runtime type metadata.

Because the reference is temporary and loan-carrying, the owner stays borrowed
until the last use of the view, and moving, dropping, or exclusively borrowing
the owner while the view is live is rejected by the ordinary borrow rules. The
view never outlives the storage it was derived from and cannot be used to
fabricate an owner. Removing or adding a wrapper changes only the calls and
projections along the path: layout, ABI, drop order, and results are unchanged,
and `-O0` and `-O2` run the same calls with the same observable effects.

Deref coercions have no runtime representation beyond the calls of their chain
and the final reference value. Constant evaluation never runs a user protocol
body: a custom step in a constant initializer is `E4017`, and in a `const func`
is `E4021` (S89, S90). Explicit `.deref()` and `.deref_mut()` calls are ordinary
trait method calls and follow the same evaluation and loan rules.

## Owning unsizing

**D40. Owning unsizing rebuilds one wrapper.** An owning conversion evaluates
its source exactly once. A non-`Copy` source is moved into the conversion; a
`Copy` source is copied and remains usable. The source wrapper is read, its
changed field follows the S92 plan, and the target wrapper is built from the
converted field and a copy of every sibling. Each nested wrapper on the path is
rebuilt the same way, so a custom-DST terminal keeps its recursive metadata.

At an array-to-slice terminal, the data address is preserved and the length is
read from the source array type. At a concrete-to-trait-object terminal, the
same data address is preserved and the vtable is selected by the concrete
pointee, the fully substituted trait reference, and its associated-type
bindings. The pointer family and mutability do not change. No allocation,
pointee copy, bitcast, user code, or source drop occurs. The target wrapper owns
the pointer value and is dropped once by the ordinary scope and move rules; the
source is not dropped again.

The `CoerceUnsized` trait has no runtime representation. Constant evaluation
never executes an owning conversion: an initializer or a `const func` that
reaches one reports `E3137` (S93). Removing or adding the wrapper changes only
the copied fields and the pointer metadata word; layout, ABI, drop order, and
observable results are otherwise unchanged, and `-O0` and `-O2` agree.

## Entry return

**D41. The entry conversion call.** The process wrapper evaluates the entry
point exactly once. For the unit form it exits with `0` without reading the
returned value. For the integer form it uses the returned `i32` unchanged. For
the converted form it moves the returned value into one direct call of the
concrete `into_exit_code` instance that type checking recorded (S94), and uses
the returned `i32` unchanged. The call is a direct call with no receiver
adjustment, no vtable, no allocation, no clone, and no second move of the value;
the wrapper never inserts a drop of the converted value.

A destructor runs only where the implementation's own control flow runs it.
`Result`'s implementation matches its receiver, so exactly one payload is
dropped and the inactive payload is never materialized. `exit` or `panic` inside
the conversion terminates the process exactly as any other call does (D22), and
the conversion then never returns to the wrapper. The conversion is not
`@track_caller` and receives no hidden caller argument, so a `@track_caller`
entry point still reports the synthetic `<entry>` position (S78). A wrapper
whose entry result or conversion result has an unexpected shape is a compiler
invariant failure, never a substituted status.

## Declarative macros

**D42. Expansion produces ordinary code.** A declarative macro has no run-time
representation. A call is replaced before lowering by the tokens of the matching
rule's template, with each hole replaced by the already-parsed tokens of its
capture, and those tokens are then parsed and lowered where the call stands.
The resulting item or expression is indistinguishable at run time from the same
code written by hand: it has the same layout, symbol, drop order, evaluation
order, and monomorphizations.

Expansion itself performs no computation on user values: matching inspects
tokens only, a template repetition repeats tokens, and a `tt` splice re-parses
the tokens it was given. There is no hidden allocation, dynamic dispatch, trait
lookup, closure, or hidden argument in an expansion. Every argument is
represented exactly once in the emitted code in source order; a macro that
evaluates an `expr` capture twice writes it twice in its template, and that
repetition is visible in the emitted source. Parentheses inserted around `expr`
and `pat` splices change no value and no order.

An item expansion happens before any body of the invoking module is lowered, so
the generated declarations are ordinary items for layout and code generation;
the fixed-point rounds and marks are compile-time only. Debug information names
the generated items by their emitted names, and the compiler may record the
call site and expansion trace as metadata, but that metadata does not affect the
program's behavior.

## Associated constants

**D43. A read is the evaluated value.** Reading an associated constant produces
the value of the definition that answers it, computed at compile time under the
constant-context rules. A read has no address, no symbol, and no storage of its
own: the compiler encodes the value at each use, so the expression is a value and
not a place, and it cannot be borrowed (`E3013`). Evaluating a read runs no user
code at run time and observes only what the definition already observed at
compile time.

**D44. Values are per instance, and inherited defaults are re-evaluated.** The
value a read observes depends only on the definition, the implementation, and the
substitution — never on the use site, the optimization level, or the build order.
An implementation that omits a name uses the default evaluated with its own
`Self` and trait arguments, so the default's value is the one that
implementation's reads observe. Two instantiations that select different
implementations carry different values; the compiler evaluates each instance once
and reuses the result. Nothing about a read is deferred to run time, so there is
no dispatch, vtable slot, or hidden argument for it.

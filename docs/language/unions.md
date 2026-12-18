# Untagged unions

Status: implemented in the current language version.

A union is a nominal aggregate whose fields share one storage location. It
stores exactly one field at a time, chosen by the program, and its layout is the
largest field rounded to the strictest alignment. Because the bytes carry no
tag, the compiler tracks which field the program proved active; a read of any
other field is a reinterpretation and needs `unsafe`.

```seal
/// One word, readable as an unsigned integer or as a float.
union Word {
  integer: u32,
  float: f32,
}

func main() -> i32 {
  let word = Word { integer: 42u32 };
  let value = word.integer;          // proven active: no `unsafe`
  let bits = unsafe { word.float };  // reinterpretation
  if value == 42u32 { 0 } else { 1 }
}
```

The program returns `0`. The literal proved `integer` active, so reading it is
safe; reading `float` is a pun and states that intent with `unsafe`.

## 1. The mental model

A struct is a product: every field exists, at its own offset. An enum is a
tagged sum: a discriminant selects the active variant, and the compiler can
always answer "which one?". A union is an untagged sum: one storage region, one
active field, and no discriminant. The union does not record which field is
active; the *program* decides, and the compiler proves it where it can.

| Property | struct | enum | union |
|----------|--------|------|-------|
| Fields in memory | all, distinct offsets | active variant only | exactly one, at offset zero |
| Discriminant | no | yes | no |
| Active member known by | structure | tag in memory | the type checker's flow analysis |
| Changing the active member | write a field | assign a new variant | write a field, or construct a new value |
| Droppable fields | allowed | allowed | rejected (`E2112`) |
| Built-in equality | structural | structural | none (`E3002`) |

A union is not a byte buffer with accessors: it is a typed value. The active
field has a type, moves and drops follow ownership, and the union as a whole is
an ordinary `Sized` value.

## 2. Declaring a union

```seal
union Value {
  integer: u32,
  float: f32,
  bytes: [u8; 4],
}
```

The grammar is the struct grammar with the `union` keyword:

```text
union-item = "union" IDENT generic-params where-clause "{" [ fields ] "}"
```

The declaration rules are:

- **At least one field** (`E2110`). With no field there is nothing to store and
  no layout to compute.
- **Named fields only.** There is no positional or tuple form; a field is always
  `name: Type`.
- **Unique names** (`E2006`). A repeated field name is rejected at the second
  declaration.
- **`Sized` fields** (`E3010`). A field is stored inline at offset zero, so
  `str`, `[T]`, `dyn Trait`, and `extern type` cannot be a field. Store a
  reference instead.
- **No recursion by value** (`E3016`). A union that contains itself by value
  would need infinite storage; recursion through `*T`, `*mut T`, or `*raw T` is
  accepted.
- **Dropless fields** (`E2112`). A union has no tag at drop time, so the
  compiler cannot know which field's destructor to run. Every field type must
  need no destructor. A type parameter used as a field must be bounded with
  `Copy`, which proves the property for every argument.
- **Visibility per field.** `public`, `internal`, and `private` work as they do
  for struct fields. Construction from another module requires every named field
  to be reachable there.
- **Generic parameters and `where` clauses** follow the struct rules. A union
  generic in `T` with `T` stored by value needs `T: Copy` (`E2112` without it).

```seal
union Slot<T: Copy> {
  value: T,
  flag: u8,
}
```

The modifier surface matches other items: `cfg(...)`, `deprecated(...)`,
`bench`, and a visibility prefix are accepted before `union`; `@cfg(...)` and
`@deprecated(...)` are the canonical attribute spellings. `@test` and `@bench`
are rejected by their target rules (`E2120`). `extern union` is not: a C union's
active member is known only to the C side, so the external ABI rejects the
spelling (`E1015`). Pass a C union behind `*raw` or use an opaque external type
instead.

## 3. Layout

Every field starts at offset zero. The size is the largest field size rounded up
to the strictest alignment; the alignment is the strictest field alignment.

```seal
union Mixed {
  byte: u8,
  word: u32,
  wide: u64,
}

union Empty {
  unit: (),
  flag: (),
}
```

`Mixed` occupies 8 bytes with alignment 8. `Empty` occupies 0 bytes with
alignment 1. There is no tag, no padding between fields, no field reordering,
and no target-dependent default beyond the target's pointer width and C types.

```seal
size_of::<Mixed>()  // 8
align_of::<Mixed>() // 8
size_of::<Empty>()  // 0
align_of::<Empty>() // 1
```

A union of C scalar types has the size and alignment of the largest field; the
bytes of a smaller field are the low-address bytes of the union on the target,
but the language does not define multi-byte integer interpretation, so reading
one field's bytes through another is a pun whose meaning depends on the target.
Never rely on endianness for a portable program.

## 4. Construction

A union literal names exactly one field:

```seal
let word = Word { integer: 42u32 };
let other = Word { float: 1.5f32 };
```

The struct shorthand applies here too: when a binding named `integer` is in
scope, `Word { integer }` means `Word { integer: integer }`.

Zero fields or several fields in one literal is `E2111`: two fields would write
the same bytes twice and leave no single active field; none would leave the
union uninitialized while the literal claims to produce a value. There is no
functional-update form (`..base`) and no default field.

The literal proves the named field active. That fact travels with the value
through:

- a `let` binding of a local whose fact is known;
- a block or `unsafe` block whose tail expression establishes the fact;
- an `if` whose two branches establish the same fact;
- a `match` whose arms all establish the same fact;
- a copy of a `Copy` union, which copies the fact with the value.

It does **not** travel through a call, a function return, a field read from a
reference, a `for` loop item, a closure capture, or the name of a `const` or
`static`. Those produce a value whose active field is *unknown*, and reading any
field then needs `unsafe`.

```seal
func make() -> Word {
  Word { integer: 42u32 }
}

func main() -> i32 {
  let made = make();
  let value = unsafe { made.integer }; // the return erased the fact
  value as i32
}
```

## 5. The active field

The type checker records, for each local and each union inside it, which field
the program has proved active. The rules are small and local:

1. **A write selects the field.** `word.float = 1.5f32;` makes `float` the
   proven active field and discards every fact about the previous field. No
   `unsafe` is needed, and none is implied for later reads of *other* fields.
2. **A read, shared borrow, or move needs the proven field.** If the field is
   the proven active one, the access is safe. Otherwise it is `E3110` unless it
   is inside `unsafe`.
3. **An exclusive borrow makes the fact unknown.** `&mut word` hands the union
   to code that may write any field, so after the borrow every read of a field
   through the union needs `unsafe` again.
4. **A whole-union assignment replaces the value.** The new value carries its
   own fact; the old one is dropped first.
5. **A move of a field leaves the union without an active field.** A later read
   is a use of an uninitialized value (`E3011`), and `unsafe` does not help.
6. **`unsafe` grants access to inactive bytes, never to a missing value.** A
   union that was moved, is uninitialized, or was borrowed exclusively is not a
   license to read garbage.

```seal
let mut word = Word { integer: 1u32 };
word.float = 1.5f32;          // write: float is now active
let float = word.float;       // safe: proven active
let bits = unsafe { word.integer }; // pun: needs `unsafe`

let mut borrowed = Word { integer: 7u32 };
let reference = &mut borrowed;      // fact becomes unknown
let later = unsafe { (*reference).integer }; // `unsafe` reads the bytes
```

A write through an exclusive borrow is allowed, but it selects the field only for
that access: a read through the reference still needs `unsafe`, because a place
reached through a reference carries no active-field fact. The borrow checker
still enforces the loan, so writing through `*mut Word` while a shared borrow of
any field of the same union is live is `E5001`.

## 6. Reads, borrows, moves, and assignment

All of these follow from ownership plus the active-field rule:

| Operation | Rule |
|-----------|------|
| `value.field` where `field` is proven active | copies a `Copy` field, moves a non-`Copy` field; no `unsafe` |
| `value.field` where the field is not proven | `E3110` outside `unsafe` |
| `&value.field` of the proven field | shared borrow of that field, no `unsafe` |
| `&mut value.field` | exclusive borrow of that field; clears the union's fact |
| `value.field = new` | write; selects `field`; no `unsafe` |
| `value = other` | drops the old value, then installs `other` and its fact |
| moving a non-`Copy` field out | allowed only when the union has no `Drop` (`E2114` otherwise); the union is left without an active field |
| `drop(value)` | consumes the whole union; its destructor, if any, runs once |
| comparing two unions | `E3002`: there is no tag to select a field set |

Borrow conflicts are reported on the union as a whole: two fields of the same
union share storage, so a loan of one field is a loan of the union. An exclusive
borrow of one field and a read of another conflict (`E5001`); a shared borrow
blocks a write of another field (`E5001`), a move of another field (`E5002`),
and a whole-union move (`E5002`); reading while an exclusive borrow is live is
`E5007`. Two disjoint unions are independent, and two shared borrows of the same
active field are allowed.

## 7. Patterns

A union pattern is a struct pattern with exactly one named field:

```seal
let holder = Holder { pair: Pair { left: 20u32, right: 22u32 } };
let total = match holder {
  Holder { pair } => pair.left + pair.right,
};
```

- Exactly one field must be named (`E2115`): the pattern reads the bytes of that
  field, and naming two fields would claim both are active.
- `..` is rejected (`E2115`): there is no field order to count and no tag to
  dispatch on.
- The positional form `Holder(pattern)` is rejected by the parser (`E1011`).
- Matching the proven active field is safe. Matching an unknown union needs
  `unsafe`, exactly like a field read; the diagnostic says the active field is
  unknown.
- Bindings copy or move according to the field type. A non-`Copy` field moves
  out of the union, so the union is left without an active field.
- A union pattern is irrefutable in the type sense: it reads whichever field the
  pattern names. It is not a test of which field is active, because a union has
  no runtime tag to test.
- A `for` loop over an array of unions binds each element with an unknown active
  field, so a union pattern inside the body needs `unsafe`.

## 8. `Copy` and `Drop`

A union opts into `Copy` explicitly, like a struct or an enum:

```seal
union Word {
  integer: u32,
  float: f32,
}
```

```seal
impl Copy for Word {} // every field is `Copy`
```

The rules are the `Copy` rules with union fields substituted for struct fields:
the implementation covers the whole declaration, every field must be `Copy`,
and a type parameter used as a field needs a `Copy` bound. A union without the
implementation moves as a whole even when all of its fields are `Copy`; an
implementation whose field is not `Copy` is `E3077`, and the diagnostic names the
blocking field. `Copy` and `Drop` stay mutually exclusive (`E3068`).

Because every field is dropless, a union without `Drop` needs no destructor of
its own; the value simply stops existing. A union may declare a destructor to
release what its fields hold:

```seal
static mut RELEASED: i32 = 0;

union Token {
  tag: i32,
  code: u8,
}

impl Drop for Token {
  func drop(self: *mut Token) {
    // The destructor sees the union, not a field's type; it must agree with the
    // program about which field was active, so it reads inside `unsafe`.
    unsafe { RELEASED = (*self).tag; }
  }
}
```

The destructor runs once for the whole union when the value leaves its scope,
when a function returns early, when a loop body leaves, and when a whole-union
assignment replaces the value. Fields never run destructors. Moving a field out
of a union that implements `Drop` is `E2114`, even inside `unsafe`: the
destructor expects the field to still be there.

## 9. Constants and statics

A union constant stores exactly one field, chosen by the literal that produced
it. The evaluator remembers the field and the value; it never reinterprets
bytes. Reading a field of a `const` is still `unsafe` at type-checking time,
because a named constant carries no active-field fact: the fact belongs to the
literal that produced the value, not to the name it is stored under.

```seal
const WORD: Word = Word { integer: 42u32 };
const COPY: Word = WORD;         // whole-union copy

const func read() -> u32 {
  unsafe { WORD.integer }        // accepted: `integer` is the active field
}

const VALUE: u32 = read();
```

At evaluation time the remembered field is the authority, so reading another
field is `E4037` even inside `unsafe`: the constant would carry a value the
program never wrote.

```seal
const func bad() -> f32 {
  unsafe { WORD.float } // E4037: `integer` is the active field
}
```

A `static` of a union type is initialized to an image whose active field is
written at offset zero and whose remaining bytes are zero. Reading a `static`
union by value requires `Copy`; reading one of its `Copy` fields is allowed but
needs `unsafe`, because a static carries no active-field fact. Fields written to
a `static mut` in `unsafe` follow the same rule as writes to a local: the write
selects the field for that access, but no fact survives into another function.

## 10. FFI

A native union is **not** FFI-safe by value: it has no declared C
representation, and the two sides would disagree about which member is active.
Using a union as a parameter, return type, or external static type is `E3084`.
The supported boundary is a pointer:

```seal
extern "c" {
  func read_word(handle: *raw mut Word) -> c_int;
}

func read(handle: *raw mut Word) -> i32 {
  unsafe { read_word(handle) as i32 }
}
```

Inside C, the same bytes may be read as any member; Seal cannot track that, so
the call is `unsafe` and the contract lives at the boundary. `extern union` is
rejected (`E1015`) because it would claim both a Seal union and a C union at
once. A C union is modelled either as an opaque `extern type` behind a pointer
or as the explicit integer storage it occupies.

## 11. Diagnostics

| Code | Meaning | Typical trigger |
|------|---------|-----------------|
| `E1011` | pattern syntax | positional union pattern `Value(x)` |
| `E1015` | `extern union` | declaring a union under `extern` |
| `E2006` | duplicate field | two fields with the same name |
| `E2110` | no fields | `union Empty {}` |
| `E2111` | literal field count | zero or two named fields in one literal |
| `E2112` | droppable field | a field type that may run a destructor |
| `E2114` | move out of a dropping union | `value.field` moved when `Value` implements `Drop` |
| `E2115` | pattern field count | zero, two, or `..` fields in a union pattern |
| `E3010` | unsized field | `str`, `[T]`, or `dyn Trait` as a field |
| `E3016` | recursive by value | a union field whose type contains the union |
| `E3058` | move out of a static | reading a non-`Copy` static union by value |
| `E3068` | `Copy` and `Drop` | implementing both on the same union |
| `E3084` | not FFI-safe | a union by value at a C boundary |
| `E3110` | active field not proven | reading or borrowing an inactive field without `unsafe` |
| `E4037` | inactive field in a constant | compile-time read of a non-active field |
| `E5001` | conflicting borrow | writing or exclusively borrowing while a shared loan is live |
| `E5002` | move while borrowed | moving the union or a field while a loan is live |
| `E5007` | read while exclusively borrowed | reading a field during an exclusive loan |

`sealc explain E3110` and the rest print the long-form explanation with the
action that fixes the program.

## 12. Complete example

[`examples/058_union.sl`](../../examples/058_union.sl) is the canonical program
and runs at `-O0` and `-O2` with exit status `0`. It covers a `Copy` scalar
union, safe active reads, unsafe punning of the same word as a signed integer
and a float, field overwrite, a dropless non-`Copy` field moved out through a
pattern, a `Copy`-bounded generic union, `size_of`/`align_of`, and a zero-sized
field:

```seal
union Word {
  integer: u32,
  signed: i32,
  float: f32,
}

impl Copy for Word {}

struct Pair {
  left: u32,
  right: u32,
}

union Holder {
  pair: Pair,
  code: u32,
}

union Slot<T: Copy> {
  value: T,
  flag: u8,
}

union Empty {
  unit: (),
  flag: (),
}

func main() -> i32 {
  let word = Word { integer: 42u32 };
  if word.integer != 42u32 { return 1; }

  let mut word = Word { integer: 0u32 };
  word.signed = -1;
  if unsafe { word.integer } != 4294967295u32 { return 2; }

  word.float = 1.5f32;
  if unsafe { word.integer } != 1069547520u32 { return 3; }

  let holder = Holder { pair: Pair { left: 20u32, right: 22u32 } };
  let total = match holder {
    Holder { pair } => pair.left + pair.right,
  };
  if total != 42u32 { return 4; }

  let slot: Slot<u32> = Slot { value: 42u32 };
  if slot.value != 42u32 { return 5; }

  if size_of::<Word>() != 4 || align_of::<Word>() != 4 { return 6; }
  if size_of::<Holder>() != 8 || align_of::<Holder>() != 4 { return 7; }

  let empty = Empty { unit: () };
  let _ = empty.unit;
  if size_of::<Empty>() != 0 || align_of::<Empty>() != 1 { return 8; }

  0
}
```

## 13. Quick reference

```text
Declaration
  union Value { a: u32, b: f32 }
  union Slot<T: Copy> { value: T, flag: u8 }

Rules
  fields named, unique, sized, non-recursive, dropless
  type parameter used as a field      Copy bound
  extern union                        E1015

Construction
  Value { a: 1u32 }                   exactly one field
  Value { a }                         shorthand for Value { a: a }
  Value { a: 1u32, b: 2.0f32 }        E2111
  Value { a: 1u32, ..base }           parser error

Access
  value.a  (proven active)            copy, move, or borrow
  value.b  (not proven)               E3110, unless `unsafe`
  value.b = x                         write; selects `b`
  &mut value                          clears the active fact

Patterns
  match value { Value { a } => a }    exactly one field
  Value { } / Value { .. }            E2115
  Value(a)                            E1011

Copy and Drop
  impl Copy for Value {}              every field must be `Copy`
  impl Drop for Value { ... }         runs once for the whole union
  move a field out of a Drop union     E2114

Constants
  const V: Value = Value { a: 1u32 }  stores the active field
  reading another field in a constant  E4037

Layout
  size   largest field, rounded to the strictest alignment
  align  strictest field alignment
  offset every field is at zero

Not available
  built-in equality, ordering, hashing, formatting
  tag, niche, bitfield, or default field
  by-value C ABI, `extern union`
```

# Associated constants

An associated constant is a value that a trait declares and each implementation
defines. It is the constant counterpart of an associated type: `Limit::MAX` is
`10` for one implementation and `20` for another, every read is evaluated at
compile time from the definition that answers it, and no read depends on the use
site.

The normative rules are G62–G65 in
[`../spec/grammar.md`](../spec/grammar.md#associated-constants) and S105–S112 in
[`../spec/static-semantics.md`](../spec/static-semantics.md#associated-constants).
Runtime behavior is D43–D44 in
[`../spec/dynamic-semantics.md`](../spec/dynamic-semantics.md#associated-constants).
The chapter uses [`../../examples/082_associated_consts.sl`](../../examples/082_associated_consts.sl),
which exits `42`.

## 1. Declaring an associated constant

A trait declares an associated constant with `const Name: Type;` inside its body.
Writing a value makes it a default:

```seal
trait Limit {
  const MAX: i32;
  const STEP: i32 = 1;
  const DOUBLE: i32 = Self::MAX * 2;

  func boxed(self: *Self) -> i32;
}
```

- Without a value the declaration is **required**: every implementation must
  define it, and one that does not is `E3138`.
- With a value it is a **default**: an implementation may inherit it or define
  its own value.
- A default may name an earlier declaration of the same trait as `Self::NAME`,
  which reads the implementation's value for that name.
- A declaration has no visibility of its own. It is exactly as visible as its
  trait, so a `public trait` publishes its constants and an internal trait keeps
  them inside the package; a modifier inside a trait body is `E2079`.
- There is no parameter list. `const NAME<T>: Type;` is `E3123`, reserved for the
  later constant-generics item.
- There is no `func` or `unsafe` qualifier, no body, and no reference-ness: a
  constant is a value, and the type says whether the value is a pointer.
- `cfg` and `deprecated(...)` work on the declaration. A declaration disabled by
  `@cfg` does not exist and requires no definition; a deprecated one warns at
  each read and at the definition.
- `@test`, `@bench`, and `@track_caller` are rejected (`E2120`); a constant has
  no body to run and no call frame.
- A method and a constant share the value namespace of their owner, so
  `const MAX: i32` next to `func MAX(...)` is `E3141`. An associated type may
  share the spelling, because a type and a value are different namespaces.

## 2. Defining it and inheriting a default

An implementation defines a constant with `const Name: Type = value;`:

```seal
struct Counter {
  value: i32,
}

impl Limit for Counter {
  const MAX: i32 = 5;

  func boxed(self: *Counter) -> i32 {
    (*self).value / 4
  }
}
```

The form is the same in an inherent implementation, where the constant belongs to
the type rather than to a trait:

```seal
impl Counter {
  const SIZE: i32 = 4;
}
```

| Written in | With a value | Without a value |
|------------|--------------|-----------------|
| a trait body | a default | a required declaration |
| a trait implementation | a definition | `E3142` |
| an inherent implementation | a definition | `E3142` |

- An implementation supplies at most one definition per name. A second one, or a
  definition whose name a method already owns, is `E3141`.
- A definition must name a constant its trait declares (`E3139`), and the trait's
  declaration must exist: an implementation of a trait may not add constants.
- A definition may override a default. The implementation's value is the one
  every read of that type observes.
- An implementation that omits a defaulted name inherits the default, evaluated
  with its own `Self` and trait arguments, so `Self::MAX` inside the default
  reads the implementation's `MAX`.
- The declared type is repeated in the definition and must be equal to the
  declaration after substituting `Self` and the trait's arguments (`E3140`). The
  comparison is ordinary type equality: no coercion applies, so `const MAX: i32`
  in the trait and `const MAX: i64` in the implementation disagree.
- The defined type must be `Sized` (`E3057`), exactly as a module-scope `const`
  is: `const MAX: [i32]` cannot be stored by value. The declaration in the trait
  may name an unsized type, but no implementation can then satisfy it.

## 3. Naming the value

There are four spellings, and they differ in where the implementation is known
from.

### The type-qualified form

`Type::NAME` selects the constant for a concrete type:

```seal
func size_of_counter() -> i32 {
  Counter::SIZE + Counter::MAX
}
```

An inherent constant is tried first. After that the implemented traits are
searched, and exactly one of them must declare the name: two traits declaring
`MAX` for the same type is `E2028`, and the help names the qualified spelling
below. A name no member owns is `E2018`.

### The shorthand for a type parameter

Inside a generic body, `T::NAME` resolves through the visible bounds:

```seal
func ceiling<T: Limit>(value: *T) -> i32 {
  value.boxed() + T::MAX
}
```

The name must be declared by a bound in the parameter environment or by one of
its supertraits. Zero candidates and several candidates are `E2018`.

### `Self::NAME`

Inside a trait body — including the defaults of its constants and of its methods
— `Self::NAME` names the projection for the current self type:

```seal
trait Limit {
  const MAX: i32;

  func doubled(self: *Self) -> i32 {
    Self::MAX * 2
  }
}
```

Inside an implementation body, `Self` is the concrete self type, so `Self::NAME`
resolves exactly like `Type::NAME` for that type: an inherent constant first,
then the constants a trait implemented for the type declares. Ambiguity and a
missing member keep their ordinary diagnostics. `Self::NAME` outside a trait or
impl is `E2059`.

### The qualified form

`<Type as Trait>::NAME` names the trait explicitly. It is the spelling that
disambiguates, and it works wherever the trait is implemented:

```seal
func explicit(value: *Counter) -> i32 {
  let max = <Counter as Limit>::MAX;
  let step = <Counter as Limit>::STEP;
  max + step
}
```

The base may be a concrete type or a type parameter. A base whose type does not
implement the trait is `E2018`; a base that is the trait name itself is `E2027`,
because a trait is not a type. Reading a constant through a trait object is
`E3143` (section 5).

## 4. Generic code and per-instance values

A read in generic code is a projection until monomorphization: the body names
`T::NAME`, and the value is chosen when the caller's type is known. The same
generic function therefore reads `5` for one implementation and `20` for another,
and the value it produces is a compile-time constant in both instantiations.

```seal
func ceiling<T: Limit>(value: *T) -> i32 {
  value.boxed() + T::MAX
}
```

The value depends only on the definition, the implementation, and the
substitution — never on the use site, the optimization level, or the order in
which the program is built. Two instantiations of one generic function that
select different implementations carry different values, and the compiler
evaluates each instance once and reuses the result.

Such a definition is evaluated per instance: the evaluator collects an instance
for every `(definition, arguments)` pair a program reaches, evaluates each one
with those arguments substituted, and repeats until no read introduces a new
instance. A read of a name that requires an instance the evaluator cannot build
— because the implementation is still open over a parameter — is an error, never
a guessed value.

## 5. Object safety and trait objects

Associated constants do not affect object safety: they are values, not call
targets, so they take no vtable slot and `dyn Trait` stays as usable as before.

A constant cannot be read through an object, because the object erases the
concrete type and no single value exists for the erased `Self`:

```seal
func read(value: *dyn Limit) -> i32 {
  <dyn Limit as Limit>::MAX // E3143
}
```

Read the constant through a concrete type or through a type parameter bounded by
the trait, where the implementation is known at compile time. A default is not a
way around the rule: the default is evaluated per implementation, and the object
does not record which implementation it wraps.

## 6. Evaluation, limits, and storage

The value of a constant is produced by the same evaluator, under the same limits
and with the same diagnostics, as a module-scope `const` (the `E4xxx` family):

- The value expression is a constant context. Calling a non-`const` function,
  writing a `static`, or reaching host state fails exactly as it does in a
  module-scope constant.
- An associated constant is never emitted as a linkable symbol and never
  occupies storage of its own: every read is encoded from the evaluated value.
- A cycle between constants, including a cycle that crosses implementations, is
  reported with both ends named.
- Values are ordered by definition and declaration order in diagnostics, hover
  output, API snapshots, and doc pages, so a build is reproducible.
- A read is not a place: `&C::MAX` is `E3013`, like any other value expression.
  Store the value in a binding when a pointer is needed.

## 7. Editor and tooling surfaces

Every surface a module-scope constant has, an associated constant has too:

| Surface | Answers |
|---------|---------|
| hover | the declaration, its owner, the declared type, and the value when the selected instance is concrete |
| completion | `Type::`, `Self::`, and `<Type as Trait>::` list constants with the constant kind |
| definition, declaration, type definition | the declaring item |
| document symbols | the declaration as a child of its trait or implementation |
| semantic tokens | the declaration as a variable, a read as the associated name it is |
| inlay hints | the ordinary `: Type` hint of the expression that reads it |
| `seal doc` | the declaration under its trait, with docs, deprecation, and the rendered type |
| `seal api --json` | `associated_consts` on the trait, with `name`, `ty`, `has_default`, docs, and deprecation |
| `seal semver` | adding a required constant is major, adding a defaulted one is minor, removing one is major, and changing its type is major |

## 8. Diagnostics

| Code | Meaning | Typical fix |
|------|---------|-------------|
| `E2027` | a trait name is used as a type | name a type that implements the trait |
| `E2028` | several traits declare the name | use `<Type as Trait>::NAME` |
| `E2018` | no member owns the name or no bound declares it | declare the constant or name the type directly |
| `E2059` | `Self` is used outside a trait or impl | move the read into a trait, impl, or concrete type path |
| `E3057` | the constant's type is not `Sized` | store a reference instead |
| `E3138` | a required constant has no definition in this impl | define it, or give the trait a default |
| `E3139` | this impl defines a constant the trait does not declare | remove it, or declare it in the trait |
| `E3140` | the definition's type does not match the declaration | repeat the declared type |
| `E3141` | the name is declared twice, or clashes with a method | rename one member |
| `E3142` | the declaration form is invalid for its owner | write a value in an implementation |
| `E3143` | the constant is read through a trait object | read it through a concrete type or a bound |
| `E2120` | the attribute is not allowed on a constant | apply it to a function |

Run `seal explain <CODE>` for the full explanation of any of them.

## 9. Complete example

The program below declares a required constant, two defaults (one naming an
earlier declaration through `Self`), an inherent constant, one implementation
that overrides a default and one that inherits both, and it reads the values with
all four spellings. It exits `42`.

```seal
trait Limit {
  const MAX: i32;
  const STEP: i32 = 1;
  const DOUBLE: i32 = Self::MAX * 2;

  func boxed(self: *Self) -> i32;
}

struct Counter {
  value: i32,
}

impl Counter {
  const SIZE: i32 = 4;

  func value(self: *Counter) -> i32 {
    (*self).value
  }
}

impl Limit for Counter {
  const MAX: i32 = 5;

  func boxed(self: *Counter) -> i32 {
    (*self).value / Counter::SIZE
  }
}

struct Heavy {
  value: i32,
}

impl Limit for Heavy {
  const MAX: i32 = 20;

  func boxed(self: *Heavy) -> i32 {
    (*self).value / 2
  }
}

func ceiling<T: Limit>(value: *T) -> i32 {
  value.boxed() + T::MAX
}

func total(value: *Counter) -> i32 {
  value.value() + <Counter as Limit>::MAX + <Counter as Limit>::DOUBLE + <Counter as Limit>::STEP
}

func main() -> i32 {
  let counter = Counter { value: 4 };
  let heavy = Heavy { value: 4 };
  total(&counter) + ceiling(&heavy)
}
```

## 10. Primitive associated constants

The `core` package declares inherent associated constants for every numeric
primitive in its `numeric` module. They are ordinary associated constants with
no visibility modifier of their own, and they are values rather than storage:

```seal
const LOW: u8 = u8::MIN;
const HIGH: u8 = u8::MAX;
const BITS: u32 = u8::BITS;

impl Block {
  const WIDTH: u32 = u64::BITS;
  const BYTES: usize = (Self::WIDTH / 8u32) as usize;
}
```

| Types | `MIN` | `MAX` | `BITS` |
|-------|-------|-------|--------|
| signed integers | smallest value, type `Self` | largest value, type `Self` | width, `u32` |
| unsigned integers | `0`, type `Self` | all-ones value, type `Self` | width, `u32` |
| `f32`, `f64` | most negative finite value, type `Self` | largest finite value, type `Self` | `32` / `64`, `u32` |

`isize` and `usize` use the target pointer width: only the
`@cfg(target.pointer_width == 32)` or `@cfg(target.pointer_width == 64)` impl is
active. `f32::MIN` and `f64::MIN` are the most negative finite values, not
negative infinity. C scalar aliases refer to the same underlying primitive, so
`c_int::MAX`, `size_t::BITS`, and `c_char::MIN` resolve through it. The integer
primitives also expose `min_value()` and `max_value()` as `const func`
associated functions returning `MIN` and `MAX`; these are legacy aliases.

A read is evaluated in the same constant pipeline as any other associated
constant, so it works in a `const` initializer, an array length, and a const
generic argument. Inside an inherent impl, `Self::MIN`, `Self::MAX`, and
`Self::BITS` read the impl's own constants. The constants are not available
with `--no-stdlib`; `--core-only` and the full standard library provide them.
`bool` and `char` are not numeric primitives and have no such constants.

## 11. Differences from Rust

- A constant is never a place: there is no address, no `const` item reference,
  and no way to take a pointer to one, so `&Type::NAME` is `E3013`.
- `Self::NAME` works in trait defaults as a projection and in implementations
  as the concrete type's associated constant (or through a trait implemented
  for it), matching `Type::NAME`; `Self` outside a trait or impl is `E2059`.
- Reading a constant through a trait object is an error rather than a vtable
  read, so an object's constants are not part of its dynamic interface.
- A constant has no visibility of its own, no parameter list, and no `unsafe`
  qualifier; the trait's visibility and the generic environment of the trait
  apply.
- The value of a default is evaluated per implementation rather than at the
  declaration, so a default may name `Self::NAME` and observe the
  implementation's value.
- `seal semver` classifies the declarations as a contract: adding a required
  constant is breaking, adding one with a default is compatible, removing one is
  breaking, and changing its type is breaking.

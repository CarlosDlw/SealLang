# Concrete grammar

This chapter is the complete concrete syntax of Seal `0.1`. It is an
acceptance grammar: a source file is a Seal file only when it can be derived
from `file`. Static restrictions that cannot be expressed in EBNF — visibility
placement, `Sized` fields, impl coherence, and so on — are rules in
[`static-semantics.md`](static-semantics.md), not extra grammar. Custom DSTs
introduce no production: a trailing unsized field uses the ordinary field and
type syntax, and the tail restrictions are static rules (S15, S76).

Notation: `{ x }` is zero or more repetitions, `[ x ]` is optional, `x | y` is a
choice, `"x"` is a literal token, and `IDENT`, `INT`, `FLOAT`, `STR`, and `CSTR`
are the token classes from [`lexical.md`](lexical.md). Parentheses group.
Commas in the grammar are real tokens; a trailing comma is written explicitly
where it is accepted.

## Files and item position

```text
file          = [ module-decl ] { use-decl } { item } EOF
module-decl   = item-prefix "module" IDENT { "::" IDENT } ";"
use-decl      = item-prefix "use" use-path ";"
use-path      = use-root { "::" IDENT } [ "::" ( use-group | "*" ) ] [ "as" IDENT ]
use-root      = "root" | IDENT
use-group     = "{" use-item { "," use-item } [ "," ] "}"
use-item      = IDENT [ "as" IDENT ]
```

**G1.** A module declaration is at most one, and it MUST be the first item. A
second declaration, or one after an import or item, is `E2069`.

**G2.** Imports MUST appear before the first non-import item. A late import is
`E1001` but is still parsed.

**G3.** `root` is reserved as the first segment of an import and is not a valid
module or import segment (`E2075`). A glob `*` is a single final segment of a
use path. It cannot appear inside a group, before another segment, or with an
`as` alias (`E1001`). `E2076` is retired and is never emitted.

**G4.** `module` and `use` are contextual words. They are declarations only in
the positions above; elsewhere they are ordinary identifiers.

## Declaration prefix and modifiers

```text
item-prefix    = { attribute | legacy-test | visibility | cfg-modifier
                 | deprecation | bench-modifier | export-modifier }
member-prefix  = { attribute | legacy-test | cfg-modifier | deprecation }
extern-member-prefix = { attribute | legacy-test | deprecation }

attribute      = "@" ( "cfg" "(" cfg-expr ")"
                   | IDENT [ "(" [ attribute-args ] ")" ] )
attribute-args = attribute-arg { "," attribute-arg } [ "," ]
attribute-arg  = IDENT ":" attribute-value | attribute-value
attribute-value = STR | INT | "true" | "false" | attribute-path
attribute-path = IDENT { "::" IDENT }
legacy-test    = "test"

visibility     = "public" | "internal" | "private"
cfg-modifier   = "cfg" "(" cfg-expr ")"
deprecation    = "deprecated" "(" deprecation-entry { "," deprecation-entry } [ "," ] ")"
deprecation-entry = "since" ":" STR
                  | "note" ":" STR
                  | "replacement" ":" STR
bench-modifier = "bench"
export-modifier = "export" STR
```

**G5.** Each modifier occurs at most once. A duplicate modifier is `E1001`.
`bench` is the legacy benchmark modifier; `@test` and `bench`, as well as
`@test` and `@bench`, are mutually exclusive (`E2123`), and `@bench` next to
`bench` is a duplicate (`E2122`). The legacy `test` word is normalized into an `@test`
attribute, so `@test` next to it is a duplicate (`E2122`). An empty `deprecated()`
is rejected; `since` is required and MUST be a semantic version; `note` and
`replacement` are optional and non-empty. Values are at most 256 bytes and
contain no control characters (`E1001`).

**G6.** `deprecated` is a modifier only when followed by `(`. Without it,
`deprecated` is an identifier.

**G7.** Attributes and modifiers are written before the item, field, or method
they annotate. They may be interleaved in any order; documentation comments
MUST precede the whole prefix. Whether a given prefix element is meaningful for
a construct is defined by the static rules: for example, `export` applies only
to functions and `impl` takes no visibility (G51, S78).

## Items

```text
item = item-prefix ( function-item | const-item | static-item | struct-item
     | type-alias-item | enum-item | union-item | impl-item | trait-item
     | extern-item | opaque-type-item )

function-item = function-qualifiers "func" IDENT generic-params
                "(" [ params ] ")" [ "->" type ] where-clause block
function-qualifiers = [ "const" ] [ "unsafe" ] | [ "unsafe" ] [ "const" ]
params        = param { "," param } [ "," ]
param         = pattern [ ":" type ] | receiver
receiver      = "self" | "*" [ "raw" ] [ "mut" ] [ region ] "self"
region        = "'" IDENT

const-item    = "const" IDENT ":" type "=" expression ";"
static-item   = "static" [ "mut" ] IDENT ":" type "=" expression ";"

struct-item   = "struct" IDENT generic-params
                where-clause "{" [ fields ] "}"
fields        = field { "," field } [ "," ]
field         = item-prefix IDENT ":" type

union-item    = "union" IDENT generic-params where-clause
                "{" [ fields ] "}"

enum-item     = "enum" IDENT generic-params where-clause
                "{" [ variants ] "}"
variants      = variant { "," variant } [ "," ]
variant       = member-prefix IDENT [ tuple-fields | named-fields ]
tuple-fields  = "(" type { "," type } [ "," ] ")"
named-fields  = "{" [ fields ] "}"

trait-item    = "trait" IDENT generic-params
                [ ":" trait-bound { "+" trait-bound } ] where-clause
                "{" { trait-member } "}"
trait-member  = assoc-type-decl | trait-method
assoc-type-decl = "type" IDENT [ generic-params ] [ ":" bounds ] ";"
trait-method  = member-prefix
                [ "unsafe" ] "func" IDENT generic-params
                "(" [ params ] ")" [ "->" type ] where-clause
                ( ";" | block )
trait-bound   = trait-path

impl-item     = "impl" generic-params impl-header
                where-clause "{" { impl-member } "}"
impl-member   = item-prefix ( function-item | assoc-type-def )
assoc-type-def = "type" IDENT generic-params "=" type ";"
impl-header   = trait-path "for" type
              | type [ "for" type ]

extern-item   = "extern" STR "{" { extern-member } "}"
              | "extern" STR extern-function
              | "extern" STR extern-static
              | "extern" "struct" IDENT generic-params
                where-clause "{" [ fields ] "}"
extern-member = "link" STR ";"
              | extern-member-prefix ( extern-function | extern-static )
extern-function = "func" IDENT "(" [ extern-params ] ")"
                  [ "->" type ] [ "link_name" STR ] ";"
extern-params = extern-param { "," extern-param } [ "," ] [ "..." ]
extern-param  = IDENT ":" type
extern-static = "static" [ "mut" ] IDENT ":" type ";"

opaque-type-item = "extern" "type" IDENT ";"

type-alias-item = "type" IDENT generic-params where-clause "=" type ";"
```

**G8.** A `func` declaration has a body. A trait method has either `;` or a
default block; `impl` and `trait` bodies contain functions/methods and `type`
items only. An `extern` function is a declaration: no body, no generic parameters.

**G9.** `const mut` is not a form (`E1013`). `static` takes at most one `mut`
(`E1013`). `const` and `static` require both a type and an initializer (`E1012`).

**G10.** A `variant` has exactly one field form: unit (neither suffix), positional
(`(T, ...)`, at least one type), or named (`{ field: T, ... }`). Mixing forms is
`E1010`. Named variant fields inherit the variant's visibility and cannot carry
`public`, `internal`, `private`, `bench`, or `export`; an attribute is parsed
there and rejected by its target rule (S78).

**G11.** An `extern` block member inherits the block ABI. A member may carry
`deprecated(...)` and attributes; visibility, `cfg`, `bench`, and `export` on a
member are rejected (`E2079`/`E2085`), and an attribute is checked against its
target rule (S78). A nested `extern` is rejected (`E3092`).

**G12.** A variadic `extern` parameter list ends in `...` and has at least one
fixed named parameter (`E3088`). Seal functions and Seal function types are
never variadic.

**G13.** `extern type` declares a name only; it cannot be generic (`E3093`) and
ends with `;` (`E3081`). `extern struct` has C layout and cannot be generic
(`E3093`).

**G14.** A function declaration accepts `const` and `unsafe` in either order,
each at most once. `unsafe` without `func` is `E3071`. `static func` is
`E1013`; a function inside a block is not an item (`E1014`). A Seal function,
method, trait default method, and closure takes each argument through a
parameter pattern with an optional type; a receiver is a single parameter form
of its own and cannot be combined with a pattern. A declaration without a body,
such as a trait method signature or host operation, accepts only a single
parameter name or `_`; any other parameter pattern is `E1021`.


## Generics and bounds

```text
generic-params = [ "<" generic-param { "," generic-param } [ "," ] ">" ]
generic-param  = type-param | const-param
type-param     = IDENT [ ":" bounds ] [ default-type ]
const-param    = "const" IDENT ":" type [ default-const ]
default-type   = "=" type
default-const  = "=" const-expr
bounds         = bound { "+" bound }
bound          = "?Sized" | "Sized" | "Copy" | trait-path
trait-path     = IDENT [ generic-args ]
generic-args   = "<" generic-argument { "," generic-argument } [ "," ] ">"
               | "::" "<" generic-argument { "," generic-argument } [ "," ] ">"
generic-argument = type | const-expr | generic-arg-binding
generic-arg-binding = IDENT "=" type
const-expr     = const-literal | "-" INT | IDENT | braced-const-expr
braced-const-expr = "{" expression "}"
const-literal  = INT | CHAR | "true" | "false"
where-clause   = [ "where" where-predicate { "," where-predicate } [ "," ] ]
where-predicate = type ":" bounds
```

**G15.** A generic parameter list is never empty (`E1002`). A generic argument
list is never empty (`E1002`). A nested closing `>>` is split into two `>`
tokens when it closes two lists. A parameter is either a type parameter
(`T: Bound = Type`) or a const parameter (`const N: usize = 3`); both kinds
share one ordered list and one name namespace, so a repeated name is `E2051`.
A const parameter's type is resolved by HIR and must canonicalize to an integer,
`usize`, `bool`, or `char`; anything else is `E3154`. A const argument is a
scalar literal, a negative integer literal, a bare name that resolves to a
const parameter, or a braced constant expression `{ ... }`; a bare name that
resolves to a type in a const position is `E3157`, and a missing const argument
is `E3156`. A braced expression must produce the expected scalar (`E3155`). A
parameter may declare a
default after its type or inline bounds (`T: Copy = i32`, `const N: usize = 3`).
Defaulted parameters form a suffix across both kinds: once a parameter declares
a default, every later parameter MUST declare one. The default syntax is
accepted by every generic list; HIR rejects it on functions, methods, impls,
and a non-suffix position with `E3119`. A default may name only earlier
parameters (including earlier const parameters), plus `Self` in a trait. The
parameter's own span ends at the last bound or type, so a default does not widen
diagnostics. A trailing comma after a default is accepted.

**G16.** `Sized` is a compiler-owned bound on a generic type parameter, written
in the inline bound list or in a `where` predicate. `?Sized` relaxes the
implicit requirement; it is not accepted on a concrete type in a `where`
predicate, a trait supertrait, or `Self` (`E2099`). The `?` must introduce
`Sized`: `?`, `?Copy`, and `?Trait` are `E2099`. `Sized` takes no arguments, so
`Sized<T>` is `E2099`. A trait declaration named `Sized` is reserved and
rejected. Duplicate `?Sized` is `E2098`; an explicit `Sized` or `Copy` bound
makes the parameter sized again. Every other bound names a trait and may take
generic arguments (`E1002`/`E3095`). `Fn`, `FnMut`, and `FnOnce` accept the
sugar `Fn(A, B) -> R`, which denotes `Fn<(A, B), R>`; it is the same type as the
explicit form.

**G17.** A `where` clause with no predicate is `E1002`. A bound after `+` that
is missing is `E1002`.

## Types

```text
type          = pointer-type | tuple-type | array-type | slice-type
              | dyn-type | fn-type | c-fn-type | type-path | qualified-type

pointer-type  = "*" [ "raw" ] [ "mut" ] ( type | c-fn-type )
tuple-type    = "(" ")" | "(" type ")" | "(" type "," [ type { "," type } [ "," ] ] ")"
array-type    = "[" type ";" const-expr "]"
slice-type    = "[" type "]"
dyn-type      = "dyn" trait-path
fn-type       = [ "unsafe" ] "func" "(" [ type { "," type } [ "," ] ] ")"
                [ "->" type ]
c-fn-type     = "extern" STR "func" "(" [ type { "," type } [ "," ] [ "..." ] ] ")"
                [ "->" type ]
type-path     = IDENT [ generic-args ] { "::" IDENT [ generic-args ] }
qualified-type = "<" type "as" trait-path ">" "::" IDENT [ generic-args ]
```

**G18.** `*T` is a shared reference, `*mut T` an exclusive reference, `*raw T`
a shared raw pointer, and `*raw mut T` an exclusive raw pointer. `raw` is
contextual and only recognized immediately after `*`; it remains an identifier
elsewhere. A parameter may write the receiver shorthand `self`, `*self`,
`*mut self`, `*'a self`, `*mut 'a self`, `*raw self`, or `*raw mut self`; it
means exactly the typed spelling with `Self` in place of the receiver name
(`self: Self`, `self: *Self`, `self: *mut Self`, `self: *'a Self`,
`self: *mut 'a Self`, `self: *raw Self`, `self: *raw mut Self`). A misplaced
region such as `*'a mut self` is `E1002` and a raw-pointer region such as
`*raw 'a self` is `E3148`, with the same recovery as the typed form. Raw
receivers still fail receiver validation (`E2016`).

**G19.** `(T)` is a parenthesized type, not a one-element tuple. A one-element
tuple is `(T,)`. `()` is the unit type. An array length is a scalar literal, a
const parameter in scope, or a braced constant expression `{ ... }`; its type
must be `usize` (`E3155`), it cannot be negative, and it cannot exceed
`u32::MAX` (`E3158`). A symbolic length `[T; N]` is legal inside a const
generic declaration and resolves at each concrete instantiation; its total size
must fit the target address space (`E3023`). A layout query that needs a
concrete value from a symbolic expression is `E3159`, and a symbolic expression
in an implementation header is `E3160`.

**G20.** A C function signature is written only as the pointee of a raw pointer:
`*raw extern "c" func(...)`. It is not a value type (`E3099`). A C function
pointer is read-only: `*raw mut extern ...` is `E3089`.

**G21.** A Seal function type is `func(T, ...) -> R` or
`unsafe func(T, ...) -> R`; it is never variadic. `dyn` takes exactly one trait
and no `+` composition (`E1002`). `dyn Fn(...)` is parsed and rejected later
because function traits are not object-safe.

**G22.** Primitive type names are identifiers in the grammar, not reserved
words: `i32`, `bool`, `str`, `c_int`, and so on. They are resolved by name
before ordinary type paths. `Self` is an identifier with the special meaning in
trait and impl signatures: in a trait it is the symbolic implementing type, and
in an impl it is the concrete self type. Inside an impl of a struct, enum, or
union, `Self` also names that aggregate in construction and patterns
(`Self { ... }`, `Self::Variant...`); `Self` outside a trait or impl is `E2059`,
and `Self` with type arguments is `E2053`.

## Expressions

The precedence table is normative; the EBNF below groups the same levels.

| Level | Operators | Associativity |
|------:|-----------|---------------|
| 1 | `=` `+=` `-=` `*=` `/=` `%=` `<<=` `>>=` `&=` `|=` `^=` | right |
| 2 | `||` | left |
| 3 | `&&` | left |
| 4 | `|` | left |
| 5 | `^` | left |
| 6 | `&` | left |
| 7 | `==` `!=` | left |
| 8 | `<` `>` `<=` `>=` | left |
| 9 | `<<` `>>` | left |
| 10 | `+` `-` | left |
| 11 | `*` `/` `%` | left |
| 12 | `as` | left |
| 13 | prefix `-` `!` `~` `&` `&mut` `*` `++` `--` | right |
| 14 | postfix call, index, field, method, `?`, `++`, `--` | left |

```text
expression     = assignment
assignment     = logical-or [ assign-op assignment ]
assign-op      = "=" | "+=" | "-=" | "*=" | "/=" | "%="
               | "<<=" | ">>=" | "&=" | "|=" | "^="
logical-or     = logical-and { "||" logical-and }
logical-and    = bit-or { "&&" bit-or }
bit-or         = bit-xor { "|" bit-xor }
bit-xor        = bit-and { "^" bit-and }
bit-and        = equality { "&" equality }
equality       = comparison { ( "==" | "!=" ) comparison }
comparison     = shift { ( "<" | ">" | "<=" | ">=" ) shift }
shift          = additive { ( "<<" | ">>" ) additive }
additive       = multiplicative { ( "+" | "-" ) multiplicative }
multiplicative = cast { ( "*" | "/" | "%" ) cast }
cast           = prefix { "as" type }
prefix         = ( "-" | "!" | "~" | "&" [ "mut" ] | "*" | "++" | "--" ) prefix
               | postfix
postfix        = primary { call-suffix | index-suffix | field-suffix
                         | try-suffix | update-suffix }
call-suffix    = "(" [ arguments ] ")"
index-suffix   = "[" expression "]"
               | "[" [ expression ] ".." [ expression ] "]"
field-suffix   = "." ( INT
                     | IDENT [ "(" [ arguments ] ")" ]
                     | IDENT "::" generic-args "(" [ arguments ] ")" )
try-suffix     = "?"
update-suffix  = "++" | "--"
arguments      = expression { "," expression } [ "," ]
```

**G23.** Assignment is right-associative and its left operand MUST be a place.
The parser syntactically restricts the target to a name, dereference, field,
tuple field, index, or parenthesized place; mutability is a static rule.

**G24.** `&` and `*` are prefix borrow/dereference in prefix position and binary
bitwise operators elsewhere. `&&`/`||` short-circuit. There is no ternary
operator.

**G25.** Postfix `.` is resolved by the next token: a decimal integer is a tuple
index; an identifier followed by `(` is a method call; otherwise it is field
access. A method may take explicit arguments only as `.name::<T>(...)`; the
shorter `.name<T>(...)` is parsed for recovery and diagnosed (`E1002`).

**G26.** `as` binds tighter than the multiplicative operators and looser than
prefix operators, and chains left to right: `-1 as i32 as i64` is
`((-1) as i32) as i64`. Numeric casts are defined in the static semantics; the
grammar accepts any type on the right.

**G31.** `?` is a postfix suffix and binds at the postfix level. `value?.field`
is `(value?).field`, `value? + 1` is `(value?) + 1`, and `value??` is
`(value?)?`. The suffix may follow any expression; its type and evaluation rules
are defined by the `Try` protocol.

### Primary expressions

```text
primary = literal
        | path
        | "(" ")"
        | "(" expression ")"
        | "(" expression "," [ expression { "," expression } [ "," ] ] ")"
        | array-literal
        | struct-literal
        | variant-literal
        | if-expression
        | match-expression
        | return-expression
        | "break"
        | "continue"
        | "unsafe" block
        | block
        | closure

literal = INT | FLOAT | STR | CSTR | CHAR | "true" | "false"

path = IDENT [ generic-args ] { "::" IDENT [ generic-args ] }
struct-literal = path "{" [ field-inits ] "}"
variant-literal = path "::" IDENT "{" [ field-inits ] "}"
field-inits = field-init { "," field-init } [ "," ]
field-init = IDENT ":" expression | IDENT

array-literal = "[" "]"
              | "[" expression "]"
              | "[" expression "," [ expression { "," expression } [ "," ] ] "]"
              | "[" expression ";" INT "]"

if-expression = "if" if-condition block [ "else" ( block | if-expression ) ]
if-condition  = expression | "let" pattern "=" expression

match-expression = "match" expression "{" { match-arm } "}"
match-arm = pattern [ "if" expression ] "=>" expression [ "," ]
return-expression = "return" [ expression ]
closure = [ "move" ] ( "||" | "|" [ closure-params ] "|" )
          [ "->" type ] ( block | expression )
closure-params = closure-param { "," closure-param } [ "," ]
closure-param  = pattern [ ":" type ]
```

**G27.** A `match` may have zero arms. Syntax accepts an empty arm list; type
checking accepts it only when the scrutinee type is uninhabited and reports
`E3032` otherwise. An arm body that is a block does not need a comma; every
other body does. The parser accepts a trailing comma.

**G28.** `if` is an expression. Without `else` its type is `()`; `else if` is an
`if` expression in the else block. `if let` matches a refutable pattern, and its
bindings are scoped to the then block only.

**G29.** A closure without parameters is written `||`; with parameters it is
`|a, b|`. Each closure parameter is a pattern with an optional type, such as
`|(left, right): (i32, i32)|`. A closure parameter list closes at the first
unparenthesized `|`, so a top-level or-pattern in one parameter MUST be
parenthesized (`E1023`). `move` is reserved and must precede the pipes. A
closure with an explicit `-> Type` MUST have a block body (`E1002`).

**G30.** `{}` is a block expression. `();` is the unit literal. `(e)` groups;
`(e,)` is a one-element tuple.

**G31.** Struct and variant literals use `Name { field: value }`. A bare
`field` initializer is shorthand for `field: field`: the value is the ordinary
single-segment path `field` in the field token's syntax context, resolved as a
value binding or item. Mixed explicit and shorthand initializers are allowed.
A unit variant is written as a path, not with braces.

**G32.** `[a, b]` is an array literal, `[]` is an empty array, and `[value; N]`
evaluates `value` once and repeats it. `N` is a `usize` integer literal.

### Blocks and statements

```text
block = "{" { statement } [ expression ] "}"
statement = let-statement
          | local-const
          | local-static
          | return-statement
          | while-statement
          | while-let-statement
          | for-statement
          | "break" ";"
          | "continue" ";"
          | expression ";"
          | block-expression-statement

let-statement = "let" pattern [ ":" type ] [ "=" expression ] [ else-block ] ";"
else-block = "else" block
local-const = "const" IDENT ":" type "=" expression ";"
local-static = "static" [ "mut" ] IDENT ":" type "=" expression ";"
return-statement = "return" [ expression ] ";"
while-statement = "while" expression block
while-let-statement = "while" "let" pattern "=" expression block
for-statement = "for" pattern "in" for-source block
for-source = expression [ ( ".." | "..=" ) expression ]
block-expression-statement = if-expression | match-expression | "unsafe" block
```

**G33.** A `let` binds a pattern with an optional type annotation and optional
initializer (`let pattern [: type] [= expression] [else block];`). A `let` with
neither a type nor an initializer is `E1007`, and `let ... else` without an
initializer is `E1022`; `else` without braces recovers as `E1002`. A simple
binding is immutable unless `mut` is written, and binding modifiers and
structural patterns follow the pattern grammar. A `let` without an initializer
MUST bind exactly one plain name (`E3165`); a pattern with an initializer is
irrefutable (`E3161`) unless it has an `else` block.

**G34.** `return`, `break`, and `continue` are also primary expressions and may
appear wherever a value expression is expected, including a `match` arm
(`_ => return 10`). The expression forms take no `;`: `return` has an optional
operand, while `break` and `continue` take none. In statement position
`return-statement` and the `"break"`/`"continue"` statement forms still end
with `;`. `break` and `continue` may appear only inside a loop
(`E2003`/`E2004`). The expression forms have type `never` and diverge like
their statement forms.

**G35.** `if`, `match`, and `unsafe { ... }` are block-like expressions and may
stand as statements without `;`. A plain block expression as a statement is not
part of the grammar; write `let _ = { ... };` or use it as a tail expression.

**G36.** An `if`, `while`, `for`, or `match` header ends at its body brace. A
struct literal in a condition, `if let` scrutinee, `while let` scrutinee, `for`
source, or `match` scrutinee MUST be parenthesized: `if (Point { x: 1 }).x > 0`.
Without parentheses the `{` starts the body/arm list.

## Patterns

```text
pattern        = pattern-alt { "|" pattern-alt }
pattern-alt    = "&" [ "mut" ] pattern-alt
               | [ binding-modifier ] IDENT [ "@" pattern-alt ]
               | "_"
               | scalar-literal [ range-op scalar-literal ]
               | "(" ")"
               | "(" pattern ")"
               | "(" pattern "," [ pattern { "," pattern } [ "," ] ] ")"
               | "[" [ pattern { "," pattern } ] [ "," ] [ ".." [ "," [ pattern { "," pattern } [ "," ] ] ] ] "]"
               | IDENT "(" [ pattern { "," pattern } [ "," ] ] ")"
               | IDENT "::" IDENT [ variant-pattern-fields ]
               | IDENT "{" [ named-pattern-fields ] "}"
               | IDENT "::" IDENT "{" [ named-pattern-fields ] "}"
scalar-literal = INT | FLOAT | CHAR | "true" | "false"
               | "-" ( INT | FLOAT )
range-op       = ".." | "..="
variant-pattern-fields = "(" [ pattern { "," pattern } [ "," ] ] ")"
                       | "{" [ named-pattern-fields ] "}"
named-pattern-fields = named-pattern-field { "," named-pattern-field } [ "," ] [ ".." [ "," ] ]
named-pattern-field = [ binding-modifier ] IDENT [ ":" pattern ]
binding-modifier = "mut" | "ref" | "ref mut"
```

**G37.** `|` binds loosest, so `A | B` is one alternative list. `@` binds
tighter: `n @ 1..=5 | other` has two alternatives, the first binding `n`.
Parentheses let an `@` binding cover an alternative list, as in `n @ (1 | 2)`;
every alternative receives the binding. Alternatives MUST bind the same names
(`E2041`).

**G38.** A range pattern has a literal start and end and is written `..` or
`..=`. String literals are not patterns (`E1011`). A rest pattern is `..`; in an
array it may appear at most once. In a named field list, `..` MUST be last.

**G39.** A bare identifier is a path-pattern candidate. It is resolved in the
value namespace: a variant binding becomes an enum pattern, and every other
name, or no name, is a binding. `Ident(...)` is a positional variant pattern
candidate and MUST resolve to a variant (`E2032`). A struct pattern is
`Struct { ... }`; a named variant pattern remains `Enum::Variant { ... }`.
Named field shorthand `Point { x }` binds `x`, and `Ident @ subpattern` is
always a binding. `mut name`, `ref name`, and `ref mut name` are binding
modifiers; any other combination or placement is `E2125`. `ref` is contextual:
it is a modifier only when followed by a binding name or `mut`, and otherwise
remains an ordinary identifier. A shorthand field may carry a modifier
(`Point { ref x }`), while a modifier before an explicit `field: pattern` is
`E2125`. An `&pattern` or `&mut pattern` is a reference pattern that peels one
reference layer, binds tighter than `|` and `@`, and rejects a non-reference
value (`E2126`); `&&pattern` is two nested shared reference patterns. Static
resolution and fallback are specified by S77 and S47.

**G40.** An `if let` or `while let` pattern may be refutable, including
reference patterns and binding modifiers. A `let` pattern without `else`, a
function or trait-default parameter pattern, and a closure parameter pattern
MUST be irrefutable (`E3161`, `E3162`, `E3163`); a `let ... else` pattern may be
refutable and its `else` block MUST diverge (`E3164`). A `for` pattern over a
built-in range, array, or slice MUST be irrefutable (`E3034`); binding modifiers
and reference patterns in it obey the same rule. A `match` pattern may be
refutable, and the whole match MUST be exhaustive (`E3032`). An empty match is
exhaustive only for an uninhabited scrutinee type.

## `cfg` expressions

```text
cfg-expr    = cfg-or
cfg-or      = cfg-and { "||" cfg-and }
cfg-and     = cfg-unary { "&&" cfg-unary }
cfg-unary   = "!" cfg-unary | "(" cfg-expr ")" | cfg-atom
cfg-atom    = cfg-primary [ ( "==" | "!=" ) cfg-value ]
cfg-primary = "feature" "(" STR ")"
            | "env" "(" STR ")"
            | "target" "." ( "os" | "arch" | "env" | "pointer_width" )
            | "debug_assertions" | "test" | "bench"
cfg-value   = STR | INT | "true" | "false"
```

**G41.** `cfg` has no arbitrary keys. A string literal in key position, an
unknown key, or an unknown `target` field is `E2084`. `feature` and `env` take
exactly one string argument.

**G42.** `!` binds tighter than `&&`, which binds tighter than `||`. Comparisons
are allowed only between a `cfg` atom and a literal; the static semantics
defines which pairs are well-typed. A malformed expression is `E2085` when it is
in a position where `cfg` is not meaningful, otherwise `E1002`/`E2084`.

## Precedence and ambiguity summary

**G43.** The precedence table above is exhaustive. Parentheses override it. `as`
is the only type-directed postfix operator; every other postfix has higher
precedence. Assignment and update targets are places; `&&`/`||` are control
flow, not arithmetic.

**G44.** A `>>` token closes two generic lists when nested:
`Wrapper<Wrapper<T>>` is parsed as two closing `>` tokens. Whitespace does not
change this.

**G45.** A file is parsed even when it contains syntax errors. The parser
recovers at item, statement, expression, type, and pattern boundaries and
returns a total tree with `Error` nodes. Recovery is an implementation
requirement, not a separate accepted language: a file with any syntax error is
not a valid Seal program, even though the compiler can still expose its tree to
an editor.

**G46.** A type alias is `type Name<...> = Type;`. `type` is contextual: it
starts an alias only at item-start position, and remains an identifier
everywhere else. The target is ordinary type syntax. The alias accepts the
ordinary visibility, `cfg`, `deprecated(...)`, and attribute prefixes; `@test`
and `@bench` are rejected by their target rules (`E2120`), while `bench`,
`export`, and `unsafe` do not apply (`E1001`/`E3071`). A missing `=` or `;` is `E1002`. A bound
on an alias parameter or a `where` clause on the alias is retained by the parser
and rejected by lowering (`E2096`). `extern type` remains the separate
opaque-type production.

**G47.** A union item is `union Name<...> where ... { field: Type, ... }`. The
field list is the struct field list, so fields are named, may carry the ordinary
field visibility, and may be empty only syntactically: lowering requires at
least one field (`E2110`). There is no positional or tuple union form. `union`
is contextual: it starts an item only at item-start position and is an ordinary
identifier elsewhere. The ordinary visibility, `cfg`, `deprecated(...)`, and
`bench` modifiers apply, and the `@cfg`/`@deprecated` attributes are accepted;
`@test` and `@bench` are rejected by their target rules (`E2120`). `extern union` is a malformed external declaration
(`E1015`) because a C union's active member is not a Seal contract.

**G48.** A union literal uses the `struct-literal` production and names exactly
one field (`E2111`); the bare field shorthand from G31 applies. There is no
functional-update form: `..base` is a syntax error inside a literal.

**G49.** A union pattern uses the `IDENT "{" named-pattern-fields "}"`
production and names exactly one field; zero fields, several fields, and a
rest (`..`) are `E2115`. A positional form `Name(pattern)` reaches the parser as
an enum variant pattern and is `E1011` because the name is not qualified with an
enum.

**G50.** An `impl` method is a `function-item`, so it accepts the same `const`
and `unsafe` qualifiers as a free function in either order. In an inherent impl
`const func` declares a constant method (S74). A trait declaration accepts only
an `unsafe func` signature; `const` there is `E1001`. An implementation of a
trait parses the marker like any other method, and lowering rejects it with
`E1016` because the trait contract has no constness component.

**G51.** A declaration attribute is `@name` or `@name(args)`. The name is a
single identifier; attribute names are compiler-owned and are not reserved
words. Ordinary arguments are positional or named; a named argument is written
`name: value` or `name = value`, and both spellings produce the same argument.
A value is a string, integer, boolean, `::` path, a nested call `name(args)`, or
a bare `@name`; a trailing comma is accepted. A nested call uses the same
argument grammar at any depth, and only a single-segment name may take
arguments, so a qualified path followed by `(` is `E1017`. Arbitrary
expressions and negative, floating, character, or C-string literals are
`E1017`. `@cfg(...)` is the exception: its one argument is the typed
configuration condition defined by `cfg-expr`, not an ordinary attribute value.
Attributes may appear in the prefix of an item, module declaration, import,
field, variant, trait method, impl method, or extern member; they are kept in
source order and documentation comments must precede the prefix. `@test`,
`@bench`, `@cfg(...)`, `@deprecated(...)`, `@track_caller`, `@supermacro(...)`,
`@macro_helper`,
`@host("...")`, and `@derive(...)` are the built-in attributes. `@test`,
`@bench`, and `@track_caller` are word-only; `@cfg` takes one condition;
`@deprecated` takes the named string entries `since`, `note`, and `replacement`;
`@supermacro` takes the structured macro contract; `@host` takes one dotted
operation name; `@derive` takes one or more paths. A closure is an expression
and has no attribute position, so a macro attribute can never describe one.
The legacy `test` word, `bench` word, `cfg(...)`, and `deprecated(...)` are
compatibility aliases with the same semantics. `@` in a pattern remains the
binding token. Target, argument, duplicate, unknown-name, and conflict rules are
S78.

**G52.** An associated-type declaration in a trait body is
`type Name [<...>] [: Bounds];`. It takes no visibility modifier, because the
declaration is part of the trait's surface; the declaration prefix still accepts
`cfg` and `deprecated(...)`. A non-empty parameter list is a generic associated
type and is rejected with `E3123` (G56). Writing `= Type` in a trait body is
`E3123`: an implementation chooses the type. A missing `;` is `E1002`. A name
that repeats another declaration or a method of the same trait is `E3124`.

**G53.** An associated-type definition in a trait implementation is
`type Name = Type;`. The `=` and the target type are required (`E1002`), and a
bound list on the definition is `E3123` because the declaration owns the
bounds. A definition in an inherent impl parses and is rejected by lowering
(`E3123`). A duplicate definition, or a definition that repeats a header
binding for the same name, is `E3124`.

**G54.** An equality binding is `Name = Type` inside a generic argument list.
It is accepted on a trait path in a bound, a `where` predicate, a supertrait, an
impl header, and a `dyn` type. A binding without a type after `=` is `E1002`,
and a bound entry `Name: Bounds` in the same position is `E3127` with the help
to write `Name = Type` or to put the bound on the declaration. Bindings are not
accepted in a type path, an expression turbofish, or a `use` declaration; the
placement is `E3127`.

**G55.** A qualified projection is `<Type as Trait>::Name`, optionally followed
by an argument list. The nested closer is split by G44, so
`<Pair<i32> as Trait<A = u8>>::Name` parses. A missing `as`, `>`, `::`, or name
is `E1002` and recovers at the nearest type or item boundary, so one malformed
projection does not cascade. A concrete base with no implementation is reported
at lowering (`E3129`), not by the parser.

**G56.** A parameter list on an associated-type declaration, definition, or
projection parses and is rejected with `E3123` (`a generic associated type is
not supported`). The syntax is reserved for a later language item, so the
failure is one targeted diagnostic rather than a parse cascade.

## Declarative macros

**G57. Macro definition and rules.** A macro is an item:

```text
macro-item     = [ visibility ] "macro" IDENT "->" macro-kind "{" rule { rule } "}"
macro-kind     = "expr" | "ty" | "pat" | "stmt" | "item"
rule           = matcher "=>" template [ ";" ]
matcher        = ( "(" nodes ")" ) | ( "[" nodes "]" ) | ( "{" nodes "}" )
template       = tokens
```

`macro` is a contextual word: it introduces a definition only at item position,
followed by a name and `->`. In any other position it is an ordinary
identifier, so `func macro()` and `let macro = 3;` parse as before. A definition
MUST carry at least one rule and a `-> macro-kind`; a missing rule, kind,
matcher, or separator group is `E2200`, and a kind outside the five spellings is
`E2201`. A definition accepts a visibility, `@cfg`, `@deprecated`, and doc
comments; `unsafe`, `const`, `export`, `bench`, `@test`, and `@bench` are
`E2079` or `E2120`. Generic parameters after the name are `E2200`.

A rule's matcher is exactly one delimited group. The call's delimiter does not
have to equal it: `name!(a)`, `name![a]`, and `name!{a}` hand the same nodes to
the matcher. Rules are separated by `;`, which is optional after the last rule.
A `;` inside a `stmt` or `item` template belongs to the template group, not to
the rule separator.

**G58. Macro calls and positions.** A call is a path, `!`, and exactly one
delimited group:

```text
macro-call     = macro-path "!" ( "(" tokens ")" | "[" tokens "]" | "{" tokens "}" )
macro-path     = IDENT { "::" IDENT }
```

`!` that is not followed by a delimiter is `E1006`. A call is an expression, a
type, a pattern, a statement, or an item according to its declared kind:

| Kind   | Call position                          | Expansion                            |
| ------ | -------------------------------------- | ------------------------------------ |
| `expr` | expression                             | one expression                       |
| `ty`   | type annotation, cast, field type      | one type                             |
| `pat`  | pattern, including a match arm         | one pattern                          |
| `stmt` | statement position inside a block      | a list of statements                 |
| `item` | item position of a module              | a list of declarations               |

A call in any other position is `E2221`. A call is not a declaration: it
accepts no visibility and no modifier other than `@cfg`; the others are
`E2079`. A `@cfg` on an item call is evaluated before matching or resolution.
An unqualified call resolves the current module, then the file's imports and
globs, then the package prelude; a qualified call resolves its module prefix
and looks the last segment up in the macro namespace, including public
re-exports. A call that names no macro is `E2220`.

**G59. Matcher nodes, captures, and repetitions.** A matcher is a sequence of
nodes over token trees:

```text
nodes          = { node | literal-token | group }
node           = capture | matcher-repetition
capture        = "$" IDENT ":" capture-kind
capture-kind   = "expr" | "ty" | "pat" | "path" | "ident" | "literal"
               | "block" | "item" | "stmt" | "attr" | "vis" | "tt"
matcher-repetition = "$" group ( "*" | "+" | "?" ) [ separator ]
separator      = punct
```

A literal token in a matcher MUST match the same token in the call, and a group
MUST match a group with the same delimiter and contents. A capture binds the
tokens it matches for the rest of the rule. Capture names are unique across the
whole rule (`E2204`). A kind outside the fixed set is `E2201`.

A repetition matches zero or more (`*`), one or more (`+`), or zero or one
(`?`) elements. `?` takes no separator. A separator is exactly one punctuation
token; an identifier, a literal, a delimiter, or `*`/`+`/`?` as separator is
`E2203`. A repetition whose body has more than one node requires a separator; a
missing operator, an empty body, or a `?` with a separator is `E2203`. A
separator written as the first token of the body is part of every element,
including the first. Matching is greedy with backtracking, and it never
recurses per element. Repetitions nest at most sixteen deep (`E2205`).

**G60. Item calls and the fixed point.** An item call may appear wherever an
item may appear in a module, in any order relative to the module's other
items. Item calls are expanded to a fixed point of at most 64 rounds; a call
whose macro is not yet known is deferred until the next round, and the calls
still pending after a round with no progress are `E2220`. A chain that keeps
producing new calls without repeating a state is `E2226`. The declarations a
call generates belong to the invoking module, are ordinary declarations
afterwards, and are available to the whole module regardless of source order. A
generated `module` is `E2243`.

**G61. Capture kinds, boundaries, and stop sets.** Seven kinds are
self-delimiting: `ident`, `literal`, `vis`, `tt`, `block`, `item`, `stmt`. The
remaining kinds (`expr`, `ty`, `pat`, `path`, `attr`) are bounded by the next
literal token or group in the matcher; two adjacent unbounded captures are
`E2202`. A fragment capture is parsed by the fragment parser, not by scanning
for a token: the longest fragment that parses and stops before the token the
matcher expects next wins. A `tt` capture is exactly one token tree, a `block`
is exactly one braced group, and `vis` matches one explicit visibility word
rather than its absence. An `item` or `stmt` capture is self-delimiting and
consumes one whole item or statement. A capture directly before a repetition is
bounded by that repetition only when the repeated body starts with a literal
token or a group.

A template is the token sequence after `=>` in the declared output grammar. `$name` is a hole for the capture `name` of
the same rule; `$name:kind` in a template is `E2200`, and a name the rule does
not bind is `E2208`. `#name` and `#self` name the call site (`E2241` when the
sigil is not followed by an identifier or `self`). A backtick template splits
fixed text and `$name` holes and MUST produce one legal non-keyword identifier
(`E2209`). A template repetition repeats its body once per element of every
capture it uses; a capture bound deeper than the repetition, or a repetition
with no driver at all, is `E2205`; drivers with different lengths are `E2228`.
A template that does not parse in the declared grammar, or has more than one
fragment where one is required, is `E2206`; a hole where its kind is illegal is
`E2207`. The template of a `stmt` or `item` macro is the contents of exactly one
braced group; the braces are not emitted.

## Associated constants

**G62.** An associated-constant declaration in a trait body is
`const Name ":" Type [ "=" expression ] ";"`. The declaration takes no
visibility modifier (`E2079`), no `func` or `unsafe` qualifier (`E2079`), and no
parameter list: `const Name<T>: Type;` parses and is rejected with `E3123`
because the form is reserved for a later language item. The declaration prefix
accepts `cfg` and `deprecated(...)` like any item; `@test`, `@bench`, and
`@track_caller` are `E2120`. A missing `;` is `E1002`. A name that repeats
another constant or a method of the same trait is `E3141` at lowering. An
associated type may share the spelling.

**G63.** An associated-constant definition in an implementation is
`const Name ":" Type "=" expression ";"`. The production is the same in a trait
implementation and in an inherent implementation. The parser accepts a form
without a value, and lowering rejects it with `E3142` because an implementation
must supply the value; a visibility modifier is `E2079`, a parameter list is
`E3123`, and a name that repeats another definition or a method of the same
implementation is `E3141`.

**G64.** In expression position `<Type as Trait>::Name`
names an associated constant, an associated function, or a trait method. The
name can be followed by a member argument list `::<...>` for the generic
parameters of an associated function or trait method; the list accepts type
and const arguments under the same rules as G15. The member list follows the
associated name and is separate from the trait's own arguments in `Trait<...>`.
A method in call position takes its receiver as the first argument and applies
no implicit autoref. The nested closer is split by G44, so
`<Pair<i32> as Trait>::MAX` parses. A missing `as`, `>`, `::`, or name is
`E1002` and recovers at the nearest expression boundary. A base that is the
trait name itself is `E2027`; selecting a constant through a trait object is
`E3143` (S110).

**G65.** A constant read is `Type::Name`, `Type::<args>::Name`,
`T::Name`, `Self::Name`, or the qualified form of G64. `Self::Name` is a
concrete type read in an impl and a trait projection in a trait body; outside a
trait or impl it is `E2059`. A type argument list on a read in expression position requires the turbofish spelling; `Pair<i32>::SIZE`
is the comparison `Pair < i32 > ::SIZE` and is rejected as an expression
(`E1003`).

## Grammar diagnostics

The stable syntax codes are:

| Code | Meaning |
|------|---------|
| `E1001` | unexpected token or malformed item shape |
| `E1002` | expected a specific token or delimiter |
| `E1003` | expected an expression |
| `E1004` | expected a type |
| `E1005` | expected an identifier |
| `E1007` | `let` without a type or initializer |
| `E1008` | nesting limit exceeded |
| `E1009` | malformed array length |
| `E1010` | malformed enum or variant field form |
| `E1011` | malformed pattern, range, or match arm |
| `E1012` | `const`/`static` without a type or initializer |
| `E1013` | invalid `const`/`static` form |
| `E1014` | file-scope item inside a block |
| `E1015` | `extern union` declaration |
| `E1016` | `const func` in a trait implementation |
| `E1017` | malformed declaration attribute |
| `E1021` | parameter pattern in a declaration without a body |
| `E1022` | `let ... else` without an initializer |
| `E1023` | unparenthesized or-pattern in a closure parameter |
| `E2069` | invalid module declaration position or duplicate |
| `E2075` | reserved `root` in a module/import position |
| `E2076` | retired; glob imports are supported |
| `E2079` | modifier in an invalid position |
| `E2084` | unknown or malformed `cfg` key |
| `E2085` | `cfg` in an invalid position |
| `E3071` | `unsafe` on a non-function |
| `E3081` | malformed external declaration |
| `E3088` | malformed variadic parameter list |
| `E3089` | mutable C function pointer |
| `E3090` | interior NUL in a C string literal |
| `E3091` | malformed `link` directive |
| `E3092` | nested or statement-level `extern` |
| `E3093` | generic external declaration |
| `E3099` | C function signature used as a value type |

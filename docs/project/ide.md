# The language server: completion and signature help

`seal-ide` answers editor requests from a parsed, type-checked snapshot of one
file. The LSP layer (`seal-lsp`) translates the protocol and carries the
standard library, so every answer uses the same facts the compiler uses.

## The position decides what the caret offers

The completion entry point classifies the caret before it collects anything.
The classification is a small state machine over the tokens before the caret and
the item that contains it; a wrong class is not a cosmetic problem, because each
class offers a different namespace.

| Written at the caret | Class | Names offered |
| --- | --- | --- |
| `name.` | Member | fields, methods, variants of the receiver |
| `name::` | Path | items of the named module, package, or type |
| `use a::` | Path (use) | public items only, no methods |
| `let x: `, `-> `, `as `, `impl `, `where T: ` | Type | structs, enums, unions, traits, aliases |
| `T::` inside a type | Type (qualified) | associated types and variants |
| `@` | Attribute | attributes of the language and the project |
| after `!` of a macro call | Macro name | macros the scope and imports reach |
| `"{` in a format literal | Format hole | expression names, then a format spec |
| `'` before a name | Region | regions the scope declares |
| inside a parameter list | Parameter | patterns for a parameter |
| start of an item | Item prefix | modifiers, `func`, `struct`, `use`, ... |
| start of a statement | Expression (statement) | expressions and statement keywords |
| `type A = ` | Type | types only, never values |
| inside `struct S { ... }` | Aggregate body | next field snippet |
| inside a struct literal | Struct field | fields of the literal's type |
| inside `match` arms, `if let`, `while let`, `for`, `let`, `let ... else`, parameters, or closures | Pattern | variants, fields, bindings, `_`, modifiers, and `if let` patterns |
| inside a string, comment, `use` alias | Suppressed | nothing |

The type and value split is strict: a value keyword such as `true` never
appears as a type, and a type keyword never appears as an expression. An
unfinished declaration still classifies, because the token scan that recovers
it reads what the source wrote instead of the recovered tree.

## Members: the receiver walks the same path in every feature

A member request resolves the receiver once, then walks it. The walk is shared
by completion, signature help, and the chain resolver, so the three features
never disagree about a receiver.

The walk, in order:

1. The type check result for the expression, when the expression is intact.
2. The declared type of a field or the declared return type of a call, for a
   receiver the type check could not describe.
3. Pointer, reference, and `dyn` layers, which reach the pointee.
4. The impl tables: declaration-backed impls, and impls without a declaration
   that are matched token by token with the receiver (a `*[T]` receiver matches
   `impl<T> Hash for *[T]`).
5. Bounds from the trait declaration, the `where` clause, and supertraits,
   followed transitively and deduplicated.
6. The bound written on a type parameter, which reaches the members of the
   bound.

`Self` is replaced with the self type of the innermost enclosing impl, or with
the trait name inside a trait body, before a receiver is resolved. A field or
method typed `*Self` therefore answers like the concrete type.

## Impls without a declaration

The standard library writes some impls as a table of `impl Trait for Type`
entries with a `##` comment that names the methods, so the table has no
declaration to lower. The completion matcher compares the receiver against the
entry key:

- a generic parameter in the key, written `$T`, matches one type argument;
- a receiver written as a reference also matches the key without the reference,
  so `impl str` answers a `*str` receiver;
- lifetime arguments are ignored on both sides;
- the match is structural over the tokens, not textual, so `*[i32]` does not
  match `*[T]` by accident.

A qualified name that starts with `path::` names a variant only when the
declared enum has that variant; otherwise it is a struct literal with a
qualified path.

## A broken buffer still answers

Editors ask for completion in buffers that do not parse. Two rules keep the
answers honest:

- The receiver of the current dot comes from the tokens immediately before it,
  not from a recovered node that may span several lines and join two accesses.
- Signature help resolves the callee through the same receiver walk, so an
  argument list split across lines still describes the correct function.

## Ranking and filtering

The ranking is one score per match: prefix first, word boundary second,
subsequence last. The filter text of an item is its name, or the final segment
of its path for an auto-import candidate. Auto-import never adds a macro name,
because a macro is invoked with a bang and the macro collector already offers
it.

## Tests

`crates/ide/tests/completion.rs` covers each class in the table above, the
member walk, impls without a declaration, bounds, supertraits, chains, and
recovery. `crates/ide/tests/signature_help.rs` covers the argument walk.
`crates/lsp/tests/stdio.rs` runs the protocol end to end against the real
standard library, including a `*str` receiver that offers `clone` and a
`*[i32]` receiver that offers `hash`.

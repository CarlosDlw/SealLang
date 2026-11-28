# Declarative macros

A declarative macro is a module item. It names the position it produces and
keeps a list of rules; the first rule whose matcher accepts the call wins.

```seal
macro doubled -> expr { ($value:expr) => $value + $value }

func main() -> i32 {
  doubled!(21)
}
```

## Definition

```text
macro IDENT -> KIND { RULE ; RULE ; }
```

`KIND` is one of:

| Kind    | Produces                        | Where a call may appear              |
| ------- | ------------------------------- | ------------------------------------ |
| `expr`  | one expression                  | expression position                  |
| `ty`    | one type                        | type position                        |
| `pat`   | one pattern                     | pattern position                     |
| `stmt`  | a statement list                | statement position in a block        |
| `item`  | an item list                    | reserved for item position           |

A matcher is exactly one delimited group: `( ... )`, `[ ... ]`, or `{ ... }`.
The call's own delimiter is transparent, so `name!(a)`, `name![a]`, and
`name!{a}` all hand `a` to the matcher. The `;` after a rule is required between
rules and optional after the last one.

`macro` is only a keyword at item position with a well-formed header; everywhere
else it is an ordinary identifier. A definition inside an `impl`, `trait`,
`extern` block, or a function body is rejected by that context's own item rule.

## Matchers

| Fragment | Accepts                                              |
| -------- | ---------------------------------------------------- |
| `expr`   | an expression                                        |
| `ty`     | a type                                               |
| `pat`    | a pattern                                            |
| `stmt`   | a statement                                          |
| `item`   | an item                                              |
| `ident`  | one identifier                                       |
| `path`   | a path                                               |
| `literal`| a literal token                                      |
| `block`  | a braced block                                       |
| `vis`    | a visibility modifier                                |
| `attr`   | an attribute                                         |
| `tt`     | one token tree, reparsed where it lands              |

A capture is written `$name:kind`. A repetition is written `$( ... )`, `$( ... )*`,
`$( ... )+`, or `$( ... )?`, with an optional separator before the operator, as
in `$($element),*`.

## Templates

Holes of a capture are written `$name`; a repetition in the template repeats its
body once per captured element:

```seal
macro array -> expr { ($($element:expr),*) => [$($element),*] }
```

The template is validated in the grammar of the declared kind when the
definition is compiled, not at each call. A hole in a position its capture kind
cannot fill, a capture that never reaches the template, and a rule an earlier
rule already covers are all reported at the definition.

## Name resolution

A call resolves like any other name in the macro namespace: the current module,
the file's imports, its globs, and the package prelude. A qualified call names a
module first:

```seal
use maths::doubled;
func main() -> i32 { doubled!(2) + maths::doubled!(2) }
```

Macros and other items live in different namespaces, so a macro and a function
may share a name.

## Item macros

A `-> item` macro is called where a declaration may stand. The call produces one
document of declarations, and each declaration belongs to the module that made
the call, after the call itself:

```seal
macro point -> item {
  ($name:ident) => {
    struct #name { x: i32, y: i32 }
  }
}

point!(Origin);
```

The declarations are expanded to a fixed point before any body is lowered, so a
call may produce another item macro and call it, and a call may name a macro a
later call produces. A declaration that never resolves is an error at the end of
the point, and a chain that never settles is `E2226`. An item macro cannot
produce a `module`: the module tree is built from source, so a generated one is
`E2243`.

`@cfg` is evaluated for a generated declaration in the invoking package, and a
disabled declaration is absent, as if it had never been written.

## Generated names

A name a template writes is private to the expansion that wrote it. To have the
text around the call name it, write the name as `#name` (the caller supplies the
spelling) or as a backtick identifier template. A `public` or `internal`
declaration whose name is not spelled by the caller is `E2242`, because the
visibility promises a reader that the caller's context cannot reach.

```seal
macro counter -> item {
  () => {
    func bump() -> i32 { 1 }        // private: only this expansion can name it
    public func #reset() -> i32 { 0 } // public: the caller names it `reset`
  }
}
```

A generated `use` binds its name for that expansion only. A generated `public
use` is a re-export like any other and must be spelled by the caller.

## Generated macros

An item macro may declare a macro. It is callable from the next expansion
onward, and it belongs to the invoking module, not to the macro that wrote it.
Its body resolves the declarations of the unit that declared it first — a
sibling item, a sibling import, a sibling macro — and then the world of the
template it came from:

```seal
macro instrument -> item {
  () => {
    macro measure -> item { () => { func #taken() -> i32 { 0 } } }
    public macro #run -> item { () => { measure!(); } }
  }
}

instrument!();
run!();
```

A call inside a generated macro's body that spells the macro's own name is a
recursive call to it, so a private generated macro can recurse without a caller
capturing the name. Two macros the same unit declared are siblings and call each
other by spelling.

The rules of a generated macro cannot capture: `$name` and `#name` in its
matcher and template are read by the expansion that compiled the template, so
the declaration reports the unknown capture (`E2208`) instead of binding a
caller-dependent name.

## Hygiene

Tokens a template contributes carry the definition's syntax context, while
tokens a capture contributes keep the caller's. A name written in a template
therefore never captures a caller's local, and a captured reference keeps
pointing at the caller's binding even when the template reuses the spelling:

```seal
macro with_tmp -> expr { ($value:expr) => { let tmp = 99; $value } }

func main() -> i32 {
  let tmp = 1;
  with_tmp!(tmp) // reads the caller's `tmp`, not the template's
}
```

A binding a statement or pattern template introduces is spliced into the caller's
block or arm, but its name stays in the definition's context and is not visible to
the caller's own code.

## Diagnostics

| Code    | Meaning                                                       |
| ------- | ------------------------------------------------------------- |
| `E2200` | a rule header is malformed, or a rule is missing its `;`      |
| `E2201` | the declared kind is not a macro output kind                  |
| `E2202` | a capture can match an unbounded amount of input              |
| `E2203` | a repetition is malformed                                     |
| `E2204` | a capture name is bound twice in one matcher                  |
| `E2205` | matcher nesting is too deep                                   |
| `E2206` | the template does not parse in its output grammar             |
| `E2207` | a hole sits where its capture kind cannot fill                |
| `E2208` | a template names a capture its matcher does not bind          |
| `E2210` | two rules are identical                                       |
| `E2220` | the call names no macro in scope                              |
| `E2221` | the macro's kind does not match the position of the call      |
| `E2222` | no rule accepts the call's arguments                          |
| `E2223` | a `tt` splice does not parse where it lands                   |
| `E2224` | expansion nesting exceeds the limit                           |
| `E2225` | expansion work exceeds the limit                              |
| `E2226` | expansion rounds exceed the limit                             |
| `E2228` | repetition lengths disagree inside one repetition              |
| `E2241` | `#` is not followed by an identifier                          |
| `E2242` | a generated `public`/`internal` name is not caller-visible     |
| `E2243` | an item macro tried to produce a module                       |

`@cfg` and `@deprecated` apply to a definition. `unsafe`, `const`, `export`, and
`@test`/`@bench` do not: they describe a function, and a macro definition is not
one.

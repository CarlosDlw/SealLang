# Declarative macros

Status: implemented in the current language version. `E2240` is registered for
a definition-site visibility failure that ordinary name resolution reports
today; every other code in this chapter is emitted by the compiler.

A declarative macro is a module item that rewrites a call into the code its
rules describe. It names the position its result occupies, keeps an ordered list
of rules, and the first rule whose matcher accepts the call's arguments wins.
Matching and emission work on token trees, so a macro never sees types, values,
or names — only the tokens the caller wrote and the tokens the template spells.

```seal
macro doubled -> expr { ($value:expr) => $value + $value }

func main() -> i32 {
  doubled!(21)
}
```

Expansion happens before lowering: a call is replaced by its tokens, those
tokens are parsed in the declared grammar, and the fragment is lowered where the
call stands. Everything that can be decided from the definition alone — the
shape of each matcher, whether a repetition is legal, whether a template hole
can occupy its position — is decided when the definition is compiled, so a call
never fails for a reason that was visible without it.

This chapter covers the macro system as implemented. The language
specification does not yet have a normative chapter for macros, so this guide
and the error catalogue in `crates/error-codes` are the reference.

## 1. Defining a macro

```text
macro IDENT -> KIND { RULE RULE … }
RULE := MATCHER => TEMPLATE ;
```

A definition is an ordinary item of a module: it may carry a visibility, a doc
comment, `@cfg`, and `@deprecated`. The five output kinds are:

| Kind   | Expansion produces      | Legal at                                   | Template shape              |
| ------ | ----------------------- | ------------------------------------------ | --------------------------- |
| `expr` | one expression          | expression position                        | tokens up to the rule's `;` |
| `ty`   | one type                | type position                              | tokens up to the rule's `;` |
| `pat`  | one pattern             | pattern position                           | tokens up to the rule's `;` |
| `stmt` | a list of statements    | statement position inside a block          | exactly one braced group    |
| `item` | a list of declarations  | item position of a module                  | exactly one braced group    |

```seal
macro pair -> ty { ($ty:ty) => ($ty, $ty) }

macro swap -> stmt {
  ($left:ident, $right:ident) => {
    let temporary = $left;
    $left = $right;
    $right = temporary;
  }
}
```

The matcher is exactly one delimited group — `( … )`, `[ … ]`, or `{ … }` — and
the delimiter of the call does not have to match it: the call's own delimiter is
transparent, so `name!(a)`, `name![a]`, and `name!{a}` hand `a` to the same
matcher. A `;` is required between rules and optional after the last one.

`macro` is a keyword only at item position followed by a name. Everywhere else
it is an ordinary identifier, and `func macro()`, `struct macro { … }`, and
`let macro = 3;` are unaffected. A definition inside an `impl`, a `trait`, an
`extern` block, or a function body is rejected by that context's own item rule.

A definition with no rule, a missing `-> kind`, a missing matcher group, a
missing `;` between rules, or generic parameters on the name is `E2200`; a kind
outside the five spellings is `E2201`. Two definitions with the same name in one
module are `E2001`, exactly like any other item.

Prefixes a macro cannot carry:

| Prefix                          | Result                                                    |
| ------------------------------- | --------------------------------------------------------- |
| `unsafe`, `const`, `export "c"` | `E2079`: a macro is not a function, extern symbol, or value |
| `bench`, `@test`, `@bench`      | `E2120`: an expansion is never benchmarked and is not an entry point |

Visibility, `@cfg`, `@deprecated`, and doc comments are the prefix a definition
accepts. A deprecated macro warns at every call site.

## 2. Matching the call's arguments

A call passes one delimited group of tokens. Matching is recursive over token
trees and ordered: rules are tried from the first, and the first rule that
consumes every argument token wins. A rule that matches only a prefix of the
arguments does not match at all.

### 2.1 Literal tokens and groups

A token written in a matcher must match the same token in the call, and a group
written in a matcher must have the same delimiter and match its contents:

```seal
macro define -> item {
  ([$name:ident: $value:expr]) => { const `$name`: i32 = $value; }
}

define!([ANSWER: 42]);
```

`define!([ANSWER: 42])` matches; `define!((ANSWER: 42))` does not, because the
bracket group is part of the matcher, and neither does `define!(ANSWER: 42)`,
which has no group at that position.

### 2.2 Captures

A capture is `$name:kind`. It binds the tokens it matches under that name for
the rest of the rule and for the template. The kinds are fixed:

| Kind      | Matches                                                       |
| --------- | ------------------------------------------------------------- |
| `expr`    | one expression                                                |
| `ty`      | one type                                                      |
| `pat`     | one pattern                                                   |
| `path`    | one path, such as `a::b`                                       |
| `ident`   | one identifier; a keyword and `_` are not identifiers          |
| `literal` | one literal token: number, string, C string, character, `true`, `false` |
| `block`   | one braced group `{ … }`                                       |
| `item`    | one item                                                       |
| `stmt`    | one statement                                                  |
| `attr`    | `@name` or `@name( … )`                                        |
| `vis`     | one of `public`, `internal`, `private`                         |
| `tt`      | one token tree: a single token, or one balanced group           |

Two of these rules surprise people:

- A `literal` capture is exactly one token, so `-1` needs two: the `-` and the
  literal. Capture the whole value with `$value:expr` instead.
- A `vis` capture requires an explicit visibility word; it does not match the
  absence of one. To accept both, write two rules.

The extent of an `expr`, `ty`, `pat`, or `path` capture is decided by the parser,
not by scanning for a token: the compiler asks the fragment parser for the
longest fragment that parses and stops at the token the matcher expects next.
That is what keeps a comma inside a type where the matcher expects a comma
between arguments:

```seal
macro each -> expr {
  ($($ty:ty),*) => { /* one iteration per whole type */ }
}
```

With that matcher the comma after the capture bounds it, so `each!(Vec<i32, A>,
i32)` sees two types, not three fragments. `item` and `stmt` captures parse one
whole item or statement and are therefore self-delimiting; every other
multi-token capture needs a boundary.

### 2.3 Boundaries

A capture that can span more than one token needs a place to stop; otherwise the
engine cannot know how many tokens belong to it. Seven kinds are self-delimiting
(`ident`, `literal`, `vis`, `tt`, `block`, `item`, `stmt`); the rest are bounded
by whatever follows them in the matcher — a literal token or a group.

```seal
// E2202: nothing separates the two captures.
macro both -> expr { ($left:expr $right:expr) => $left + $right; }
```

Writing a literal between them fixes it:

```seal
macro both -> expr { ($left:expr, $right:expr) => $left + $right }
```

Replacing one side with a single-token kind does the same, so `($name:ident =
$value:expr)` needs no other boundary.

A capture directly before a repetition is bounded by the repetition only when
the repeated body starts with a literal token or a group; a body that starts
with a capture gives the first capture no boundary (`E2202`).

### 2.4 Repetitions

A repetition matches a sequence of elements and binds one value per element:

| Form             | Elements                        |
| ---------------- | ------------------------------- |
| `$( … )*`        | zero or more                    |
| `$( … )+`        | one or more                     |
| `$( … )?`        | zero or one                     |

A separator written after the group sits between elements:

```seal
macro list -> expr { ($($item:expr),*) => [$($item),*] }

list!(1, 2, 3)
```

A separator written as the first token of the body is part of every element,
including the first, so the call has to start with it: `$(, $item:expr)*` accepts
`, 1, 2` and emits the comma before each element. Use that form when the
separator belongs before an element rather than between two of them.

Separator rules:

- a separator is exactly one punctuation token; an identifier, a literal, a
  delimiter, or one of `* + ?` cannot be one;
- `?` repeats zero or one element and takes no separator;
- a repeated body with more than one node needs a separator, so the end of an
  element is unambiguous;
- a leading separator is part of every element, including the first.

Matching a repetition is greedy: the engine takes as many elements as it can and
then gives elements back until the rest of the rule matches. A repetition never
recurses per element, so a long list costs a scan, not a stack frame.

Capture names are unique across the whole rule, including names inside nested
repetitions (`E2204`). Repetitions nest at most sixteen deep in a matcher or a
template (`E2205`, also reported when a repetition has no driver — see §3.2).

### 2.5 Rule order

Rules are ordered and the first complete match wins, so a later rule only runs
when every earlier rule failed. Two rules whose matchers normalize to the same
tokens — capture names do not count — are `E2210`: the second could never match.

Two warnings report rules that will never do what the author expects:

| Lint                     | Reported when                                                     |
| ------------------------ | ----------------------------------------------------------------- |
| `unused_macro_capture`   | a capture is bound but never used in that rule's template; a capture named `_` is exempt |
| `unreachable_macro_rule` | an earlier rule is the catch-all `$( $t:tt )*`, so it accepts every input the later rule could |

Both are conservative on purpose: the unreachable analysis only recognizes that
one catch-all shape, so it never claims a rule is dead when it might match.

## 3. Writing the template

A template is written in the grammar of the declared kind, with holes standing
wherever a captured fragment goes.

### 3.1 Holes

A hole is `$name` — the kind is not repeated: `$value:expr` in a template is
`E2200`, because the matcher already fixed the kind. A hole names a capture of
its own rule; a name from another rule, or a name the matcher never binds, is
`E2208` (the note lists the captures that rule does bind).

For the same reason, a hole that names a binding directly before a `:` reads as
the `$name:kind` spelling: a struct field or a parameter written `$field: $ty`
is `E2200`. Name it with a backtick template instead — `` `$field`: $ty `` —
which is also what makes the name visible to the caller (§5.4).

A binding written by a template follows the same rule: `let $name = $value;` is
not a binding named by the capture, while `` let `$name` = $value; `` is.

A hole may only appear where its capture kind is legal: an `expr` hole cannot
stand in a type position and a `vis` hole cannot stand where a value goes
(`E2207`). This is checked at the definition, so the call site is never blamed
for it.

### 3.2 Repetitions in a template

A repetition in a template repeats its body once per element of the captures it
uses. Those captures are its **drivers**, and a repetition without a driver is
`E2205`:

```seal
macro array -> expr { ($($element:expr),*) => [$($element),*] }
```

A capture may be used at the depth it was bound or shallower: inside a
repetition, a capture bound outside it repeats its single value unchanged; a
capture bound deeper than the repetition it is used in has no count, and that is
`E2205`.

When a repetition uses two drivers they must have the same number of elements at
that depth, because the compiler will not invent an order between them (`E2228`):

```seal
macro zip -> expr {
  ($($a:expr),* ; $($b:expr),*) => [[$($a, $b),*]]
}
```

`zip!(1, 2 ; 3)` reports ``` `a` repeats 2 times but `b` repeats 1 time ```,
labelling the hole each capture supplies. Both counts come from the same
repetition, so the natural fix is binding them in one repetition:

```seal
macro pairs -> expr { ($($a:expr => $b:expr),*) => [$($a, $b),*] }
```

A capture may be bound inside a nested repetition and drive the outer one; that
is how a list of lists is emitted.

### 3.3 Expression and pattern splices

An `expr` or `pat` hole is parenthesized when it is emitted, so the caller's
operator precedence cannot change across the splice:

```seal
macro twice -> expr { ($value:expr) => $value * 2 }
```

`twice!(1 + 2)` expands to `(1 + 2) * 2`, not to `1 + 2 * 2`. The parentheses are
inserted by the compiler; the template does not spell them.

Other kinds are spliced as written: a `ty`, `path`, `ident`, `literal`, `block`,
`vis`, `attr`, `item`, or `stmt` hole contributes its tokens unchanged.

### 3.4 `tt` splices

`tt` is the only unchecked splice. Its tokens are emitted verbatim, because the
definition cannot know what a caller will pass, so the compiler reparses the
emitted tokens in the macro's output grammar. When that reparse fails, the
diagnostic points at the hole that supplied the tokens (`E2223`).

```seal
macro spread -> expr { ($($token:tt)*) => { [$($token)*] } }

spread!(1, 2)   // fine: `[1, 2]`
```

A `tt` capture is the usual tool for a variadic macro: it matches any token tree,
binds the whole list with `*`, and splices it back. Prefer a typed capture when
the caller must pass a specific construct — the error then appears at the call,
not at the splice.

### 3.5 Template validation

The whole template is parsed in the declared output grammar when the definition
is compiled, with each hole standing for one value of its kind. A template that
is not one expression (`E2206`), or a hole in an impossible position (`E2207`),
is reported at the definition.

The template of a `stmt` or `item` macro is the *contents* of one braced group,
not a block expression: the braces group the list and are not emitted.

```seal
macro declare -> item {
  ($name:ident) => {
    struct $name { value: i32 }   // two declarations are also fine
    func `make_$name`() -> $name { $name { value: 0 } }
  }
}
```

## 4. Calling a macro

A call is a path, `!`, and exactly one delimited group:

```text
PATH ! ( arguments ) | [ arguments ] | { arguments }
```

`PATH` is a bare name or a module-qualified path. The group's delimiter is
transparent: it only delimits the argument tokens and is not part of what the
matcher sees. `name!()` calls with an empty argument list. A call whose `!` is
not followed by a delimiter is `E1006`.

### 4.1 Where a call may appear

The declared kind decides. A call in any other position is `E2221`, which names
both sides because either may be the mistake:

| Call                   | Position                        | Result                          |
| ---------------------- | ------------------------------- | ------------------------------- |
| `expr` macro           | expression                      | one expression                  |
| `ty` macro             | a type annotation, cast, field  | one type                        |
| `pat` macro            | a pattern, including match arms | one pattern                     |
| `stmt` macro           | statement position in a block   | its statements are spliced      |
| `item` macro           | item position of a module       | declarations are appended       |

A statement macro splices its statements into the enclosing block, so bindings
it introduces land in that block — in the template's own syntax context (§5.3).

```seal
macro announce -> stmt {
  ($name:ident) => { let $name = 1; }
}

func main() -> i32 {
  announce!(ready);   // the statement is spliced into this block
  0
}
```

The statements run in the enclosing block, in order. A binding they introduce
lives in the template's context, so the block's own code cannot name it (§5.3);
use `#name` or a backtick template when the caller must be able to write it.

### 4.2 What a call may carry

A call is not a declaration, so it has no prefix of its own: visibility,
`unsafe`, `const`, `export`, a deprecation, `bench`, and every attribute except
`@cfg` are `E2079`. Write the modifier on the items the call generates instead.

`@cfg` on an item call is evaluated before expansion: a disabled call produces
nothing and is not even resolved.

### 4.3 Item calls and the fixed point

An item macro's declarations belong to the module that made the call, not to the
module that declared the macro. They are available to the whole module — a
function written before the call can use a name the call generates, because
expansion finishes before any body is lowered.

```seal
macro point -> item {
  () => { struct #Point { x: i32, y: i32 } }
}

point!();
func origin() -> Point { Point { x: 0, y: 0 } }
```

Item calls are expanded to a fixed point. A call that names a macro which does
not exist yet is deferred, because a later call in the same round may generate
that macro; a round ends when no call made progress, and the calls still pending
are then reported as unknown macros (`E2220`). The limit is 64 rounds, and a
chain that keeps generating new calls without repeating a step is `E2226`.

Both engines share that fixed point: a host `@supermacro` item call and a
declarative item call are expanded in one round order, and either may generate a
call for the other. A host call that emits a declarative call is therefore
resolved in the next round, and the reverse is true. The round, source-order,
cycle, and limit rules are the same for both engines; the body-level syntactic
cycle of a single expansion stays `E2315`.

A generated declaration is an ordinary declaration after that: it may be
private or public, carry `@cfg`, `@deprecated`, `@test`, `@bench`,
`@track_caller`, be an `impl`, a trait implementation, an `extern` block, or a
macro. What it cannot be is a `module`: the module tree is built from source
before any call expands, so a generated `module` is `E2243`.

## 5. Names, scope, and hygiene

### 5.1 The macro namespace

Macros live in their own namespace. A macro, a function, a type, and a module
may share a spelling without conflicting, and a call only ever resolves a macro:

```seal
macro tools -> expr { () => 1 }

func main() -> i32 { tools!() + tools::helper() }
```

An unqualified call resolves the way a bare name does: the current module first,
then the file's imports (including globs), then the package prelude. A qualified
call resolves its module prefix like any other module path and looks the last
segment up in that module, including its public re-exports:

```seal
use maths::doubled;             // import one macro
use maths::*;                   // or every public one
func main() -> i32 { maths::doubled!(2) + doubled!(3) }
```

A `public use` re-exports a macro like any other item, and a qualified call
through it works the same way.

### 5.2 What a template sees

Tokens a template writes carry the definition's syntax context, so every name in
them resolves beside the definition — the definition's module, that file's
imports, and that package's prelude — and is checked against its visibility
there:

```seal
// tools.sl
module tools;

private func helper() -> i32 { 1 }
internal macro call -> expr { () => helper() }
```

A call `tools::call!()` elsewhere expands to `helper()` resolved in `tools`,
where `helper` is visible, even though the caller cannot name it. Tokens a
capture supplies keep the caller's context and continue to resolve at the call
site; a caller's path is still checked against the caller's module. Generic
parameters follow the same rule: a captured `T` names the caller's `T`, while a
`T` written literally in a template looks for a `T` beside the definition.

### 5.3 Hygiene

Hygiene is what keeps one macro's names out of another's way. Each expansion
allocates a fresh mark, and a token's context is the pair (definition site,
mark); a token a template supplies carries its expansion's context, while a token
a capture supplies keeps the caller's.

A context is really a set of scopes, and resolution compares sets: a reference
sees a binding when every scope of the binding's set is also in the reference's
set. Source code has the empty set, so it sees only bindings that carry no
scopes. Template contexts contain their definition site and mark, so they see
the macro's own bindings and never the caller's; a captured token keeps the
caller's set. When two visible bindings have incomparable sets, neither is a
subset of the other and the name is ambiguous (`E2341`) rather than silently
picking one. A macro that needs a name to read both places joins the sets; §5.7
covers that operation.

Three consequences matter in practice:

- **A template binding is invisible to the caller.** A `let` or pattern the
  template writes is spliced into the caller's block, but the caller's code
  cannot name it (`E2002`).
- **A captured name keeps naming the caller's binding.** Even when the template
  binds the same spelling first:

  ```seal
  macro with_tmp -> expr { ($value:expr) => { let tmp = 99; $value } }

  func main() -> i32 {
    let tmp = 1;
    (with_tmp!(tmp), tmp)   // both refer to the caller's `tmp`
  }
  ```

- **Two expansions of one macro keep separate private names.** Two calls that
  each write a private `helper` produce two definitions; neither shadows the
  other, and a source `helper` in the same module coexists with both.

### 5.4 Generated names: `#name`, `#self`, and backticks

A name written literally in a template is private to its expansion, which is
usually right for helpers and wrong for anything the caller must name. Two forms
make a name caller-visible.

**`#name`** emits the identifier `name` in the caller's context:

```seal
macro counter -> item {
  () => {
    func bump() -> i32 { 1 }          // private: only this expansion can name it
    public func #reset() -> i32 { 0 } // the caller names it `reset`
  }
}
```

`#self` is the same escape for a receiver: it names the receiver at the call
site, which is what an expression macro called inside a method needs.

```seal
macro read_value -> expr { () => (*#self).value }

struct Point { value: i32 }
impl Point { func read(self: *Point) -> i32 { read_value!() } }
```

A receiver the template declares itself is written and used as plain `self`, in
the template's own context: `#self` names the call site's receiver, not that
one. `#` must be followed by an identifier or `self`; anything else is `E2241`.

**Backtick templates** build one name from fixed text and `ident` captures:

```seal
macro accessors -> item {
  ($name:ident, $($field:ident: $ty:ty),*) => {
    impl `$name` {
      $(func `get_$field`(self: *`$name`) -> $ty { (*self).`$field` })*
    }
  }
}

struct Point { x: i32, y: i32 }
accessors!(Point, x: i32, y: i32);
```

Inside backticks, `$name` names an `ident` capture; the fixed text must be legal
identifier text and the result must be a legal non-keyword identifier, otherwise
the definition is `E2209`. A template with no holes is rejected when it spells a
keyword. The produced name is caller-visible, exactly like `#name`.

A generated declaration whose visibility is `public` or `internal` must be
caller-visible: such a declaration with a private template name is `E2242`,
because the visibility would promise readers a name they cannot write. A private
declaration may keep its hygienic name. A caller-visible public name collides
with a source item of the same name in the module (`E2001`), like any other
duplicate.

### 5.5 Generated macros

An item macro may declare a macro. The generated macro belongs to the invoking
module, is callable from the next expansion onward, and its body resolves the
declarations of the unit that declared it — sibling items, sibling imports,
sibling macros — before the world of the template it came from:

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

Resolution rules that follow from that:

- a call inside a generated macro's body that spells the macro's own name is a
  recursive call to it, so a private generated macro can recurse without the
  caller ever naming it;
- two macros the same unit declared are siblings and call each other by spelling;
- a private generated macro is private like any other: a caller that spells it
  gets `E2220`;
- `@cfg` and `@deprecated` on a generated macro behave as on a source one.

The rules of a generated macro cannot capture. Its matcher and template were
compiled by the expansion that wrote them, so a `$name` or `#name` there refers
to that expansion's captures; a name it does not bind is `E2208` at the
declaration instead of silently becoming caller-dependent.

### 5.6 Generated imports

`use`, `use … as …`, and `use …::*` inside a generated unit behave like the
source ones, with one difference: a non-public import binds its names for that
expansion's context only, so callers cannot see them through the call. A public
import is a re-export like any other — it joins the module's API and must name
something the caller can reach (`E2242` when it does not). A generated glob
re-export is `E2107`, and the usual import diagnostics (`E2078`, `E2090`,
`E2094`) apply unchanged.

### 5.7 Choosing where a generated name resolves

A supermacro builds names token by token, so it chooses a context explicitly. The
context operations are the general form of the rules above: the declarative
engine uses a definition site and one fresh mark, while a macro body may keep the
caller's context, take its own, add a fresh introduction scope, join two sets, or
strip its own scopes from a captured one.

Every operation is ordinary library code from `std::supermacro`; the kernel
bounds-checks it and reports at the call, so a macro body does not handle a
`Result` for a forged, stale, or foreign handle. A handle from a finished
invocation is `E2340`, joining two definition-site families is `E2342`, and a
handle the invocation did not create — including an out-of-range scope index —
is `E2328`.

| Operation | Result |
| --- | --- |
| `context_call_site()` | The context of the call's name token: names resolve where the caller wrote. |
| `context_def_site()` | The enclosing definition's context: names resolve beside the macro. |
| `context_fresh()` | The definition site plus one new scope: private to this invocation, even when calls nest. |
| `context_join(left, right)` | The union of two sets from one definition-site family. |
| `context_strip(context)` | The context without the running invocation's own scopes. |
| `token_context(token)` | The context a token carries. |
| `token_with_context(token, context)` | The same text and span under a different context. |
| `context_scope_len` / `context_scope_at` | The scope set, one handle at a time, ascending. |
| `context_site_len` / `context_site_at` | The definition sites the scopes belong to, in scope order. |

The `Ident` helpers package the common cases: `Ident::context` reads a captured
name's context, `ident_with(name, context, span)` builds a name in any context,
and `call_ident`, `def_ident`, and `fresh_ident` are the three shorthands.
`Ident::new` is `call_ident` with the span at the call.

A name in the caller's context sees the caller's binding, which is what a macro
that rewrites a caller-visible name wants:

```seal
@supermacro
func named(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  let name = call_ident("value", 0);
  let expansion: Expansion<Expr> = Expansion::of(TokenStream::of(name.to_token()));
  ok(expansion)
}

public func main() -> i32 {
  let value = 7;
  named!() as i32   // 7
}
```

A name beside the definition, or one from `context_fresh`, resolves in the
macro's own scopes; the caller's `value` is a different set and the name is
undefined there (`E2002`). The same program with `def_ident` or `fresh_ident` in
place of `call_ident` is rejected, and the two generated names never collide
even when the macro runs twice.

A run is reused only when its input matches in full, syntax contexts included.
Two calls that spell the same names but received them from different expansions
run different programs, because a name built by `fresh_ident` belongs to one
invocation alone; comparing the spelling alone would hand the second call a name
only the first may see (`E2002`).

`context_join` makes one name readable by both sides. The invocation's own
context can name what it emitted, and adding a fresh scope does not make it the
caller's:

```seal
@supermacro
func mark(input: Invocation) -> Outcome<Items> {
  let _ = input;
  let quote = quote_text("seed");
  let invocation = token_context(quote.at(0));
  let wider = context_join(invocation, context_fresh());
  let reference = ident_with("generated", wider, 0).to_stream();
  let declaration = quote_text("func generated() -> i32 { 7 } func ");
  let caller = quote_join(
    quote_join(quote_join(declaration, call_ident("run", 0).to_stream()), quote_text("() -> i32 { ")),
    quote_join(reference, quote_text("() }")),
  );
  let expansion: Expansion<Items> = Expansion::of(caller);
  ok(expansion)
}
mark!();
```

The generated `run` is caller-visible because it was built with `call_ident`; the
reference to `generated` uses the wider set, so it sees the private declaration
the invocation emitted. A wider set is not a stronger one by accident: if two
bindings named `x` are each in a joined set but neither set contains the other,
a reference to `x` is `E2341` because it could name either binding, while `x` in
`context_fresh()` names the invocation's own `x` alone. Joining a call-site
context with a definition-site context is `E2342`: one unqualified name would
otherwise reach two modules.

`context_strip` is the reverse operation. Removing the running invocation's
scopes leaves a context that a caller's token resolves in, so a macro can embed
a captured expression without its own temporaries leaking into the lookup. Every
foreign scope survives the strip; only the scopes this invocation introduced go.

The report names the result. `seal expand --json` lists every interned context
in `contexts` (`id`, `scopes`, `def_sites`, `mark`, and all `marks`) and every
record names its own context by `id`, sorted by that id, so two runs over one
source produce the same scope sets in the same order. A `null` `mark` means the
context carries zero or several marks; `marks` always has the full list.

### 5.8 Expansion statistics in `expand.v1`

The document also carries an additive `stats` object. It describes one
program's lowering, not the whole compiler session, so a second program in the
same process starts its counters at zero:

| Field | Meaning |
|-------|---------|
| `executed` | Expansions computed while lowering this program. |
| `hits` | Expansions served from the memo table. |
| `backdated` | Recomputed expansions whose fingerprint did not change. |
| `evicted` | Weighted records evicted under retained-memory pressure. |
| `resident_bytes` | Bytes the memo retains at document time. |
| `chains` | Distinct top-level chains that left a record. |
| `max_depth` | The deepest syntactic nesting of any supermacro call. |
| `max_expansions` | The widest record: invocations accounted for by one chain. |

The query counters are a delta captured before this program lowers;
`resident_bytes` is a level at document time. `chains` counts distinct chain
identities carried by the records, so it survives a cache hit, and the identity
itself is never printed: it is build-local while the count is deterministic.
Only `executed`, `hits`, and `backdated` may differ between a cold and a warm
session; the records, contexts, diagnostics, and fingerprints do not.

## 6. Limits

The limits are language constants: the same source is accepted or rejected
identically in every mode and at every optimization level. Each one is checked
before the work it bounds, so reaching it is a diagnostic, not a partial
expansion.

| Limit                        | Value       | Code    |
| ---------------------------- | ----------- | ------- |
| rules per definition         | 256         | `E2225` |
| tokens per matcher           | 4 096       | `E2225` |
| repetition nesting           | 16          | `E2205` |
| nested expansions per call   | 128         | `E2224` |
| emitted tokens per call      | 1 000 000   | `E2225` |
| matcher steps per call       | 10 000 000  | `E2225` |
| item expansion rounds        | 64          | `E2226` |

The emitted tokens and matcher steps are one budget shared by every nested call
of one top-level expansion, so a macro that calls an expanding macro cannot
multiply the cost. The deepest legal nesting is exercised by the test suite on
a larger than default stack: run it with `RUST_MIN_STACK=8388608`, the same
setting the conformance gate uses. Emission charges each token before it is produced, and
matching charges each step before it is taken.

## 7. How one expansion runs

1. The definition is compiled once: matchers become node lists, captures get
   kinds, templates become typed parts, and every check that does not need a
   call is done — the rule and matcher-token limits, fingerprints, and lints.
2. A call is resolved, and its position is compared with the declared kind.
3. The rules are tried in order; the first complete match binds the captures.
4. The expansion allocates a mark, interns the context, and emits the template
   with the matched values.
5. If the template has a `tt` hole, the emitted tokens are reparsed in the
   output grammar.
6. The emitted tokens are parsed as a fragment, and that fragment is lowered in
   place; the macro stays current, so a call that spells its name is recursion,
   and the expansion is recorded next to the HIR.

Expansion is deterministic: marks come from a counter, rules and captures are
ordered, and no decision depends on hash iteration. Two clean builds of the same
source produce the same tokens, contexts, and diagnostics. The compiler records
each expansion — macro, rule index, call site, parent expansion, mark, and the
captures that supplied it — as metadata next to the HIR; type checking and code
generation only ever see ordinary HIR.

### 7.1 Inspecting an expansion

`seal expand` prints the record of every expansion in a package without
building: the call site, the macro, the rule index, the expansion mark, the
captures with their token text, the printed output, and the parent expansion.
Use it when a call compiles but produces code you did not expect, or when a
generated name is not visible to the caller.

```text
$ seal expand --project .
src/main.sl:12:3: doubled! (rule 0, mark 3)
  printed: func answer ( ) -> i32 { 42 }
```

The command is read-only and needs no artifact. The records are text: the
`--message-format` switch applies to diagnostics, not to this listing. HIR and
code generation only see the lowered result, so this record is the only place
the expansion chain is visible.

### 7.2 When not to use a macro

A macro is the right tool when the caller's tokens must decide the shape of the
result and no ordinary item can express that shape: a variadic list, a
generated set of declarations, a pattern or type built from a caller's
fragments. It is the wrong tool when:

- a generic function expresses the same thing, because a generic is type
  checked once and is read by every tool;
- a constant or trait default body can hold the logic, because both are
  ordinary language items;
- the macro would only rename an item or forward its arguments, which an
  import or a type alias does without a new surface;
- the expansion is invisible from the call site and the caller has to read the
definition to know what happens — prefer an explicit function or a builder;
- the caller only needs an inline value: `vec![…]` and `matches!(…)` are in the
  prelude for that case, and a local function is usually clearer than a new
  expression macro.

A macro that generates public names is part of the package API and follows the
API and compatibility rules; a macro kept private to one module can change
freely.

## 8. Diagnostics and warnings

Definition errors are reported at the definition; call errors at the call. The
`E22xx` range is the macro system's own.

| Code    | Reported when                                                    |
| ------- | ---------------------------------------------------------------- |
| `E2200` | the definition is malformed: no rule, no `-> kind`, no matcher group, a missing `;`, generic parameters, `:kind` on a template hole |
| `E2201` | an output kind or a capture kind is not in the fixed set         |
| `E2202` | a multi-token capture has no boundary                            |
| `E2203` | a repetition is malformed: no operator, a bad separator, `?` with a separator, a multi-node body without one |
| `E2204` | a capture name is bound twice in one rule                        |
| `E2205` | a repetition or capture depth is invalid, or a repetition has no driver |
| `E2206` | a template does not parse in the declared output grammar         |
| `E2207` | a hole sits where its capture kind cannot go                     |
| `E2208` | a template names a capture the rule does not bind                |
| `E2209` | an identifier template cannot produce an identifier              |
| `E2210` | two rules have the same matcher                                  |
| `E2220` | a call names no macro in scope; the note lists the macros in scope |
| `E2221` | the macro's kind does not match the position of the call          |
| `E2222` | no rule accepts the arguments; up to three closest rules are labelled with how far each got and what it expected |
| `E2223` | the tokens spliced from a `tt` capture do not parse where they land |
| `E2224` | expansion nesting exceeds 128                                    |
| `E2225` | expansion exceeds a budget: rules, matcher tokens, emitted tokens, or matcher steps |
| `E2226` | expansion does not terminate: a repeated (macro, arguments) pair, or the round limit |
| `E2228` | two drivers of one template repetition have different lengths     |
| `E2240` | reserved: a body path cannot see a definition-site item; name resolution reports `E2002` today |
| `E2241` | `#` is not followed by an identifier or `self`                   |
| `E2242` | a `public`/`internal` generated name is not caller-visible       |
| `E2243` | an item macro tried to generate a `module`                       |

Codes outside that range that a macro author also meets:

| Code    | Reported when                                                    |
| ------- | ---------------------------------------------------------------- |
| `E1018` | `$` outside a macro rule (`$name:kind` is matcher syntax only)   |
| `E1019` | `#` outside a macro template                                     |
| `E1020` | a backtick identifier template outside a macro template          |
| `E1006` | `!` not followed by a delimiter                                  |
| `E2079` | a modifier or attribute a definition or a call cannot carry      |
| `E2120` | `bench`, `@test`, or `@bench` on a macro definition               |

Warnings:

| Lint                     | Meaning                                                          |
| ------------------------ | ---------------------------------------------------------------- |
| `unused_macro_capture`   | a capture is never used in the template; `$_` is exempt          |
| `unreachable_macro_rule` | the catch-all `$( $t:tt )*` in an earlier rule accepts everything |

## 9. The standard-library macros

The preludes of the standard library export two macros, so a package needs no
import for them:

```seal
func main() -> i32 {
  let values: Vec<i32> = vec![1, 2, 3];
  let empty: Vec<i32> = vec![];
  let found = matches!(values[0], 1 | 2);
  if found { values.len() as i32 + empty.len() as i32 } else { 0 }
}
```

`vec!` is defined in `std::vec` beside `Vec`, accepts an empty list, one value, a
list with a trailing comma, and nested `vec!` calls, and evaluates each value
once in source order. Its element type comes from the first value, so
`vec![]` needs an annotation from the place it is used. `matches!` is defined in
`core::matches` and exported by both the std and core preludes; it accepts an
expression, a pattern, and an optional `if` guard, evaluates the expression
once, and returns `true` when the pattern matches and the guard succeeds. The
pattern binds nothing in the caller's scope.

Both expand exactly as if the rule were written at the call site, with the
hygiene rules of §5: the `vector` binding inside `vec!` is private to each
expansion, so a caller's own `vector` is unaffected. Neither macro has a
run-time representation of its own.

The library also ships seven *supermacros* — `panic!`, `unreachable!`, `todo!`,
`assert!`, `assert_eq!`, `assert_ne!`, and `debug_assert!` — which build their
expansion from a definition compiled like any other function. They are in
`std::panic`, exported by the std prelude, and available in every build;
[`stdlib/panic.md`](stdlib/panic.md) documents their messages and the location a
report names. A supermacro reads the call as tokens, so the assertion macros can
repeat the condition text and format the operands, which a rule cannot do.

## 10. Complete example

A macro that declares a record type from a field list, plus the constructor and
one getter per field:

```seal
macro record -> item {
  ($name:ident { $($field:ident: $ty:ty),* $(,)? }) => {
    struct `$name` {
      $(`$field`: $ty,)*
    }

    func `new_$name`($(`$field`: $ty),*) -> `$name` {
      `$name` { $(`$field`: $field,)* }
    }

    impl `$name` {
      $(func `get_$field`(self: *`$name`) -> $ty { (*self).`$field` })*
    }
  }
}

record!(Point { x: i32, y: i32 });

func main() -> i32 {
  let point = new_Point(1, 2);
  point.get_x() + point.get_y()
}
```

What the example uses:

- a matcher with a literal group shape, a repetition with `,` as separator, and
  the optional trailing comma written as `$(,)?`;
- a template that repeats over the fields to write one field declaration, one
  constructor parameter, one struct-literal field, and one getter per field;
- backtick templates for every name the caller must be able to write —
  `Point`, `x`, `new_Point`, `get_x` — including the parameter names, because a
  bare `$field` before a `:` would read as a capture kind; the receiver is a
  plain `self` the template declares, and its fields are reached through the
  pointer the same way a handwritten method does;
- `expr` splices are unnecessary here because every hole is an identifier or a
  type; a hole of kind `expr` would have been parenthesized automatically.

Because the generated declarations belong to the invoking module, `main` can use
them in any order, and because the names are caller-visible they can be written
by the surrounding code. Swapping a backtick template for a plain name would
keep the example compiling only inside the expansion: `public` would be `E2242`,
and `main` would be `E2002`.

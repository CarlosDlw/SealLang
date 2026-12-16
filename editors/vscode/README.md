# Seal for Visual Studio Code

Declarative language support for the Seal programming language (`.sl`).

This extension provides:

- Language server integration: diagnostics, document symbols, hover,
  completion, go-to-definition, go-to-declaration, go-to-type-definition,
  semantic highlighting, and inlay hints.
- TextMate syntax highlighting for the complete lexical and syntactic surface:
  modules and imports, visibility and configuration modifiers, functions,
  structs, enums, traits, implementations, type aliases, constants, statics,
  tests and benchmarks, closures, patterns, raw pointers, views, FFI, and
  exported C functions.
- Language configuration for comments, brackets, auto-closing pairs,
  indentation, and `onEnterRules`.
- Snippets for common declarations and FFI forms.
- File and language icons.

## Language server

The extension starts `seal-lsp --stdio` for `.sl` files. The server publishes
syntax, header, HIR, and type-checking diagnostics for open documents and for
every project file during the initial sweep. A diagnostic carries its related
labels, notes, helps, tags, and quick fixes when the compiler provides them.
The server answers document symbols, hover, definition, declaration, type
definition, code actions, completion, semantic tokens, and both push and pull
diagnostic reports. Rename is not implemented yet.

Hover is built from a structured model in the IDE and rendered by the server.
It shows the declaration signature and docs, the source file and defined-in
module, visibility, attributes, `cfg`, deprecation, and the package origin.
Headlines and owners are fully qualified with their module and trait or impl
owner. Modules list their declared public items with a `+N more` cap; imports
show the source, alias, target docs, and whether they resolved; fields,
variants, trait methods, and associated types have their own signatures.
Traits separate required and default methods, list supertraits and associated
types, and an implementation block shows its trait, self type, methods, and
associated-type definitions. A successfully evaluated `const` or immutable
`static` shows its compiler value, while a `static mut` shows only its
source initializer; failed evaluation shows no value. Concrete types and
generic instantiations show their size and alignment. Method call hovers
classify inherent, trait-implementation, default, bound, dynamic, and
intrinsic dispatch. Keywords, primitives, `true`/`false`, and operators have
static language documentation.
Declarative macros show their category, output position, rule count, matcher
summary, and every rule with a `+N more` cap. A macro call shows the exact rule
that matched; a call produced by another expansion also shows its chain and the
original call range. Dependency and standard-library symbols use the same
declaration, member, module, import, docs, and origin path as workspace code;
module imports include the capped public-item list.

Hover actions appear only when the client supports command links. The bundled
client registers `seal.showLocation` and enables hover actions in its
initialization options, so declarations offer **Go to definition** and types
also offer **Go to type definition**. Clients without that support receive no
action section and no dead links. References, implementations, and
documentation actions are not rendered because those features do not exist yet.

Hovering a name inside code a macro generated names the expansion document and
the call and template positions it came from, so the reader can change the
macro or the call instead of editing text no file contains. A diagnostic
reported inside a generated document moves to the call that produced it and
keeps a note with its line and column in the document.

The server negotiates `textDocument.hover.contentFormat`, falls back to
plaintext when Markdown is not offered, removes inline HTML, drops unsafe
Markdown links, and caps the result at 100 KiB with a closed fence. Documentation
cannot supply `command:` links; only the server-generated action section can.
Hover runs under its own 100 ms deadline and reports request, duration,
truncation, format, rendered-action, cache-hit, deadline, and semantic-cache
counters in `seal/status`.

### Completion

The server answers `textDocument/completion` in every position the language
has: expressions and statements, types, patterns, member access, module and
associated paths, `use` paths and groups, attributes, macro names, struct and
variant literal fields, parameter lists, aggregate bodies, and item prefixes.
Expression positions offer locals, parameters, captures, imports, the current
module, the prelude, generic parameters, `Self`, enum variants, builtins,
keywords, and structural snippets. A type position offers types, primitives,
generic parameters, and `Self`. Strings, chars, comments, and `use ... as`
aliases are suppressed instead of guessing.

After `.` the server lists the receiver's fields, tuple fields, inherent and
trait methods, trait defaults, intrinsic methods for every scalar family,
arrays, slices, `str`, and raw pointers, plus `dyn Trait` and bounded type
parameters; generic arguments are substituted into member details and the
`Deref` chain is followed. After `::` on a type it lists associated functions
and types, on an enum the variants and associated functions, and on a module
the child modules and exported names, including re-exports and dependency
aliases. A lone `:` after a visible type completes the missing `::`.

Ranking is locality first: locals and parameters, members, associated items,
imports, module declarations, prelude names, builtins, variants, keywords,
snippets, then auto-import candidates, with a prefix match ahead of a
case-insensitive prefix and a word-boundary subsequence. The server owns
`sortText`, filters by `filterText`, keeps visually distinct duplicates,
replaces the whole identifier under the caret, and caps the response at 500
items by default. The cap marks the answer incomplete instead of silently
truncating it.

Items carry their signature and owner in `detail`/`labelDetails`, mark
deprecated declarations, and resolve documentation through
`completionItem/resolve`. Clients without resolve support get docs embedded for
the current file; clients without Markdown get plaintext. Auto-import adds one
`use <shortest path>::<name>;` edit after the last import or module
declaration, keeps LF and CRLF, and omits the edit when the name is already
bound. Broken input still completes from the tokens and the recovered tree,
and an expired 150 ms deadline returns the partial list marked incomplete.

Snippets are offered only when the client advertises snippet support; otherwise
the same items insert plain text. `seal.completion.enable` is the master switch,
`seal.completion.autoImport` reserves the auto-import edit for names declared in
another module, `seal.completion.snippets` controls structural snippets, and
`seal.completion.maxItems` bounds one response between 50 and 2000 items. The
server advertises `.`, `:`, and `@` as trigger characters. The status payload
reports completion requests, the last item count and duration, resolved docs,
cache hits and bytes, incomplete answers, auto-imports, deadline expirations,
and the effective settings.

### Signature help

The server answers `textDocument/signatureHelp` while the caret is inside a
call's argument list. The open call is found by scanning tokens, so an unclosed
call, a half-typed argument, or a broken statement before it still answers. The
callee resolves through the semantic body facts first (the instantiated
receiver and the selected trait implementation), then through the module scope,
imports, the prelude, and dependency aliases.

Labels are the call-site form: the receiver is omitted, the parameters keep
their written names, and the active parameter follows the caret's top-level
comma. A bodyless declaration still shows the names written in its declaration.
Documentation comes from the declaration's doc comment and is capped at 64 KiB;
clients that do not offer Markdown get plaintext. Parameter labels are sent as
UTF-16 offsets when the client advertises `labelOffsetSupport`, and as plain
text otherwise; per-signature `activeParameter` is only sent when the client
advertises `activeParameterSupport`.

The server advertises `(` and `,` as trigger characters and `,` as a retrigger
character, and runs the request under a 300 ms deadline; the first request of a
session pays for the semantic facts and answers in about 190 ms in a debug
build, and a request past the deadline answers `null` instead of an error.
`seal.signatureHelp.enable` is the master switch. The status payload reports
requests, the last signature count and duration, deadline expiration, and
whether the client negotiated offsets and Markdown.

### Disk changes and project reloads

The extension watches `**/*.sl` and `**/seal.toml` in every workspace folder and
forwards the events to the server. A new or deleted source and a manifest change
reload project discovery once per batch; an edit to a saved file refreshes its
diagnostics without reopening it. An open document always keeps its unsaved
text, and deleting an open file from disk leaves the buffer analyzable.

Run **Seal: Reload Project** to force discovery when a watcher misses an event,
for example after a generator writes files while the editor is paused. It sends
`seal/reloadProject`, reports the package and file counts, and refreshes
diagnostics. Other clients can send `workspace/didChangeWatchedFiles` or the
same custom request themselves; no server-side watcher registration is needed.

Diagnostics are configurable:

- `seal.diagnostics.enable` turns publishing on or off.
- `seal.diagnostics.initialSweep` diagnoses every project file on startup; when
  disabled, only open documents are diagnosed.
- `seal.diagnostics.maxPerFile` caps the list published for one file.

### Semantic highlighting

The server classifies every token it can prove: keywords and contextual
modifiers (`public`, `internal`, `test`, `cfg`, `deprecated`), declarations and
their kinds, generic parameters, parameters, fields, variants, imports and their
aliases, types, attributes, literals, operators, and comments including doc
comments. A name imported from another file is colored by its resolved target,
and a name from the standard library carries the `defaultLibrary` modifier.

The grammar still supplies the base color. A name the resolver cannot bind stays
unclassified, so an unsaved or broken file never receives a wrong color. Inside
bodies the server resolves parameters and `let`, loop, `if let`, match, and
closure bindings lexically, including shadowing; it colors `.field` as a
property, `.method()` as a method, and `Enum::Variant` as an enum member. A
member whose receiver type is needed is not guessed: it stays with the grammar
until type inference lands. After the first full answer the server advertises
and serves deltas: an edit usually arrives as one small token-array replacement,
and a change too large for a useful diff falls back to a full array. The server
answers from its own copy of the last array, so it never edits against a state
the client did not receive.

### Inlay hints

The server shows four categories of inlay hints in `.sl` files:

- inferred types for bindings and closure parameters;
- parameter names at calls and method calls;
- inferred generic arguments at calls;
- inferred non-unit return types where the source omitted `-> T`.

Hints are read-only and are filtered by the requested editor range. The server
only advertises `textDocument/inlayHint` when the client supports it, and every
category is enabled by default. A file outside the project, an empty file, or a
range with no eligible subject answers an empty list without inventing facts.

Parameter names are deliberately filtered: a bare argument already named like
the parameter, a one-character name, or a name contained in the function name
is not labeled. Return hints appear only when the source omitted `-> T` and the
result is not unit; an explicit annotation is never repeated. A label too wide
for the editor's default hint width is skipped, never truncated.

Hints are cached per revision and are not cleared just because an analysis is
still running. When a file is incomplete or the analysis misses its budget, the
server answers `ContentModified` and asks the client to refresh, so the current
decorations stay until a complete answer replaces them. The same refresh runs
after a settings change or a project reload, and the settings apply without
restarting the server.

`seal.inlayHints.enable` is the master switch. The category settings are
`seal.inlayHints.typeHints`, `seal.inlayHints.parameterHints`,
`seal.inlayHints.genericHints`, and `seal.inlayHints.returnTypeHints`; each
defaults to `true`. VS Code's native `editor.inlayHints.enabled` remains the
presentation master, so disabling it in the editor also hides the Seal hints.

### Folding and smart selection

The server folds multi-line items and blocks, runs of consecutive imports,
consecutive comment blocks, and multi-line string literals. One-line regions are
omitted, and every range is line based, so CRLF files fold on the same lines as
LF files.

Selection grows from the identifier under the cursor through the enclosing
expression, statement, block, and declaration. Inside a comment or a multi-line
literal the first step is the comment or literal token; whitespace starts at the
enclosing block, and a chain always ends at a top-level item. A broken file still
returns the ranges the parser recovered.

### Macro expansions

Every call a macro expands gets a **Show expansion** code lens at the call
site. The lens carries the address of the document the call produced, and the
command opens that address as a read-only `seal-expansion:` document with Seal
highlighting, so generated code can be read without being written to disk. The
address names the call, never the generated text:
`seal-expansion:/<path>?at=<offset>:<index>`, with one step per nested call.

When the editor opens the document, the extension's content provider asks
`seal/expansionDocument` for its text, and the server answers the text of the
revision it currently holds together with the displayed name. An address that
this revision never handed out, or one an edit invalidated, answers `null`: the
expansion is said to be no longer there instead of showing text the file no
longer has.

Hover, completion, signature help and diagnostics answer inside the generated
document as they do in a real file, because the server resolves the address
the same way for every request. Navigation stays in real files: **Go to
definition** on a name a macro generated lands on the template line or the
caller token that produced it, which is the line to edit.

### On-save checks

Borrow checking and code generation are opt-in because they run the real
compiler as a separate process. `seal.check.onSave` selects the mode:

- `off` (default) keeps editor diagnostics only.
- `analysis` runs `seal check`, reporting borrow-checker and monomorphization
diagnostics without writing an artifact.
- `codegen` adds `--check-codegen`: the compiler emits LLVM code into a
temporary object, reports code generation errors, and removes the object.
Nothing is linked and no project artifact is written.

The checker reuses the project's macro expansion cache in
`seal/cache/expand/`, so a macro expanded by a build or a previous check is
replayed instead of run again.

The other settings are `seal.check.path` (the `seal` executable; empty resolves
`SEAL`, the server sibling, the checkout target trees, then `PATH`),
`seal.check.timeoutSeconds` (1-300, default 30), and `seal.check.offline`
(resolve dependencies from the lockfile only). Checks start on save and stop on
the next edit, a configuration change, shutdown, or `exit`; a superseded child
is killed and its output discarded.

The checker reads saved disk text. The saved file is current, but other files
in the package that have unsaved editor changes are seen as their last-saved
text. Saving again replaces the check result, and a file that disappears from
the compiler output loses its check diagnostics while editor diagnostics
remain. A client that pulls diagnostics is asked to pull again as soon as a run
finishes, so the result replaces the editor list immediately instead of waiting
for the next focus or settings change.

### Status bar

The **Seal** item in the status bar reports the on-save checker: `Seal: check
off` when it is disabled, a spinner with the mode while `seal check` runs after
a save, and the mode, diagnostic count, and duration when the run finishes. A
run that fails or times out shows a warning with the reason in the tooltip.
Clicking the item runs **Seal: Show Server Status**. The printed payload also
reports semantic-token, folding, selection, and watched-file counters, so a slow
editor session can be separated from a protocol or reload problem.

The server binary is resolved in this order:

1. the `seal.server.path` setting;
2. the `SEAL_LSP` environment variable;
3. `target/debug/seal-lsp` or `target/release/seal-lsp` in this checkout;
4. `seal-lsp` on `PATH`.

Build a development server from the repository root with:

```console
cargo build --bin seal-lsp
```

Then run **Seal: Restart Language Server** after rebuilding, and **Seal: Show
Server Status** to print `seal/status` into the *Seal Language Server* output
channel. Set `seal.trace.server` to `messages` or `verbose` to log the protocol
traffic in the *Seal Language Server Trace* channel.

## Installation

### From a VSIX

Build the package, then install it from the command line or through
**Extensions: Install from VSIX...** in VS Code:

```console
npm install
npm run package
code --install-extension seal-language-0.1.0.vsix
```

### From source

Install the dependencies, build the client, and press `F5`:

```console
npm install
npm run compile
code .   # then F5, or Run > Start Debugging
```

`F5` launches an Extension Development Host with the bundle rebuilt first. Open
a Seal project folder in that window; the extension finds the development
server in the checkout even when the workspace is elsewhere. `npm run watch`
rebuilds the bundle on save, but VS Code reloads the extension only after
**Developer: Reload Window**.

## Syntax coverage

The grammar follows the token and parser surface in `crates/lexer` and
`crates/parser`, not a subset of examples. It distinguishes:

| Construct | Scope family |
|-----------|--------------|
| Module and import paths | `entity.name.namespace.seal` |
| Declarations | `keyword.declaration.*.seal` |
| Functions and methods | `entity.name.function.*.seal` |
| Types and enum variants | `entity.name.type.*.seal` |
| Primitive and C scalar types | `storage.type.primitive.seal` |
| Built-in traits | `support.type.builtin.trait.seal` |
| `?Sized` relaxation | `storage.modifier.maybe-sized.seal` |
| Raw pointers and borrows | `keyword.operator.pointer.seal`, `keyword.operator.borrow.seal` |
| Strings, characters, and numbers | `string.*.seal`, `constant.numeric.*.seal` |
| Documentation comments | `comment.line.documentation.seal` |

Contextual words such as `module`, `use`, `extern`, `raw`, and `deprecated`
are highlighted only where they form the corresponding construct. They remain
ordinary identifiers elsewhere.

## Snippets

Type a prefix and press Tab. Snippets cover `func`, `struct`, `enum`, `trait`,
`impl`, `type`, `const`, `static`, `match`, `if`, `while`, `for`, `unsafe`,
`cfg`, `deprecated`, `extern`, `export`, `link`, the `@test` declaration
attribute, and `bench`.

## Development

Install dependencies and run the snapshot grammar tests:

```console
npm install
npm run check   # type-check the client
npm test        # grammar snapshots
```

`npm run compile` bundles `src/extension.ts` and `vscode-languageclient` into
`dist/extension.js` with esbuild. The bundle is ignored by Git and rebuilt by
`vscode:prepublish` before packaging.

The tests compare the token stream produced by `vscode-textmate` against
`test/*.snap`. After an intentional grammar change, regenerate the snapshots:

```console
npx vscode-tmgrammar-snap 'test/*.sl' --config package.json --updateSnapshot
```

Review the snapshot diff before committing; it is the exact set of scopes the
grammar produces.

## Packaging

```console
npm run package
```

`vsce` writes `seal-language-0.1.0.vsix`. The file is ignored by Git and can be
installed locally or published to a registry.

## Layout

```text
.
├── dist/                      Bundled extension (generated)
├── esbuild.js                 Bundle script
├── icons/                     Language and file icons
├── language-configuration.json
├── package.json
├── snippets/seal.json
├── src/extension.ts           Language-client entry point
├── syntaxes/seal.tmLanguage.json
├── test/                      Snapshot grammar tests
└── tsconfig.json              Type-check configuration
```

## License

Part of the Seal project. See the repository for licensing information.

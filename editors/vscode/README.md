# Seal for Visual Studio Code

Declarative language support for the Seal programming language (`.sl`).

This extension provides:

- Language server integration: diagnostics, document symbols, hover,
  go-to-definition, go-to-declaration, and go-to-type-definition.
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
syntax and header diagnostics (module graph, duplicate names, imports, and
re-exports) for every project file, including files that are not open, and
answers document symbols, hover, definition, declaration, and type definition
for names the header phase binds: declarations, imports, and module
declarations. Body diagnostics, name resolution inside bodies, completion,
rename, and type checking are not implemented yet.

Diagnostics are configurable:

- `seal.diagnostics.enable` turns publishing on or off.
- `seal.diagnostics.initialSweep` diagnoses every project file on startup; when
  disabled, only open documents are diagnosed.
- `seal.diagnostics.maxPerFile` caps the list published for one file.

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

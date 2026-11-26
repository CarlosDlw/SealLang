# Seal for Visual Studio Code

Declarative language support for the Seal programming language (`.sl`).

This extension provides:

- TextMate syntax highlighting for the complete lexical and syntactic surface:
  modules and imports, visibility and configuration modifiers, functions,
  structs, enums, traits, implementations, type aliases, constants, statics,
  tests and benchmarks, closures, patterns, raw pointers, views, FFI, and
  exported C functions.
- Language configuration for comments, brackets, auto-closing pairs,
  indentation, and `onEnterRules`.
- Snippets for common declarations and FFI forms.
- File and language icons.

It does not start a language server. There is no semantic completion, hover,
diagnostics, go-to-definition, or rename support.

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

Open this directory in VS Code and press `F5` to launch an Extension
Development Host. The development window recognizes `.sl` files immediately.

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
npm test
```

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
├── icons/                     Language and file icons
├── language-configuration.json
├── package.json
├── snippets/seal.json
├── syntaxes/seal.tmLanguage.json
└── test/                      Snapshot grammar tests
```

## License

Part of the Seal project. See the repository for licensing information.

//! The `vec!` and `matches!` macros of the standard library.
//!
//! Each case compiles a real program through `sealc`, so the macro, the prelude
//! export, and the expansion are exercised together. The digest and
//! documentation checks read the shipped files, not a copy.

mod support;

use std::process::Command;

use support::{SourceFile, reject};

/// Compiles a program with `arguments` and requires success.
fn compiles(name: &str, source: &str, arguments: &[&str]) {
    let file = SourceFile::new(name, source);
    let output = file.check_with(arguments);
    assert!(
        output.status.success(),
        "{name}: the driver rejected a valid program:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

mod stdlib {
    use super::*;

    #[test]
    fn vec_empty() {
        compiles(
            "vec-empty",
            "func main() -> i32 {\n  let values: Vec<i32> = vec![];\n  values.len() as i32\n}\n",
            &[],
        );
    }

    #[test]
    fn vec_one() {
        compiles(
            "vec-one",
            "func main() -> i32 {\n  let values = vec![7];\n  values[0]\n}\n",
            &[],
        );
    }

    #[test]
    fn vec_many() {
        compiles(
            "vec-many",
            "func main() -> i32 {\n  let values = vec![1, 2, 3];\n  values[0] + values[1] + values[2]\n}\n",
            &[],
        );
    }

    #[test]
    fn vec_trailing_comma() {
        compiles(
            "vec-trailing-comma",
            "func main() -> i32 {\n  let values = vec![1, 2, 3,];\n  values.len() as i32\n}\n",
            &[],
        );
    }

    #[test]
    fn vec_nested() {
        compiles(
            "vec-nested",
            "func main() -> i32 {\n  let values = vec![vec![1], vec![2, 3]];\n  values[1][1]\n}\n",
            &[],
        );
    }

    #[test]
    fn vec_in_a_function_argument() {
        compiles(
            "vec-argument",
            "func total(values: Vec<i32>) -> i32 { values[0] + values[1] }\n\nfunc main() -> i32 { total(vec![20, 22]) }\n",
            &[],
        );
    }

    #[test]
    fn vec_in_a_return() {
        compiles(
            "vec-return",
            "func values() -> Vec<i32> { vec![1, 2] }\n\nfunc main() -> i32 {\n  let values = values();\n  values[1]\n}\n",
            &[],
        );
    }

    #[test]
    fn vec_in_a_match_arm() {
        compiles(
            "vec-match-arm",
            "func main() -> i32 {\n  let values = match 1 {\n    1 => vec![4, 2],\n    _ => vec![0],\n  };\n  values[0]\n}\n",
            &[],
        );
    }

    #[test]
    fn vec_type_infers() {
        compiles(
            "vec-infer",
            "func main() -> i32 {\n  let values = vec![1, 2];\n  values[0] + 1\n}\n",
            &[],
        );
    }

    #[test]
    fn vec_empty_type_is_annotated() {
        let output = reject(
            "vec-empty-untyped",
            "func main() -> i32 {\n  let values = vec![];\n  0\n}\n",
            "E3038",
            "cannot infer type parameter",
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("vec-empty-untyped") && !stderr.contains("<stdlib>"),
            "the inference error must be reported at the call site: {stderr}"
        );
        assert!(
            stderr.contains("the inference failure happens inside the macro expansion"),
            "the expansion must be named: {stderr}"
        );
    }

    #[test]
    fn vec_is_hygienic_inside_a_shadowed_vec() {
        compiles(
            "vec-hygiene",
            "func main() -> i32 {\n  let vector = 40;\n  let values = vec![1, 2];\n  vector + values.len() as i32\n}\n",
            &[],
        );
    }

    #[test]
    fn vec_uses_the_core_prelude() {
        // The caller imports only the macro. `Vec` and `push` are resolved in
        // `std::vec`, beside the definition, not in the caller's prelude.
        compiles(
            "vec-def-site",
            "use std::vec::vec;\n\nfunc main() -> i32 {\n  let values = vec![1, 2];\n  values.len() as i32\n}\n",
            &["--no-prelude"],
        );
    }

    #[test]
    fn matches_true() {
        compiles(
            "matches-true",
            "func main() -> i32 {\n  if matches!(1, 1) { 0 } else { 1 }\n}\n",
            &[],
        );
    }

    #[test]
    fn matches_false() {
        compiles(
            "matches-false",
            "func main() -> i32 {\n  if matches!(1, 1 | 3) { 1 } else { 0 }\n}\n",
            &[],
        );
    }

    #[test]
    fn matches_with_guard() {
        compiles(
            "matches-guard",
            "func main() -> i32 {\n  if matches!(3, value if value > 2) { 0 } else { 1 }\n}\n",
            &[],
        );
    }

    #[test]
    fn matches_nested_pattern() {
        compiles(
            "matches-nested",
            "func main() -> i32 {\n  if matches!(Some(2), Some(inner) if inner == 2) { 0 } else { 1 }\n}\n",
            &[],
        );
    }

    #[test]
    fn matches_or_pattern() {
        compiles(
            "matches-or",
            "func main() -> i32 {\n  if matches!(1, 1 | 2 | 3) { 0 } else { 1 }\n}\n",
            &[],
        );
    }

    #[test]
    fn matches_binds_nothing() {
        compiles(
            "matches-no-binding",
            "func main() -> i32 {\n  let inner = 1;\n  let found = matches!(Some(2), Some(inner));\n  if found { inner } else { 0 }\n}\n",
            &[],
        );
    }

    #[test]
    fn matches_in_a_const() {
        compiles(
            "matches-const",
            "const FOUND: bool = matches!(1, 1);\n\nfunc main() -> i32 {\n  if FOUND { 0 } else { 1 }\n}\n",
            &[],
        );
    }

    #[test]
    fn matches_in_a_trait_default() {
        compiles(
            "matches-trait-default",
            "trait Checked {\n  func checked(self: *Self) -> bool { matches!(2, 1 | 2) }\n}\n\nstruct Point { x: i32 }\n\nimpl Checked for Point {}\n\nfunc main() -> i32 {\n  let point = Point { x: 0 };\n  if point.checked() { 0 } else { 1 }\n}\n",
            &[],
        );
    }

    #[test]
    fn matches_does_not_double_evaluate() {
        let file = SourceFile::new(
            "matches-once",
            "func value() -> i32 { 1 }\n\nfunc main() -> i32 {\n  if matches!(value(), 1) { 0 } else { 1 }\n}\n",
        );
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("expand")
            .arg(file.path())
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let printed = stdout
            .lines()
            .find(|line| line.trim_start().starts_with("printed:"))
            .expect("the expansion prints its output");
        assert_eq!(
            printed.matches("value ( )").count(),
            1,
            "the expansion prints the subject once: {printed}"
        );
    }

    #[test]
    fn a_macro_is_exported_by_the_std_prelude() {
        compiles(
            "prelude-std",
            "func main() -> i32 {\n  let values = vec![1, 2];\n  if matches!(values.len(), 2) { 0 } else { 1 }\n}\n",
            &[],
        );
    }

    #[test]
    fn a_macro_is_exported_by_the_core_prelude() {
        compiles(
            "prelude-core",
            "func main() -> i32 {\n  if matches!(1, 1) { 0 } else { 1 }\n}\n",
            &["--core-only"],
        );
    }

    #[test]
    fn a_no_std_program_can_import_core_macros() {
        compiles(
            "core-explicit",
            "use core::matches::matches;\n\nfunc main() -> i32 {\n  if matches!(1, 1) { 0 } else { 1 }\n}\n",
            &["--core-only", "--no-prelude"],
        );
    }

    #[test]
    fn a_no_prelude_program_imports_explicitly() {
        compiles(
            "explicit-imports",
            "use std::vec::vec;\nuse core::matches::matches;\n\nfunc main() -> i32 {\n  let values = vec![1];\n  if matches!(values.len(), 1) { 0 } else { 1 }\n}\n",
            &["--no-prelude"],
        );
    }

    #[test]
    fn the_prelude_macro_order_is_stable() {
        let prelude = include_str!("../../../stdlib/std/src/prelude.sl");
        let vec = prelude
            .find("public use vec::vec;")
            .expect("the std prelude exports vec");
        let matches = prelude
            .find("public use core::matches::matches;")
            .expect("the std prelude exports matches");
        assert!(vec < matches, "the prelude keeps its export order");
        let core = include_str!("../../../stdlib/core/src/prelude.sl");
        assert!(core.contains("public use matches::matches;"));
    }

    #[test]
    fn a_public_macro_is_in_the_stdlib_api() {
        let std = include_str!("../../../stdlib/std/src/vec.sl");
        assert!(std.contains("public macro vec -> expr"));
        let core = include_str!("../../../stdlib/core/src/matches.sl");
        assert!(core.contains("public macro matches -> expr"));
        let manifest = include_str!("../../../stdlib/core/seal.toml");
        assert!(
            manifest.contains("\"matches\""),
            "the core package exposes the module"
        );
    }

    #[test]
    fn the_stdlib_digest_changes_once() {
        let descriptor = include_str!("../../../stdlib/stdlib.toml");
        let digest = descriptor
            .lines()
            .find_map(|line| line.strip_prefix("digest = \""))
            .and_then(|line| line.strip_suffix('"'))
            .expect("the descriptor names a digest");
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(
            digest, "0105c6347c06e4a364eaedbcd4ff032be79872eef423e44bacc6fe898d8853f0",
            "the prelude macros changed the digest from the pre-macro value"
        );
    }

    #[test]
    fn the_stdlib_docs_match_the_macro_pages() {
        let guidelines = include_str!("../../../docs/language/macros.md");
        assert!(guidelines.contains("`vec!`"));
        assert!(guidelines.contains("`matches!`"));
        let vec = include_str!("../../../docs/language/stdlib/vec.md");
        assert!(vec.contains("vec![a, b, c,]"));
        let prelude = include_str!("../../../docs/language/prelude.md");
        assert!(prelude.contains("`matches!`"));
        let panic = include_str!("../../../docs/language/stdlib/panic.md");
        for macro_name in [
            "`panic!`",
            "`unreachable!`",
            "`todo!`",
            "`assert!`",
            "`assert_eq!`",
            "`assert_ne!`",
            "`debug_assert!`",
        ] {
            assert!(
                panic.contains(macro_name),
                "panic.md does not document {macro_name}"
            );
        }
        assert!(guidelines.contains("stdlib/panic.md"));
        let readme = include_str!("../../../docs/language/stdlib/README.md");
        assert!(readme.contains("[`panic.md`](panic.md)"));
        assert!(readme.contains("`assert_eq!`"));
        assert!(readme.contains("`debug_assert!`"));
    }

    #[test]
    fn the_stdlib_readme_lists_the_macros() {
        let readme = include_str!("../../../docs/language/stdlib/README.md");
        assert!(readme.contains("`vec![…]`"));
        assert!(readme.contains("`matches!(value, pattern)`"));
        assert!(readme.contains("../../language/prelude.md"));
    }
}

mod supermacro {
    use std::process::Command;

    use super::{SourceFile, reject};

    /// Builds `source` and returns the exit status of the program it produces.
    fn runs(name: &str, source: &str) -> i32 {
        let file = SourceFile::new(name, source);
        let binary = file.path().with_extension("bin");
        let build = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("build")
            .arg(file.path())
            .arg("-o")
            .arg(&binary)
            .output()
            .expect("the compiler runs");
        assert!(
            build.status.success(),
            "{name}: the program did not build:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(&binary)
            .output()
            .expect("the built program runs");
        let _ = std::fs::remove_file(&binary);
        run.status
            .code()
            .unwrap_or_else(|| panic!("{name}: the program exited by signal: {run:?}"))
    }

    #[test]
    fn a_macro_body_runs_the_standard_library_helpers() {
        // The definition's unit compiles `wrap`, `ok`, and `Expansion::of` with
        // the body, so a macro body is ordinary code over the library surface.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, TokenStream};

public func wrap(stream: TokenStream) -> Expansion<Expr> {
    Expansion::of(stream)
}

@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
    ok(wrap(input.tokens()))
}

func main() -> i32 {
    pass!(20 + 22) as i32
}
";
        assert_eq!(runs("supermacro-stdlib-helpers", source), 42);
    }

    #[test]
    fn a_decl_from_tokens_is_infallible() {
        // An expression is not a declaration, so the lossy entry point yields
        // an unknown declaration instead of failing the expansion.
        let source = "\
use std::supermacro::{Decl, Expansion, Expr, Invocation, Outcome};

@supermacro
func classify(input: Invocation) -> Outcome<Expr> {
  let decl = Decl::from_tokens(quote_text(\"1 + 2\"));
  if decl.is_known() {
    Outcome::Ok(Expansion::of(quote_text(\"0\")))
  } else {
    Outcome::Ok(Expansion::of(quote_text(\"42\")))
  }
}

func main() -> i32 {
  classify!(1) as i32
}
";
        assert_eq!(runs("supermacro-decl-unknown", source), 42);
    }

    #[test]
    fn a_decl_round_trips_through_tokens() {
        // `struct S { x: i32 }` is seven tokens; the view's tokens carry the
        // same stream the declaration was parsed from.
        let source = "\
use std::supermacro::{Decl, Expansion, Expr, Invocation, Outcome};

@supermacro
func round_trip(input: Invocation) -> Outcome<Expr> {
  let decl = Decl::from_tokens(quote_text(\"struct S { x: i32 }\"));
  let tokens = decl.to_tokens();
  if token_len(tokens.handle()) == 7 {
    Outcome::Ok(Expansion::of(quote_text(\"42\")))
  } else {
    Outcome::Ok(Expansion::of(quote_text(\"0\")))
  }
}

func main() -> i32 {
  round_trip!(1) as i32
}
";
        assert_eq!(runs("supermacro-decl-round-trip", source), 42);
    }

    #[test]
    fn a_decl_parse_of_two_items_is_unknown() {
        // The lossy entry point does not accept two declarations, so the
        // result is an error node inside an unknown declaration.
        let source = "\
use std::supermacro::{Decl, Expansion, Expr, Invocation, Outcome};

@supermacro
func two_items(input: Invocation) -> Outcome<Expr> {
  let decl = Decl::from_tokens(quote_text(\"struct A {} struct B {}\"));
  if decl.is_known() {
    Outcome::Ok(Expansion::of(quote_text(\"0\")))
  } else {
    Outcome::Ok(Expansion::of(quote_text(\"42\")))
  }
}

func main() -> i32 {
  two_items!(1) as i32
}
";
        assert_eq!(runs("supermacro-decl-two-items", source), 42);
    }

    #[test]
    fn a_struct_builder_runs_in_a_macro_body() {
        // The typed wrapper assembles through the kernel and hands back a Decl;
        // the body reads the declaration it built without expanding it.
        let source = "\
use std::supermacro::{Expansion, Expr, Invocation, Outcome, StructBuilder, Visibility};

@supermacro
func build_struct(input: Invocation) -> Outcome<Expr> {
  let builder = StructBuilder::new(quote_text(\"Made\").at(0));
  let _visibility = builder.visibility(Visibility::Public);
  let added = builder.field(quote_text(\"x: i32\"));
  match builder.build() {
    Result::Ok(decl) => {
      if added && decl.kind() == 1 {
        Outcome::Ok(Expansion::of(quote_text(\"42\")))
      } else {
        Outcome::Ok(Expansion::of(quote_text(\"0\")))
      }
    }
    Result::Err(_) => Outcome::Ok(Expansion::of(quote_text(\"0\"))),
  }
}

func main() -> i32 {
  build_struct!(1) as i32
}
";
        assert_eq!(runs("supermacro-struct-builder", source), 42);
    }

    #[test]
    fn every_declaration_kind_keeps_its_view_and_syntax_tag() {
        // The syntax tree numbers declarations as 1=struct through 10=use.
        // `Decl::parse` must dispatch on those tags; a builder kind and a
        // syntax kind share the numbering only by coincidence for some kinds,
        // and a mismatch turns a valid declaration into an invalid node.
        let source = "\
use std::supermacro::{Decl, Expansion, Expr, Invocation, Outcome};

@supermacro
func classify(input: Invocation) -> Outcome<Expr> {
  let s = Decl::from_tokens(quote_text(\"struct S { x: i32 }\"));
  let e = Decl::from_tokens(quote_text(\"enum E { A }\"));
  let u = Decl::from_tokens(quote_text(\"union U { a: i32 }\"));
  let f = Decl::from_tokens(quote_text(\"func f() {}\"));
  let t = Decl::from_tokens(quote_text(\"trait T {}\"));
  let i = Decl::from_tokens(quote_text(\"impl S {}\"));
  let c = Decl::from_tokens(quote_text(\"const C: i32 = 1;\"));
  let g = Decl::from_tokens(quote_text(\"static G: i32 = 2;\"));
  let a = Decl::from_tokens(quote_text(\"type A = i32;\"));
  let n = Decl::from_tokens(quote_text(\"use std::mem;\"));
  if s.is_known() && s.kind() == 1
    && e.is_known() && e.kind() == 2
    && u.is_known() && u.kind() == 3
    && f.is_known() && f.kind() == 4
    && t.is_known() && t.kind() == 5
    && i.is_known() && i.kind() == 6
    && c.is_known() && c.kind() == 7
    && g.is_known() && g.kind() == 8
    && a.is_known() && a.kind() == 9
    && n.is_known() && n.kind() == 10 {
    Outcome::Ok(Expansion::of(quote_text(\"42\")))
  } else {
    Outcome::Ok(Expansion::of(quote_text(\"0\")))
  }
}

func main() -> i32 {
  classify!(1) as i32
}
";
        assert_eq!(runs("supermacro-decl-every-kind", source), 42);
    }

    #[test]
    fn a_macro_body_parses_with_the_compiler_grammar() {
        // `parse_expr` reaches the kernel through `Cursor::parse`; the helper
        // markers are what make the host call legal outside the definition's
        // own file.
        let source = "\
use std::supermacro::{parse_expr, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func first(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  let parsed = parse_expr(&cursor);
  let _count = parsed.consumed();
  Outcome::Ok(Expansion::of(input))
}

func main() -> i32 {
  first!(40 + 2) as i32
}
";
        assert_eq!(runs("supermacro-cursor", source), 42);
    }

    #[test]
    fn a_cursor_try_expect_consumes_a_match_and_keeps_a_mismatch() {
        // `try_expect` turns a mismatch into a value without moving the cursor,
        // which is what makes it usable for a branch the caller may reject.
        let source = "\
use core::result::Result;
use std::supermacro::{failed, ok, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func probe(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  let mark = cursor.mark();
  match cursor.try_expect(2) {
    Result::Ok(_) => failed(\"matched an integer\"),
    Result::Err(error) => {
      if cursor.mark() == mark {
        let _message = error.message();
        ok(Expansion::of(quote_text(\"42\")))
      } else {
        failed(\"the mismatch moved the cursor\")
      }
    }
  }
}

func main() -> i32 {
  probe!(1) as i32
}
";
        assert_eq!(runs("supermacro-try-expect", source), 42);

        let accepted = "\
use core::result::Result;
use std::supermacro::{failed, ok, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func probe(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  match cursor.try_expect(2) {
    Result::Ok(token) => {
      if token.text() == \"name\" && cursor.is_eof() {
        ok(Expansion::of(quote_text(\"42\")))
      } else {
        failed(\"the match did not consume the token\")
      }
    }
    Result::Err(_) => failed(\"rejected an identifier\"),
  }
}

func main() -> i32 {
  probe!(name) as i32
}
";
        assert_eq!(runs("supermacro-try-expect-match", accepted), 42);
    }

    #[test]
    fn a_cursor_try_delimited_enters_a_group_and_keeps_a_non_group() {
        // The successful branch enters the group and advances past it; the
        // failing branch reports the parser's message and leaves the position
        // alone.
        let source = "\
use core::result::Result;
use std::supermacro::{failed, ok, parse_expr, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func probe(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  match cursor.try_delimited() {
    Result::Ok(inner) => {
      let parsed = parse_expr(&inner);
      if parsed.consumed() == 3 && cursor.is_eof() {
        ok(Expansion::of(quote_text(\"42\")))
      } else {
        failed(\"the group did not parse or advance\")
      }
    }
    Result::Err(_) => failed(\"rejected a group\"),
  }
}

func main() -> i32 {
  probe!((40 + 2)) as i32
}
";
        assert_eq!(runs("supermacro-try-delimited", source), 42);

        let rejected = "\
use core::result::Result;
use std::supermacro::{failed, ok, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func probe(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  let mark = cursor.mark();
  match cursor.try_delimited() {
    Result::Ok(_) => failed(\"entered a non-group\"),
    Result::Err(error) => {
      if cursor.mark() == mark && error.message().len() > 0 {
        ok(Expansion::of(quote_text(\"42\")))
      } else {
        failed(\"the mismatch moved the cursor\")
      }
    }
  }
}

func main() -> i32 {
  probe!(40 + 2) as i32
}
";
        assert_eq!(runs("supermacro-try-delimited-reject", rejected), 42);
    }

    #[test]
    fn a_cursor_parse_as_returns_the_typed_value() {
        let source = "\
use core::result::Result;
use std::supermacro::{failed, ok, Cursor, Expansion, Expr, Ident, Outcome, TokenStream};

@supermacro
func probe(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  match cursor.parse_as::<Ident>() {
    Result::Ok(ident) => {
      if ident.name() == \"answer\" && cursor.is_eof() {
        ok(Expansion::of(quote_text(\"42\")))
      } else {
        failed(\"the typed parse did not advance\")
      }
    }
    Result::Err(_) => failed(\"rejected an identifier\"),
  }
}

func main() -> i32 {
  probe!(answer) as i32
}
";
        assert_eq!(runs("supermacro-cursor-parse-as", source), 42);
    }

    #[test]
    fn parse_cursor_returns_the_node_and_advances_the_cursor() {
        let source = "\
use std::supermacro::{failed, ok, Cursor, Expansion, Expr, Node, Outcome, TokenStream};

@supermacro
func fields(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  let first = Node::parse_cursor(9, &cursor);
  if first.kind().tag() != 21 {
    failed(\"the first field is not a field\")
  } else if !cursor.eat(39) {
    failed(\"the comma did not follow the field\")
  } else {
    let second = Node::parse_cursor(9, &cursor);
    if second.kind().tag() == 21 && cursor.is_eof() {
      ok(Expansion::of(quote_text(\"42\")))
    } else {
      failed(\"the second field did not parse\")
    }
  }
}

func main() -> i32 {
  fields!(x: i32, y: bool) as i32
}
";
        assert_eq!(runs("supermacro-parse-cursor", source), 42);
    }

    #[test]
    fn parse_cursor_reports_a_parse_failure_as_e2312() {
        let source = "\
use std::supermacro::{Cursor, Expansion, Expr, Node, Outcome, TokenStream};

@supermacro
func field(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  let _field = Node::parse_cursor(9, &cursor);
  Outcome::Ok(Expansion::of(quote_text(\"42\")))
}

func main() -> i32 {
  field!(x:) as i32
}
";
        reject(
            "supermacro-parse-cursor-failure",
            source,
            "E2312",
            "expected a type",
        );
    }

    /// A `RecordInput` in the design's style: a name and a braced field list.
    const RECORD_INPUT: &str = "\
use core::result::Result;
use std::supermacro::{failed, ok, parse_as, Cursor, Expansion, Expr, FieldView, Ident, Outcome, Parse, ParseError};

struct RecordInput {
  name: Ident,
  fields: usize,
}

impl Parse for RecordInput {
  @macro_helper
  func parse(cursor: Cursor) -> Result<RecordInput, ParseError> {
    let name = parse_as::<Ident>(cursor)?;
    let mut fields = match cursor.try_delimited() {
      Result::Ok(fields) => fields,
      Result::Err(error) => {
        return Result::Err(ParseError::of(\"expected a field list\", error.span()));
      }
    };
    let mut count: usize = 0;
    while !fields.is_eof() {
      let _field = parse_as::<FieldView>(fields)?;
      count += 1;
      if fields.eat(39) {
        if fields.is_eof() {
          break;
        }
        continue;
      }
      if !fields.is_eof() {
        return Result::Err(ParseError::of(\"expected `,` between fields\", fields.span()));
      }
    }
    Result::Ok(RecordInput { name: name, fields: count })
  }
}

@supermacro
func record(input: RecordInput) -> Outcome<Expr> {
  if input.name.name() == \"User\" && input.fields == 2 {
    ok(Expansion::of(quote_text(\"42\")))
  } else {
    failed(\"the typed input did not keep the name and fields\")
  }
}

";

    #[test]
    fn a_typed_parameter_with_fields_is_parsed_before_the_body_runs() {
        let source = format!(
            "{RECORD_INPUT}func main() -> i32 {{\n  record!(User {{ x: i32, y: bool }}) as i32\n}}"
        );
        assert_eq!(runs("supermacro-record-input", &source), 42);
    }

    #[test]
    fn try_delimited_reports_a_missing_group_as_a_value() {
        let source = "\
use core::result::Result;
use std::supermacro::{failed, ok, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func probe(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  let mark = cursor.mark();
  match cursor.try_delimited() {
    Result::Ok(_) => failed(\"entered a non-group\"),
    Result::Err(error) => {
      if error.message().len() > 0 && cursor.mark() == mark {
        ok(Expansion::of(quote_text(\"42\")))
      } else {
        failed(\"the mismatch was not a recoverable value\")
      }
    }
  }
}

func main() -> i32 {
  probe!(User) as i32
}
";
        assert_eq!(runs("supermacro-try-delimited-value", source), 42);
    }

    #[test]
    fn a_typed_parameter_with_a_bad_field_is_e2312_at_the_call() {
        let source =
            format!("{RECORD_INPUT}func main() -> i32 {{\n  record!(User {{ x: }}) as i32\n}}");
        let output = reject(
            "supermacro-record-input-bad-field",
            &source,
            "E2312",
            "expected a type",
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("record!(User { x: })"),
            "the failure is reported at the call: {stderr}"
        );
    }

    #[test]
    fn tokens_after_a_typed_field_list_are_e2312() {
        let source = format!(
            "{RECORD_INPUT}func main() -> i32 {{\n  record!(User {{ x: i32 }} extra) as i32\n}}"
        );
        reject(
            "supermacro-record-input-trailing",
            &source,
            "E2312",
            "has tokens after its input",
        );
    }

    #[test]
    fn every_view_parse_rejects_a_foreign_kind() {
        for (name, view, input) in [
            ("decl", "Decl", "42"),
            ("expr", "ExprView", "struct X {}"),
            ("ty", "TyView", "func f() {}"),
            ("pattern", "PatternView", "func f() {}"),
            ("stmt", "StmtView", "struct X {}"),
            ("block", "BlockView", "42"),
            ("path", "PathView", "40"),
            ("field", "FieldView", "struct X {}"),
            ("variant", "VariantView", "40"),
            ("param", "ParamView", "struct X {}"),
            ("generic", "GenericParamView", "40"),
            ("where", "WhereClauseView", "x: i32"),
            ("attribute", "AttributeView", "x"),
        ] {
            let source = format!(
                "\
use std::supermacro::{{{view}, Expansion, Expr, Outcome}};

@supermacro
func probe(input: {view}) -> Outcome<Expr> {{
  let _ = input;
  Outcome::Ok(Expansion::of(quote_text(\"42\")))
}}

func main() -> i32 {{
  probe!({input}) as i32
}}
"
            );
            reject(
                &format!("supermacro-view-foreign-{name}"),
                &source,
                "E2312",
                "E2312",
            );
        }
    }

    #[test]
    fn every_view_parse_accepts_its_own_grammar() {
        for (name, view, input) in [
            ("decl", "Decl", "struct X { x: i32 }"),
            ("expr", "ExprView", "40 + 2"),
            ("ty", "TyView", "i32"),
            ("pattern", "PatternView", "_"),
            ("stmt", "StmtView", "let x = 1;"),
            ("block", "BlockView", "{ 1 }"),
            ("path", "PathView", "std::vec"),
            ("field", "FieldView", "x: i32"),
            ("variant", "VariantView", "V(i32)"),
            ("param", "ParamView", "x: i32"),
            ("generic", "GenericParamView", "T: Copy"),
            ("where", "WhereClauseView", "where T: Copy"),
            ("attribute", "AttributeView", "@deprecated"),
        ] {
            let source = format!(
                "\
use std::supermacro::{{{view}, Expansion, Expr, Outcome}};

@supermacro
func probe(input: {view}) -> Outcome<Expr> {{
  let _ = input;
  Outcome::Ok(Expansion::of(quote_text(\"42\")))
}}

func main() -> i32 {{
  probe!({input}) as i32
}}
"
            );
            assert_eq!(
                runs(&format!("supermacro-view-own-{name}"), &source),
                42,
                "{view} accepts its own grammar"
            );
        }
    }

    #[test]
    fn parse_as_returns_the_view_and_advances_the_cursor() {
        let source = "\
use core::result::Result;
use std::supermacro::{failed, ok, parse_as, Cursor, Expansion, Expr, FieldView, Outcome, TokenStream};

@supermacro
func field(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  match parse_as::<FieldView>(cursor) {
    Result::Ok(view) => {
      if view.valid() && cursor.eat(39) {
        ok(Expansion::of(quote_text(\"42\")))
      } else {
        failed(\"the field did not advance to the comma\")
      }
    }
    Result::Err(_) => failed(\"rejected a valid field\"),
  }
}

func main() -> i32 {
  field!(x: i32, y: bool) as i32
}
";
        assert_eq!(runs("supermacro-parse-as-view", source), 42);
    }

    #[test]
    fn a_parse_failure_is_e2312_at_the_invocation() {
        let source = "\
use std::supermacro::{parse_expr, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func first(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  let _parsed = parse_expr(&cursor);
  Outcome::Ok(Expansion::of(input))
}

func main() -> i32 {
  first!(40 +) as i32
}
";
        reject(
            "supermacro-cursor-reject",
            source,
            "E2312",
            "does not parse",
        );
    }

    /// A macro whose parameter is one delimited group, parsed by its own type.
    const PARENS: &str = "\
use core::result::Result;
use std::supermacro::{ok, Cursor, Expansion, Expr, Outcome, Parse, ParseError, TokenStream};

struct Parens {
  inner: TokenStream,
}

impl Parse for Parens {
  @macro_helper
  func parse(cursor: Cursor) -> Result<Parens, ParseError> {
    let content = cursor.delimited();
    Result::Ok(Parens { inner: content.rest() })
  }
}

@supermacro
func parens(input: Parens) -> Outcome<Expr> {
  ok(Expansion::of(input.inner))
}

";

    #[test]
    fn a_typed_parameter_is_parsed_before_the_body_runs() {
        // The parameter type is not a handle, so the compiler runs its `Parse`
        // implementation over the call's tokens: the body receives a value it
        // could not have built from a stream.
        let source = format!("{PARENS}func main() -> i32 {{\n  parens!((40 + 2)) as i32\n}}");
        assert_eq!(runs("supermacro-typed-parameter", &source), 42);
    }

    #[test]
    fn a_typed_parameter_that_does_not_parse_is_e2312() {
        let source = format!("{PARENS}func main() -> i32 {{\n  parens!(40 + 2) as i32\n}}");
        let output = reject(
            "supermacro-typed-reject",
            &source,
            "E2312",
            "expected a delimited group",
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("parens!(40 + 2)"),
            "the failure is reported at the call: {stderr}"
        );
    }

    #[test]
    fn tokens_after_a_typed_parameter_are_e2312() {
        let source = format!("{PARENS}func main() -> i32 {{\n  parens!((40 + 2) 7) as i32\n}}");
        reject(
            "supermacro-typed-trailing",
            &source,
            "E2312",
            "has tokens after its input",
        );
    }

    #[test]
    fn a_fork_backtracks_without_moving_the_cursor() {
        // A speculative parse runs on a fork, so the decision is discarded with
        // it: the parent cursor is still at the call's first token.
        let source = "\
use std::supermacro::{failed, ok, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func probe(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  let fork = cursor.fork();
  fork.advance(3);
  if cursor.is_eof() {
    failed(\"the fork moved its parent\")
  } else {
    ok(Expansion::of(input))
  }
}

func main() -> i32 {
  probe!(40 + 2) as i32
}
";
        assert_eq!(runs("supermacro-fork", source), 42);
    }

    #[test]
    fn a_group_can_be_read_without_entering_it() {
        // The cursor stands on the whole group; reading its content does not
        // move it, which is what makes an `is_group` probe safe.
        let source = "\
use std::supermacro::{failed, ok, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func ungrouped(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  if cursor.is_group() {
    let inner = cursor.ungroup();
    if cursor.is_eof() {
      failed(\"the ungroup moved the cursor\")
    } else {
      ok(Expansion::of(inner))
    }
  } else {
    failed(\"expected a group\")
  }
}

func main() -> i32 {
  ungrouped!((40 + 2)) as i32
}
";
        assert_eq!(runs("supermacro-ungroup", source), 42);
    }

    #[test]
    fn trivia_returns_the_comments_before_a_token() {
        // Comments never reach a token stream, so the only way to see one is the
        // cursor's trivia: the call's leading comment is between the argument
        // group's opening parenthesis and the first token.
        let source = "\
use std::supermacro::{comment, failed, ok, Cursor, Expansion, Expr, Outcome, TokenStream};

@supermacro
func lead(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  let comments = cursor.trivia();
  if comments.len() == 1 && comment::is_comment(comments.at(0).kind()) {
    ok(Expansion::of(input))
  } else {
    failed(\"the call's leading comment was not readable\")
  }
}

func main() -> i32 {
  lead!(/* leading */ 40 + 2) as i32
}
";
        assert_eq!(runs("supermacro-trivia", source), 42);
    }

    #[test]
    fn a_token_stream_can_be_walked() {
        let source = "\
use std::supermacro::{failed, ok, Expansion, Expr, Outcome, TokenStream};

@supermacro
func walk(input: TokenStream) -> Outcome<Expr> {
  let count = input.len();
  if count == 3 && !input.is_empty() {
    ok(Expansion::of(input.slice(0, count)))
  } else {
    failed(\"the stream did not have three tokens\")
  }
}

func main() -> i32 {
  walk!(40 + 2) as i32
}
";
        assert_eq!(runs("supermacro-walk", source), 42);
    }

    #[test]
    fn an_argument_struct_parses_with_the_cursor() {
        // The shape the design recommends: a struct whose `parse` reads a name and
        // then a delimited group, with `?` propagating a failure.
        let source = "\
use core::result::Result;
use std::supermacro::{ok, Cursor, Expansion, Expr, Ident, Outcome, Parse, ParseError, parse_as, TokenStream};

struct Pair {
  name: Ident,
  body: TokenStream,
}

impl Parse for Pair {
  @macro_helper
  func parse(cursor: Cursor) -> Result<Pair, ParseError> {
    let name = parse_as::<Ident>(cursor)?;
    let content = cursor.delimited();
    Result::Ok(Pair { name: name, body: content.rest() })
  }
}

@supermacro
func pair(input: Pair) -> Outcome<Expr> {
  let _name = input.name.to_token();
  ok(Expansion::of(input.body))
}

func main() -> i32 {
  pair!(ignored(40 + 2)) as i32
}
";
        assert_eq!(runs("supermacro-argument-struct", source), 42);
    }

    #[test]
    fn an_ident_parameter_binds_the_name() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Ident, Outcome, TokenStream};

@supermacro
func named(input: Ident) -> Outcome<Expr> {
  ok(Expansion::of(TokenStream::of(input.to_token())))
}

const ANSWER: i32 = 21;

func main() -> i32 {
  named!(ANSWER)
}
";
        assert_eq!(runs("supermacro-ident", source), 21);
    }

    #[test]
    fn a_literal_parameter_binds_the_text() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Literal, Outcome, TokenStream};

@supermacro
func number(input: Literal) -> Outcome<Expr> {
  ok(Expansion::of(TokenStream::of(input.to_token())))
}

func main() -> i32 {
  number!(42) as i32
}
";
        assert_eq!(runs("supermacro-literal", source), 42);
    }

    #[test]
    fn a_path_parameter_keeps_its_tokens() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Outcome, Path};

@supermacro
func route(input: Path) -> Outcome<Expr> {
  ok(Expansion::of(input.tokens()))
}

const ANSWER: i32 = 21;

func main() -> i32 {
  route!(ANSWER)
}
";
        assert_eq!(runs("supermacro-path", source), 21);
    }

    #[test]
    fn a_path_that_does_not_parse_is_e2312() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Outcome, Path};

@supermacro
func route(input: Path) -> Outcome<Expr> {
  ok(Expansion::of(input.tokens()))
}

func main() -> i32 {
  route!(40 + 2) as i32
}
";
        reject(
            "supermacro-path-reject",
            source,
            "E2312",
            "expected a path segment",
        );
    }

    #[test]
    fn a_token_and_a_stream_parse_with_the_cursor() {
        // `parse_as` reaches `Parse for Token` and `Parse for TokenStream`: the
        // macro skips the first token and expands the rest.
        let source = "\
use core::result::Result;
use std::supermacro::{failed, ok, Cursor, Expansion, Expr, Outcome, Token, TokenStream, parse_as};

@supermacro
func tokens(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  match parse_as::<Token>(cursor) {
    Result::Ok(token) => {
      let _first = token;
      match parse_as::<TokenStream>(cursor) {
        Result::Ok(rest) => ok(Expansion::of(rest)),
        Result::Err(error) => {
          let _message = error.message();
          failed(\"the rest did not parse\")
        }
      }
    }
    Result::Err(error) => {
      let _message = error.message();
      failed(\"the first token did not parse\")
    }
  }
}

func main() -> i32 {
  tokens!(ignored 40 + 2) as i32
}
";
        assert_eq!(runs("supermacro-token", source), 42);
    }

    #[test]
    fn an_ident_that_is_not_a_name_is_e2312() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Ident, Outcome, TokenStream};

@supermacro
func named(input: Ident) -> Outcome<Expr> {
  ok(Expansion::of(TokenStream::of(input.to_token())))
}

func main() -> i32 {
  named!(40) as i32
}
";
        reject(
            "supermacro-ident-reject",
            source,
            "E2312",
            "expected an identifier",
        );
    }

    #[test]
    fn a_literal_that_is_not_a_literal_is_e2312() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Literal, Outcome, TokenStream};

@supermacro
func number(input: Literal) -> Outcome<Expr> {
  ok(Expansion::of(TokenStream::of(input.to_token())))
}

func main() -> i32 {
  number!(identifier) as i32
}
";
        reject(
            "supermacro-literal-reject",
            source,
            "E2312",
            "expected a literal",
        );
    }

    #[test]
    fn a_parameter_type_without_the_protocol_is_e2301() {
        let source = "\
use std::supermacro::{failed, Expr, Outcome};

struct Value {
  code: i32,
}

@supermacro
func take(input: Value) -> Outcome<Expr> {
  failed(\"unused\")
}

func main() -> i32 {
  take!(1) as i32
}
";
        reject(
            "supermacro-typed-unimplemented",
            source,
            "E2301",
            "does not implement `MacroInput`",
        );
    }

    #[test]
    fn a_macro_helper_outside_a_macro_body_is_e2308() {
        let source = "\
use std::supermacro::Cursor;

func main() -> i32 {
  let cursor = Cursor::from_handle(0);
  if cursor.is_eof() { 0 } else { 1 }
}
";
        reject(
            "supermacro-helper-reject",
            source,
            "E2308",
            "only callable from a macro body",
        );
    }

    /// Compiles `source` and requires the program to be rejected, returning the
    /// compiler's output.
    ///
    /// A macro's own diagnostic carries no `E` code, so `reject` does not fit:
    /// what the test pins is the structure the macro wrote, which is the point of
    /// the slice.
    fn rejects(name: &str, source: &str, fragments: &[&str]) -> String {
        let file = SourceFile::new(name, source);
        let output = file.check();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        assert_eq!(
            output.status.code(),
            Some(1),
            "{name}: expected the program to be rejected: {stderr}"
        );
        for fragment in fragments {
            assert!(
                stderr.contains(fragment),
                "{name}: expected {fragment:?} in: {stderr}"
            );
        }
        stderr
    }

    /// Compiles `source` and requires the program to be accepted, returning the
    /// compiler's output.
    fn accepts(name: &str, source: &str, fragments: &[&str]) -> String {
        let file = SourceFile::new(name, source);
        let output = file.check();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(
            output.status.success(),
            "{name}: the driver rejected a valid program: {stderr}"
        );
        for fragment in fragments {
            assert!(
                stderr.contains(fragment),
                "{name}: expected {fragment:?} in: {stderr}"
            );
        }
        stderr
    }

    #[test]
    fn a_macro_reports_a_label_note_help_and_suggestion() {
        let source = "\
use core::result::Result;
use std::supermacro::{fail, ok, Cursor, Diagnostic, Expansion, Expr, Outcome, Suggestion, Token, TokenStream, parse_as};

@supermacro
func checked(input: TokenStream) -> Outcome<Expr> {
  let cursor = Cursor::new(input);
  match parse_as::<Token>(cursor) {
    Result::Ok(token) => {
      if token.kind() != 3 {
        fail(
          Diagnostic::error(token.span(), \"`checked!` needs a number\")
            .label(token.span(), \"this is not a number\")
            .note(\"the macro reads one token\")
            .help(\"write `checked!(1)`\")
            .suggest(Suggestion::new(token.span(), \"1\")),
        )
      } else {
        ok(Expansion::of(TokenStream::of(token)))
      }
    }
    Result::Err(_) => fail(Diagnostic::error(0, \"the invocation is empty\")),
  }
}

func main() -> i32 {
  checked!(identifier) as i32
}
";
        let stderr = rejects(
            "supermacro-diagnostic-structure",
            source,
            &[
                "error: `checked!` needs a number",
                "this is not a number",
                "note: the macro reads one token",
                "help: write `checked!(1)`",
                "help: try this",
                "+ 1",
            ],
        );
        assert!(
            stderr.contains("^^^"),
            "the label is drawn at the token the macro named: {stderr}"
        );
        assert!(
            !stderr.contains("error[E"),
            "a macro-authored diagnostic carries no compiler code: {stderr}"
        );
    }

    #[test]
    fn a_warning_on_a_successful_expansion_is_reported() {
        let source = "\
use std::supermacro::{ok, Diagnostic, Expansion, Expr, Invocation, Outcome};

@supermacro
func pass(input: Invocation) -> Outcome<Expr> {
  Diagnostic::warning(0, \"this call is redundant\").emit();
  ok(Expansion::of(input.tokens()))
}

func main() -> i32 {
  pass!(40 + 2) as i32
}
";
        accepts(
            "supermacro-diagnostic-warning",
            source,
            &["warning: this call is redundant"],
        );
        assert_eq!(runs("supermacro-diagnostic-warning-run", source), 42);
    }

    #[test]
    fn the_call_span_is_used_when_the_macro_names_none() {
        let source = "\
use std::supermacro::{fail, Diagnostic, Expr, Invocation, Outcome};

@supermacro
func refuse(input: Invocation) -> Outcome<Expr> {
  fail(Diagnostic::error(0, \"the macro refused this call\"))
}

func main() -> i32 {
  refuse!(1) as i32
}
";
        let stderr = rejects(
            "supermacro-diagnostic-call-span",
            source,
            &["error: the macro refused this call"],
        );
        let location = stderr
            .lines()
            .find(|line| line.trim_start().starts_with("--> "))
            .unwrap_or_default();
        assert!(
            location.contains("supermacro-diagnostic-call-span"),
            "a diagnostic with no span points at the call: {stderr}"
        );
    }

    #[test]
    fn a_partial_outcome_keeps_the_expansion() {
        let source = "\
use std::supermacro::{partial_with, Diagnostic, Expansion, Expr, Invocation, Outcome};

@supermacro
func old(input: Invocation) -> Outcome<Expr> {
  partial_with(
    Expansion::of(input.tokens()),
    Diagnostic::warning(0, \"`old!` is deprecated\"),
  )
}

func main() -> i32 {
  old!(40 + 2) as i32
}
";
        accepts(
            "supermacro-diagnostic-partial",
            source,
            &["warning: `old!` is deprecated"],
        );
        assert_eq!(runs("supermacro-diagnostic-partial-run", source), 42);
    }

    #[test]
    fn a_failure_expands_to_nothing_and_a_later_call_still_runs() {
        let source = "\
use std::supermacro::{fail, ok, Diagnostic, Expansion, Expr, Invocation, Outcome};

@supermacro
func first(input: Invocation) -> Outcome<Expr> {
  fail(Diagnostic::error(0, \"the first macro refused\"))
}

@supermacro
func second(input: Invocation) -> Outcome<Expr> {
  Diagnostic::warning(0, \"the second macro ran\").emit();
  ok(Expansion::of(input.tokens()))
}

func main() -> i32 {
  let rejected = first!(1);
  let accepted = second!(40 + 2);
  accepted as i32
}
";
        let stderr = rejects(
            "supermacro-diagnostic-later",
            source,
            &["the first macro refused", "the second macro ran"],
        );
        assert!(
            !stderr.contains("the second macro did not run"),
            "a refused expansion does not stop the next one"
        );
    }

    #[test]
    fn the_same_finding_twice_is_reported_once() {
        let source = "\
use std::supermacro::{partial_with, Diagnostic, Expansion, Expr, Invocation, Outcome};

@supermacro
func twice(input: Invocation) -> Outcome<Expr> {
  let finding = Diagnostic::warning(0, \"the value is unused\");
  finding.emit();
  partial_with(Expansion::of(input.tokens()), finding)
}

func main() -> i32 {
  twice!(40 + 2) as i32
}
";
        let stderr = accepts("supermacro-diagnostic-dedup", source, &[]);
        assert_eq!(
            stderr.matches("the value is unused").count(),
            1,
            "one finding is printed once: {stderr}"
        );
    }

    #[test]
    fn two_findings_at_one_span_both_report() {
        let source = "\
use std::supermacro::{ok, Diagnostic, Expansion, Expr, Invocation, Outcome};

@supermacro
func twice(input: Invocation) -> Outcome<Expr> {
  Diagnostic::warning(0, \"the first finding\").emit();
  Diagnostic::warning(0, \"the second finding\").emit();
  ok(Expansion::of(input.tokens()))
}

func main() -> i32 {
  twice!(40 + 2) as i32
}
";
        accepts(
            "supermacro-diagnostic-two",
            source,
            &["the first finding", "the second finding"],
        );
    }

    #[test]
    fn quote_builds_the_template_tokens() {
        // The whole pipeline: the body writes a template, the kernel lexes it
        // with the invocation's context, and the emitted tokens are the program.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome};

@supermacro
func answer(_input: Invocation) -> Outcome<Expr> {
  let stream = quote! { 40 + 2 };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  answer!() as i32
}
";
        assert_eq!(runs("supermacro-quote-literals", source), 42);
    }

    #[test]
    fn quote_splices_a_caller_identifier() {
        // A hole evaluates in the body's frame and its token keeps the context
        // it was written with, so the invocation's `value` is what doubles.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Ident, Outcome};

@supermacro
func twice(input: Ident) -> Outcome<Expr> {
  let stream = quote! { #input + #input };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  let value = 21;
  twice!(value) as i32
}
";
        assert_eq!(runs("supermacro-quote-splice", source), 42);
    }

    #[test]
    fn quote_splices_inside_a_nested_group() {
        // The template's delimiters are tokens of their own, so a hole written
        // inside a group splices in place and the group survives the splice.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Ident, Outcome};

@supermacro
func triple(input: Ident) -> Outcome<Expr> {
  let stream = quote! { (#input) * 3 };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  let value = 14;
  triple!(value) as i32
}
";
        assert_eq!(runs("supermacro-quote-nested", source), 42);
    }

    #[test]
    fn quote_keeps_the_templates_names_to_itself() {
        // `inner` is the template's, with the invocation's context: it binds the
        // generated tokens and never the caller's `inner`.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome};

@supermacro
func scoped(_input: Invocation) -> Outcome<Expr> {
  let stream = quote! { { let inner = 1; inner } };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  let inner = 5;
  let generated = scoped!() as i32;
  if generated == 1 && inner == 5 { 0 } else { 1 }
}
";
        assert_eq!(runs("supermacro-quote-hygiene", source), 0);
    }

    #[test]
    fn a_spliced_caller_name_still_names_the_callers_binding() {
        // The template binds its own `value`; the spliced token keeps the
        // caller's context, so it reads the caller's `value`, not the template's.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Ident, Outcome};

@supermacro
func pick(input: Ident) -> Outcome<Expr> {
  let stream = quote! { { let value = 100; #input } };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  let value = 42;
  pick!(value) as i32
}
";
        assert_eq!(runs("supermacro-quote-capture", source), 42);
    }

    #[test]
    fn quote_outside_a_macro_body_is_e2314() {
        let source = "\
func main() -> i32 {
  let stream = quote! { 1 + 2 };
  0
}
";
        reject(
            "supermacro-quote-outside",
            source,
            "E2314",
            "`quote!` is only usable inside a `@supermacro` body",
        );
    }

    #[test]
    fn quote_in_a_const_is_e2314() {
        // The template lowers to constructor calls that run with the expansion,
        // and an initializer is evaluated before it does: the call is rejected
        // instead of lowering and faulting in the VM when the macro runs.
        for (name, declaration) in [
            ("const", "const STREAM: TokenStream = quote! { 42 };"),
            ("static", "static STREAM: TokenStream = quote! { 42 };"),
        ] {
            let source = format!(
                "\
use std::supermacro::{{ok, Expansion, Expr, Invocation, Outcome, TokenStream}};

@supermacro
func broken(_input: Invocation) -> Outcome<Expr> {{
  {declaration}
  ok(Expansion::of(STREAM))
}}

func main() -> i32 {{
  broken!() as i32
}}
"
            );
            reject(
                &format!("supermacro-quote-{name}"),
                &source,
                "E2314",
                "`quote!` cannot be evaluated in a constant or static initializer",
            );
        }
    }

    #[test]
    fn a_dollar_hole_is_e2314() {
        // `$` is the declarative template's sigil. Accepting it would splice
        // something a reader of the body cannot predict.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Ident, Outcome};

@supermacro
func wrong(input: Ident) -> Outcome<Expr> {
  let stream = quote! { $input };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  0
}
";
        reject(
            "supermacro-quote-dollar",
            source,
            "E2314",
            "a `quote!` hole is written `#`, not `$`",
        );
    }

    #[test]
    fn a_template_without_a_hole_value_is_e2314() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome};

@supermacro
func wrong(_input: Invocation) -> Outcome<Expr> {
  let stream = quote! { # };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  0
}
";
        reject(
            "supermacro-quote-short",
            source,
            "E2314",
            "a `#` in a template must be followed by the value to splice",
        );
    }

    #[test]
    fn a_string_hole_does_not_convert() {
        // Text that becomes an identifier is the capture the design closes, so a
        // string has no `to_stream`: the splice fails at the conversion, naming
        // the method rather than pretending the string was tokens.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome};

@supermacro
func wrong(_input: Invocation) -> Outcome<Expr> {
  let text: *str = \"name\";
  let stream = quote! { #text };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  0
}
";
        reject(
            "supermacro-quote-string",
            source,
            "E3027",
            "no method named `to_stream`",
        );
    }

    #[test]
    fn an_item_template_declares_an_item() {
        // Item mode: the template's tokens parse as the item the mode declares.
        let source = "\
use std::supermacro::{ok, Expansion, Invocation, Item, Outcome};

@supermacro
func declare(_input: Invocation) -> Outcome<Item> {
  let stream = quote! { func generated() -> i32 { 42 } };
  ok(Expansion::of(stream))
}

declare!();

func main() -> i32 {
  0
}
";
        crate::compiles("supermacro-quote-item", source, &[]);
    }

    #[test]
    fn a_repetition_builds_one_item_per_element() {
        // The list is the driver: one iteration per stream, in push order, with
        // the separator between iterations and nowhere else.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Ident, Outcome, StreamList};

@supermacro
func thrice(input: Ident) -> Outcome<Expr> {
  let parts = StreamList::new();
  parts.push(input.to_stream());
  parts.push(input.to_stream());
  parts.push(input.to_stream());
  let stream = quote! { #( #parts )+* };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  let value = 14;
  thrice!(value) as i32
}
";
        assert_eq!(runs("supermacro-quote-repeat", source), 42);
    }

    #[test]
    fn a_separator_between_repetitions() {
        let source = "\
use std::supermacro::raw::token_quote;
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList, TokenStream};

func add(left: i32, right: i32) -> i32 {
  left + right
}

@supermacro
func call(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  parts.push(TokenStream::from_handle(token_quote(\"20\")));
  parts.push(TokenStream::from_handle(token_quote(\"22\")));
  let stream = quote! { add(#( #parts ),*) };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  call!() as i32
}
";
        assert_eq!(runs("supermacro-quote-repeat-separator", source), 42);
    }

    #[test]
    fn an_empty_repetition_is_the_empty_stream() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList};

@supermacro
func alone(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  let stream = quote! { 42 #( #parts )+* };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  alone!() as i32
}
";
        assert_eq!(runs("supermacro-quote-repeat-empty", source), 42);
    }

    #[test]
    fn a_repetition_without_a_star_is_e2314() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList};

@supermacro
func broken(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  let stream = quote! { #( #parts ) };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  0
}
";
        reject(
            "supermacro-quote-repeat-star",
            source,
            "E2314",
            "a repetition ends with `*`, `+`, or `?`, after its separator",
        );
    }

    #[test]
    fn a_repetition_body_must_be_one_hole() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList};

@supermacro
func broken(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  let other = StreamList::new();
  let stream = quote! { #( #parts #other )* };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  0
}
";
        reject(
            "supermacro-quote-repeat-body",
            source,
            "E2314",
            "a repetition body must be one hole naming a `StreamList`",
        );
    }

    #[test]
    fn a_plus_repetition_repeats_at_least_once() {
        let source = "\
use std::supermacro::raw::token_quote;
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList, TokenStream};

func add(left: i32, right: i32) -> i32 {
  left + right
}

@supermacro
func call(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  parts.push(TokenStream::from_handle(token_quote(\"20\")));
  parts.push(TokenStream::from_handle(token_quote(\"22\")));
  ok(Expansion::of(quote! { add(#( #parts ),+) }))
}

func main() -> i32 {
  call!() as i32
}
";
        assert_eq!(runs("supermacro-quote-repeat-plus", source), 42);
    }

    #[test]
    fn a_plus_repetition_needs_an_element() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList};

@supermacro
func broken(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  ok(Expansion::of(quote! { 42 #( #parts ),+ }))
}

func main() -> i32 {
  broken!() as i32
}
";
        rejects(
            "supermacro-quote-repeat-plus-empty",
            source,
            &["a `+` repetition needs at least one element"],
        );
    }

    #[test]
    fn a_question_repetition_splices_one_element() {
        let source = "\
use std::supermacro::raw::token_quote;
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList, TokenStream};

@supermacro
func maybe(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  parts.push(TokenStream::from_handle(token_quote(\"41\")));
  ok(Expansion::of(quote! { #( #parts )? + 1 }))
}

func main() -> i32 {
  maybe!() as i32
}
";
        assert_eq!(runs("supermacro-quote-repeat-question", source), 42);
    }

    #[test]
    fn a_question_repetition_splices_nothing_when_empty() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList};

@supermacro
func alone(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  ok(Expansion::of(quote! { 42 #( #parts )? }))
}

func main() -> i32 {
  alone!() as i32
}
";
        assert_eq!(runs("supermacro-quote-repeat-question-empty", source), 42);
    }

    #[test]
    fn a_question_repetition_refuses_two_elements() {
        let source = "\
use std::supermacro::raw::token_quote;
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList, TokenStream};

@supermacro
func twice(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  parts.push(TokenStream::from_handle(token_quote(\"1\")));
  parts.push(TokenStream::from_handle(token_quote(\"2\")));
  ok(Expansion::of(quote! { #( #parts )? }))
}

func main() -> i32 {
  twice!() as i32
}
";
        rejects(
            "supermacro-quote-repeat-question-two",
            source,
            &["a `?` repetition accepts at most one element"],
        );
    }

    #[test]
    fn a_question_repetition_takes_no_separator() {
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList};

@supermacro
func broken(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  ok(Expansion::of(quote! { 42 #( #parts ),? }))
}

func main() -> i32 {
  broken!() as i32
}
";
        reject(
            "supermacro-quote-repeat-question-separator",
            source,
            "E2314",
            "a `?` repetition takes no separator",
        );
    }

    #[test]
    fn a_hole_splices_a_scalar_as_its_literal() {
        // The hole is a value in the body, not only a macro parameter: every
        // scalar the body can name goes through `to_stream` into its literal.
        let source = "\
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome};

@supermacro
func values(_input: Invocation) -> Outcome<Expr> {
  let count: usize = 40;
  let two: u128 = 2;
  let mark: char = '!';
  let yes: bool = true;
  let low: i128 = -5;
  let stream = quote! { #count + 2 == 42 && #yes && #mark == '!' && #two == 2 && #low < 0 };
  ok(Expansion::of(stream))
}

func main() -> i32 {
  if values!() { 0 } else { 1 }
}
";
        assert_eq!(runs("supermacro-quote-scalars", source), 0);
    }

    #[test]
    fn a_quote_template_and_a_diagnostic_share_one_expansion() {
        let source = "\
use std::supermacro::{ok, Diagnostic, Expansion, Expr, Ident, Outcome};

@supermacro
func echo(input: Ident) -> Outcome<Expr> {
  Diagnostic::warning(0, \"splicing the caller's name\").emit();
  ok(Expansion::of(quote! { #input }))
}

func main() -> i32 {
  let value = 42;
  echo!(value) as i32
}
";
        accepts(
            "supermacro-quote-diagnostic",
            source,
            &["splicing the caller's name"],
        );
    }

    #[test]
    fn a_generated_token_carries_the_template_expression_span() {
        // A token the template writes is attributed to the template's line in
        // the macro body, never to the library helper that builds the stream.
        let source = "\
use std::supermacro::{ok, Diagnostic, Expansion, Expr, Invocation, Outcome};

@supermacro
func stamp(_input: Invocation) -> Outcome<Expr> {
  let stream = quote! { 40 + 2 };
  Diagnostic::error(stream.at(0).span(), \"the template wrote this\").emit();
  ok(Expansion::of(stream))
}

func main() -> i32 {
  stamp!() as i32
}
";
        let stderr = rejects(
            "supermacro-quote-span",
            source,
            &["the template wrote this"],
        );
        assert!(
            !stderr.contains("<stdlib>"),
            "a generated token names the template, not the library: {stderr}"
        );
        assert!(
            stderr.contains("let stream = quote! { 40 + 2 };"),
            "the snippet is the template line: {stderr}"
        );
    }

    #[test]
    fn a_scalar_token_carries_the_hole_span() {
        let source = "\
use std::supermacro::{ok, Diagnostic, Expansion, Expr, Invocation, Outcome};

@supermacro
func stamp(_input: Invocation) -> Outcome<Expr> {
  let count: usize = 40;
  let stream = quote! { #count + 2 };
  Diagnostic::error(stream.at(0).span(), \"the hole stands here\").emit();
  ok(Expansion::of(stream))
}

func main() -> i32 {
  stamp!() as i32
}
";
        let stderr = rejects(
            "supermacro-quote-scalar-span",
            source,
            &["the hole stands here"],
        );
        assert!(
            !stderr.contains("<stdlib>"),
            "a scalar token names the hole, not the library: {stderr}"
        );
        assert!(
            stderr.contains("let stream = quote! { #count + 2 };"),
            "the snippet is the template line: {stderr}"
        );
    }

    #[test]
    fn a_splice_inside_a_group_must_be_balanced() {
        // The stream is flat, so an extra closer would close the template's
        // group early and the tokens after it would rebalance outside. The splice
        // is checked instead of being silently rebracketed.
        let source = "\
use std::supermacro::raw::token_quote;
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList, TokenStream};

func add(left: i32, right: i32) -> i32 {
  left + right
}

@supermacro
func call(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  parts.push(TokenStream::from_handle(token_quote(\"1) + (2\")));
  ok(Expansion::of(quote! { add(#( #parts ),*) }))
}

func main() -> i32 {
  call!() as i32
}
";
        rejects(
            "supermacro-quote-group-escape",
            source,
            &[
                "a splice inside a group has unbalanced delimiters; move them into the template or splice a balanced value",
            ],
        );
    }

    #[test]
    fn a_balanced_group_splices_inside_a_group() {
        let source = "\
use std::supermacro::raw::token_quote;
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, StreamList, TokenStream};

@supermacro
func nested(_input: Invocation) -> Outcome<Expr> {
  let parts = StreamList::new();
  parts.push(TokenStream::from_handle(token_quote(\"(1 + 2)\")));
  ok(Expansion::of(quote! { (#( #parts )*) * 1 }))
}

func main() -> i32 {
  nested!() as i32
}
";
        assert_eq!(runs("supermacro-quote-group-balanced", source), 3);
    }

    #[test]
    fn an_unbalanced_splice_at_the_top_level_combines_with_the_template() {
        // Outside a group the stream has no boundary to escape, so two holes may
        // supply an opener and a closer around the template's own tokens.
        let source = "\
use std::supermacro::raw::token_quote;
use std::supermacro::{ok, Expansion, Expr, Invocation, Outcome, TokenStream};

@supermacro
func pair(_input: Invocation) -> Outcome<Expr> {
  let open = TokenStream::from_handle(token_quote(\"(\"));
  let close = TokenStream::from_handle(token_quote(\")\"));
  ok(Expansion::of(quote! { #open 1 + 2 #close }))
}

func main() -> i32 {
  pair!() as i32
}
";
        assert_eq!(runs("supermacro-quote-top-level-balance", source), 3);
    }
}

mod panic {
    //! The `panic!`, `assert!`, `assert_eq!`, `assert_ne!`, `debug_assert!`,
    //! `unreachable!`, and `todo!` macros.
    //!
    //! Each case builds a real program and runs it, so the report, the process
    //! status, and the location the run prints are what a user sees. A failure
    //! must name the caller's line, never the template that built the call.

    use std::process::{Command, Output};

    use super::SourceFile;

    /// Builds `source` and returns what the program wrote when it ran.
    fn runs(name: &str, source: &str) -> Output {
        let file = SourceFile::new(name, source);
        let binary = file.path().with_extension("bin");
        let build = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("build")
            .arg(file.path())
            .arg("-o")
            .arg(&binary)
            .output()
            .expect("the compiler runs");
        assert!(
            build.status.success(),
            "{name}: the program did not build:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(&binary)
            .output()
            .expect("the built program runs");
        let _ = std::fs::remove_file(&binary);
        run
    }

    /// Requires `source` to fail the way `fragment` describes at `location`.
    fn fails(name: &str, source: &str, fragment: &str, location: &str) {
        let run = runs(name, source);
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert_eq!(
            run.status.code(),
            Some(101),
            "{name}: expected the panic status, got {:?}: {stderr}",
            run.status
        );
        assert!(
            stderr.contains(fragment),
            "{name}: expected {fragment:?} in: {stderr}"
        );
        assert!(
            stderr.contains(location),
            "{name}: expected the report at {location}, got: {stderr}"
        );
        assert!(
            !stderr.contains("/std/src/"),
            "{name}: the report named the library instead of the caller: {stderr}"
        );
    }

    /// Requires `source` to run and exit with `status`.
    fn exits(name: &str, source: &str, status: i32) {
        let run = runs(name, source);
        assert_eq!(
            run.status.code(),
            Some(status),
            "{name}: wrong status: {}",
            String::from_utf8_lossy(&run.stderr)
        );
    }

    #[test]
    fn assert_passes_and_reports_the_condition() {
        exits(
            "assert-pass",
            "func main() -> i32 {\n  assert!(1 < 2);\n  0\n}\n",
            0,
        );
        fails(
            "assert-fail",
            "func main() -> i32 {\n  let limit = 5;\n  assert!(limit > 9);\n  0\n}\n",
            "panic: assertion failed: limit > 9",
            ":3:3",
        );
    }

    #[test]
    fn assert_reports_the_custom_message() {
        fails(
            "assert-message",
            "func main() -> i32 {\n  let point = 4;\n  assert!(point > 5, \"point is {}\", point);\n  0\n}\n",
            "panic: point is 4",
            ":3:3",
        );
    }

    #[test]
    fn assert_eq_reports_both_values() {
        fails(
            "assert-eq",
            "func main() -> i32 {\n  let left = 1;\n  assert_eq!(left, 2);\n  0\n}\n",
            "assertion `left == right` failed\n  left: 1\n  right: 2",
            ":3:3",
        );
        exits(
            "assert-eq-pass",
            "func main() -> i32 {\n  assert_eq!(1 + 1, 2, \"addition\");\n  0\n}\n",
            0,
        );
    }

    #[test]
    fn assert_ne_reports_both_values() {
        fails(
            "assert-ne",
            "func main() -> i32 {\n  assert_ne!(7, 7);\n  0\n}\n",
            "assertion `left != right` failed\n  left: 7\n  right: 7",
            ":2:3",
        );
        exits(
            "assert-ne-pass",
            "func main() -> i32 {\n  assert_ne!(7, 8, \"distinct\");\n  0\n}\n",
            0,
        );
    }

    #[test]
    fn assert_eq_borrows_places_and_reads_temporaries_once() {
        fails(
            "assert-eq-place",
            "func main() -> i32 {\n  let mut count = 1;\n  assert_eq!(count, 2);\n  count = 3;\n  0\n}\n",
            "left: 1",
            ":3:3",
        );
        exits(
            "assert-eq-temporary",
            "func twice() -> i32 { 2 }\nfunc main() -> i32 {\n  assert_eq!(twice(), 2);\n  0\n}\n",
            0,
        );
    }

    #[test]
    fn panic_reports_the_message_and_the_bare_form() {
        fails(
            "panic-message",
            "func main() -> i32 {\n  panic!(\"the table has {} entries\", 3);\n  0\n}\n",
            "panic: the table has 3 entries",
            ":2:3",
        );
        fails(
            "panic-bare",
            "func main() -> i32 {\n  panic!();\n  0\n}\n",
            "panic: explicit panic",
            ":2:3",
        );
    }

    #[test]
    fn unreachable_and_todo_report_their_defaults() {
        fails(
            "unreachable-default",
            "func main() -> i32 {\n  unreachable!()\n}\n",
            "panic: internal error: entered unreachable code",
            ":2:3",
        );
        fails(
            "unreachable-message",
            "func main() -> i32 {\n  unreachable!(\"no arm matched {}\", 4)\n}\n",
            "panic: no arm matched 4",
            ":2:3",
        );
        fails(
            "todo-default",
            "func main() -> i32 {\n  todo!()\n}\n",
            "panic: not yet implemented",
            ":2:3",
        );
        fails(
            "todo-message",
            "func main() -> i32 {\n  todo!(\"the windowed encoder\")\n}\n",
            "panic: the windowed encoder",
            ":2:3",
        );
    }

    #[test]
    fn debug_assert_is_quiet_without_debug_assertions() {
        // `sealc` builds without debug assertions, so the check is compiled out
        // and the program keeps going; the condition still type-checks.
        exits(
            "debug-assert-off",
            "func main() -> i32 {\n  debug_assert!(1 > 2, \"off\");\n  debug_assert!(true);\n  0\n}\n",
            0,
        );
    }

    #[test]
    fn matches_decides_without_binding_the_caller() {
        exits(
            "matches-forms",
            "\
func main() -> i32 {
  let found = matches!(Option::Some(3), Option::Some(inner) if inner > 2);
  let any = matches!(Option::Some(3), Option::Some(_));
  let nothing: Option<i32> = Option::None;
  let none = matches!(nothing, Option::None);
  if found && any && none { 0 } else { 1 }
}
",
            0,
        );
    }
}

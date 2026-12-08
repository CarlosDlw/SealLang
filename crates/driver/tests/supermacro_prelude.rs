//! The macro authoring prelude at the declaration boundary.
//!
//! Each case compiles a real program against the shipped standard library. The
//! zero-import cases are the contract that motivated the slice: a macro
//! declaration must not need a `use` for the authoring surface. The ordinary
//! body case is the negative half of the same rule.

mod support;

use std::process::Command;

use support::{SourceFile, reject};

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
    let run = Command::new(&binary).output().unwrap_or_else(|error| {
        panic!(
            "{name}: the built program does not run: {error}; build stderr:\n{}",
            String::from_utf8_lossy(&build.stderr)
        )
    });
    let _ = std::fs::remove_file(&binary);
    run.status
        .code()
        .unwrap_or_else(|| panic!("{name}: the program exited by signal: {run:?}"))
}

#[test]
fn a_bang_macro_needs_no_imports() {
    let source = r#"
@supermacro
func answer(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  Outcome::Ok(Expansion::of(quote_text("42")))
}

func main() -> i32 {
  answer!() as i32
}
"#;
    assert_eq!(runs("prelude-zero-imports", source), 42);
}

#[test]
fn capability_modules_are_in_the_macro_prelude() {
    let source = r#"
@supermacro(capabilities(source, config, env))
func capability_modules(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  let _ = source::read("missing.sl");
  let _ = config::get("missing");
  let _ = env::get("MISSING");
  let _ = target::os();
  let _ = budget::remaining_steps();
  let _ = trace::event("prelude", "module");
  Outcome::Ok(Expansion::of(quote_text("42")))
}

func main() -> i32 {
  capability_modules!() as i32
}
"#;
    assert_eq!(runs("prelude-capability-modules", source), 42);
}

#[test]
fn a_fully_qualified_declaration_is_accepted() {
    let source = r#"
@supermacro
func answer(
  input: std::supermacro::Invocation,
) -> std::supermacro::Outcome<std::supermacro::Expr> {
  let _ = input;
  std::supermacro::Outcome::Ok(std::supermacro::Expansion::of(
    std::supermacro::quote::quote_text("42"),
  ))
}

func main() -> i32 {
  answer!() as i32
}
"#;
    assert_eq!(runs("prelude-qualified", source), 42);
}

#[test]
fn a_bang_macro_uses_the_declaration_surface_without_imports() {
    let source = r#"
@supermacro
func declaration_surface(input: Invocation) -> Outcome<Items> {
  let node = Node::decl(input.tokens());
  let target = decl_of(node);
  let list = items();
  let _ = list.push(target);
  let _view: Option<StructView> = Option::None;
  let _builder: Option<StructBuilder> = Option::None;
  let _visibility = Visibility::Private;
  let _layout: Option<Layout> = Option::None;
  let _config: Option<Config> = Option::None;
  Outcome::Ok(Expansion::of(list.to_tokens()))
}

declaration_surface!(func generated() -> i32 { 7 })

func main() -> i32 {
  generated()
}
"#;
    assert_eq!(runs("prelude-declaration-surface", source), 7);
}

#[test]
fn a_qualified_declaration_surface_resolves() {
    let source = r#"
@supermacro
func declaration_surface(
  input: std::supermacro::Invocation,
) -> std::supermacro::Outcome<std::supermacro::Items> {
  let node = std::supermacro::Node::decl(input.tokens());
  let target = std::supermacro::decl_of(node);
  let list = std::supermacro::items();
  let _ = list.push(target);
  let _layout: Option<std::supermacro::Layout> = Option::None;
  let _config: Option<std::supermacro::Config> = Option::None;
  let _resolved: Option<std::supermacro::ty::Ty> = Option::None;
  std::supermacro::Outcome::Ok(std::supermacro::Expansion::of(
    list.to_tokens(),
  ))
}

declaration_surface!(func generated() -> i32 { 7 })

func main() -> i32 {
  generated()
}
"#;
    assert_eq!(runs("prelude-qualified-declaration-surface", source), 7);
}

#[test]
fn the_reset_reproduction_builds_and_runs() {
    let source = r#"
@supermacro
func reset(input: Invocation) -> Outcome<Items> {
  let target = decl_of(Node::decl(input.tokens()));
  let list = items();
  let _ = list.push(target);
  Outcome::Ok(Expansion::of(list.to_tokens()))
}

reset!(func generated() -> i32 { 42 })

func main() -> i32 {
  generated()
}
"#;
    assert_eq!(runs("prelude-reset-reproduction", source), 42);
}

#[test]
fn an_ordinary_body_does_not_see_the_macro_prelude() {
    let source = r#"
func main() -> i32 {
  let _ = Expansion::of(quote_text("42"));
  0
}
"#;
    let output = reject(
        "prelude-ordinary-leak",
        source,
        "E2002",
        "cannot find type `Expansion` in this scope",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("prelude-zero-imports"),
        "the negative case borrowed the acceptance source"
    );
}

#[test]
fn an_ordinary_body_does_not_see_the_declaration_surface() {
    let source = r#"
func main() -> i32 {
  let _: Option<Decl> = Option::None;
  0
}
"#;
    reject(
        "prelude-ordinary-declaration-leak",
        source,
        "E2002",
        "cannot find type `Decl` in this scope",
    );
}

mod stdlib {
    use std::collections::BTreeSet;

    const SURFACE: &str = include_str!("../../../stdlib/std/src/supermacro.sl");
    const PRELUDE: &str = include_str!("../../../stdlib/std/src/supermacro/prelude.sl");

    /// Returns the public names a module re-exports from `supermacro`.
    fn reexported(source: &str) -> BTreeSet<&str> {
        source
            .lines()
            .filter_map(|line| {
                let path = line.trim().strip_prefix("public use ")?;
                let path = path.strip_suffix(';')?;
                let path = path.strip_prefix("supermacro::")?;
                let path = path.split(" as ").next()?;
                path.rsplit("::").next()
            })
            .collect()
    }

    #[test]
    fn the_macro_prelude_covers_every_public_surface_name() {
        let surface = reexported(SURFACE);
        let prelude = reexported(PRELUDE);
        let missing: Vec<_> = surface.difference(&prelude).copied().collect();
        assert!(
            missing.is_empty(),
            "the macro prelude is missing public surface names: {missing:?}"
        );
    }
}

mod outcome {
    use super::runs;
    use crate::support::SourceFile;

    /// Type-checks `source` and returns its success and rendered stderr.
    fn check(name: &str, source: &str) -> (bool, String) {
        let file = SourceFile::new(name, source);
        let output = file.check();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    #[test]
    fn the_associated_ok_matches_the_free_function() {
        let source = r#"
@supermacro
func with_free(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  ok(Expansion::of(quote_text("20")))
}

@supermacro
func with_associated(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  Outcome::ok(Expansion::of(quote_text("22")))
}

func main() -> i32 {
  with_free!() as i32 + with_associated!() as i32
}
"#;
        assert_eq!(runs("outcome-associated-ok", source), 42);
    }

    #[test]
    fn the_associated_failed_and_partial_match_the_free_functions() {
        let failed = r#"
@supermacro
func refuse(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  Outcome::failed("associated refusal")
}

func main() -> i32 {
  refuse!() as i32
}
"#;
        let (success, stderr) = check("outcome-associated-failed", failed);
        assert!(!success, "the associated refusal compiled: {stderr}");
        assert!(stderr.contains("associated refusal"), "{stderr}");

        let partial = r#"
@supermacro
func warn(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  Outcome::partial(expr(quote_text("42")), "associated warning")
}

func main() -> i32 {
  warn!() as i32
}
"#;
        let (success, stderr) = check("outcome-associated-partial", partial);
        assert!(success, "the associated warning did not compile: {stderr}");
        assert!(stderr.contains("associated warning"), "{stderr}");

        let free = r#"
@supermacro
func refuse(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  failed("free refusal")
}

func main() -> i32 {
  refuse!() as i32
}
"#;
        let (success, stderr) = check("outcome-free-failed", free);
        assert!(!success, "the free refusal compiled: {stderr}");
        assert!(stderr.contains("free refusal"), "{stderr}");
    }
}

mod expansion {
    use super::runs;

    #[test]
    fn every_mode_constructor_keeps_the_tokens() {
        let source = r#"
@supermacro
func as_expr(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  let statement = stmt(quote_text("let _ = 1;"));
  if statement.tokens().len() != 5 {
    return Outcome::failed("the statement constructor changed the tokens");
  }
  Outcome::ok(expr(quote_text("42")))
}

@supermacro
func as_ty(input: Invocation) -> Outcome<Ty> {
  let _ = input;
  Outcome::ok(ty(quote_text("i32")))
}

@supermacro
func as_pat(input: Invocation) -> Outcome<Pat> {
  let _ = input;
  Outcome::ok(pat(quote_text("1")))
}

@supermacro
func as_stmt(input: Invocation) -> Outcome<Stmt> {
  let _ = input;
  Outcome::ok(stmt(quote_text("let _ = 1;")))
}

@supermacro
func as_item(input: Invocation) -> Outcome<Item> {
  let _ = input;
  let name = call_ident("from_item", 0).to_stream();
  let declaration = quote_join(
    quote_join(quote_text("func "), name),
    quote_text("() -> i32 { 5 }"),
  );
  Outcome::ok(item(declaration))
}

@supermacro
func as_items(input: Invocation) -> Outcome<Items> {
  let _ = input;
  let name = call_ident("from_items", 0).to_stream();
  let declaration = quote_join(
    quote_join(quote_text("func "), name),
    quote_text("() -> i32 { 4 }"),
  );
  let list = items();
  let _ = list.push(decl_of(Node::decl(declaration)));
  Outcome::ok(Expansion::items(list))
}

@supermacro
func as_raw(input: Invocation) -> Outcome<Tokens> {
  Outcome::ok(raw(input.tokens()))
}

as_item!(1)
as_items!(1)
as_raw!(func from_raw() -> i32 { 7 })

func main() -> i32 {
  let _: as_ty!(i32) = 1;
  {
    as_stmt!(1)
  };
  match 1 {
    as_pat!(1) => {}
    _ => {}
  }
  as_expr!(1) + from_item() + from_items() + from_raw() + as_raw!(6) as i32
}
"#;
        assert_eq!(runs("expansion-mode-constructors", source), 64);
    }

    #[test]
    fn items_preserves_declaration_order() {
        let source = r#"
@supermacro
func two_items(input: Invocation) -> Outcome<Items> {
  let _ = input;
  let first_name = call_ident("first", 0).to_stream();
  let second_name = call_ident("second", 0).to_stream();
  let first = quote_join(
    quote_join(quote_text("func "), first_name),
    quote_text("() -> i32 { 1 }"),
  );
  let second = quote_join(
    quote_join(quote_text("func "), second_name),
    quote_text("() -> i32 { 2 }"),
  );
  let list = items();
  let _ = list.push(decl_of(Node::decl(first)));
  let _ = list.push(decl_of(Node::decl(second)));
  Outcome::ok(list.to_expansion())
}

two_items!()

func main() -> i32 {
  first() * 10 + second()
}
"#;
        assert_eq!(runs("expansion-items-order", source), 12);
    }

    #[test]
    fn the_primitive_constructor_still_works() {
        let source = r#"
@supermacro
func answer(input: Invocation) -> Outcome<Expr> {
  let _ = input;
  Outcome::ok(Expansion::of(quote_text("42")))
}

func main() -> i32 {
  answer!() as i32
}
"#;
        assert_eq!(runs("expansion-primitive", source), 42);
    }
}

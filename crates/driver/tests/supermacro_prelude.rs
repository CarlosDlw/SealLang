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

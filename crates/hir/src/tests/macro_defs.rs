//! Definition compilation: the host seam, the macro namespace, and the value
//! rejection.
//!
//! A macro definition is compiled between the header phase and the rest of
//! lowering, so these tests drive [`crate::PackageHeaders`] with a host that
//! records what it was asked for. The recording host is a stub on purpose: what
//! is under test is the front end's half of the seam, not the type checker.

use seal_def::{DefId, DefKind};

use crate::tests::support::Fixture;
use crate::{
    BodyId, DefinitionOutcome, EmptyHost, ExprKind, Hir, MacroDefId, MacroDefinition, MacroHost,
    Namespace, Res,
};

/// The types the definition contract names, so the fixtures report nothing else.
const TYPES: &str = "\
public struct Outcome<T> { value: T }
public struct Expr { a: u64 }
public struct Invocation { a: u64 }
";

/// One definition the host was asked to compile.
#[derive(Clone, Debug)]
struct Requested {
    id: MacroDefId,
    owner: DefId,
    body: BodyId,
}

/// A host that records every request and answers with `compiled`.
struct Recording {
    compiled: bool,
    requests: Vec<Requested>,
}

impl Recording {
    fn new(compiled: bool) -> Self {
        Self {
            compiled,
            requests: Vec::new(),
        }
    }
}

impl MacroHost for Recording {
    fn compile_definition(&mut self, request: MacroDefinition<'_>) -> DefinitionOutcome {
        self.requests.push(Requested {
            id: request.id,
            owner: request.owner,
            body: request.body,
        });
        if self.compiled {
            DefinitionOutcome::Compiled
        } else {
            DefinitionOutcome::Failed
        }
    }

    fn expand(&mut self, _request: crate::ExpansionRequest<'_>) -> Option<crate::Expansion> {
        None
    }
}

/// A definition and a call to it, so `host` is asked for the unit.
///
/// A definition compiles when an invocation reaches it, so a fixture without a
/// call exercises the declaration path and never the seam.
const INVOKED: &str = "@supermacro\n\
                      func count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n\
                      func main() { let _ = count!(1); }\n";

/// Lowers `source`, asking `host` to compile its definitions.
fn lower_hosted(source: &str, host: &mut dyn MacroHost) -> Hir {
    let source = format!("{TYPES}{source}");
    let fixture = Fixture::package(&[("main.sl", &source)]);
    let (plan, asts) = fixture.package_plan(&[]);
    let headers = crate::lower_package_headers(
        &plan,
        &asts,
        fixture.dcx(),
        fixture.interner(),
        seal_ty::CAbiProperties::default(),
    );
    headers.finish_with(host)
}

/// Lowers the fixture's package with `host`.
fn lower_with(fixture: &Fixture, host: &mut dyn MacroHost) -> Hir {
    let (plan, asts) = fixture.package_plan(&[]);
    let headers = crate::lower_package_headers(
        &plan,
        &asts,
        fixture.dcx(),
        fixture.interner(),
        seal_ty::CAbiProperties::default(),
    );
    headers.finish_with(host)
}

/// Lowers `source` without a macro runtime.
fn lower(source: &str) -> (Fixture, Hir) {
    let mut source = source.to_owned();
    source.insert_str(0, TYPES);
    let fixture = Fixture::package(&[("main.sl", &source)]);
    let hir = fixture.lower_package();
    (fixture, hir)
}

/// Returns the user function called `name`.
///
/// The compiler-owned `Iterator` trait also declares methods named `count`
/// and `last`, so the lookup names the declaration kind it wants.
fn definition(fixture: &Fixture, hir: &Hir, name: &str) -> DefId {
    let symbol = fixture.interner().intern(name);
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == DefKind::Function && data.name == symbol)
        .map(|(definition, _)| definition)
        .expect("the fixture declares the definition")
}

#[test]
fn a_definition_produces_a_macro_def() {
    let mut host = Recording::new(true);
    let hir = lower_hosted(INVOKED, &mut host);
    assert_eq!(host.requests.len(), 1, "one call, one request");
    let request = &host.requests[0];
    assert_eq!(
        hir.supermacro_def(request.owner),
        Some(request.id),
        "the compiled definition is published under its handle"
    );
    assert_eq!(
        request.body,
        hir.body_id_of(request.owner).expect("the body is lowered"),
        "the host compiles the body the tree lowered"
    );
}

#[test]
fn a_definition_nobody_invokes_is_not_compiled() {
    // The hosted library declares the macro API in twenty definitions. A file
    // that calls none of them compiles none of them, and still gets every body
    // lowered so the ordinary checker reports what it holds.
    let mut host = Recording::new(true);
    let source = "@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n";
    let hir = lower_hosted(source, &mut host);
    assert!(
        host.requests.is_empty(),
        "a definition without a caller costs no compilation: {:?}",
        host.requests
    );
    let owner = hir
        .definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == seal_def::DefKind::Function)
        .map(|(definition, _)| definition)
        .expect("the fixture declares the definition");
    assert!(
        hir.body_id_of(owner).is_some(),
        "the body is lowered even though the unit was not compiled"
    );
    assert_eq!(
        hir.supermacro_def(owner),
        None,
        "nothing published a handle"
    );
}

#[test]
fn a_definition_that_fails_to_compile_has_no_handle() {
    let mut host = Recording::new(false);
    let hir = lower_hosted(INVOKED, &mut host);
    let owner = host.requests[0].owner;
    assert!(hir.is_supermacro(owner), "the declaration is still a macro");
    assert_eq!(
        hir.supermacro_def(owner),
        None,
        "a failed compilation leaves no handle, so the call reports the definition's diagnostic"
    );
}

#[test]
fn the_empty_host_keeps_finish_working() {
    let (fixture, hir) =
        lower("@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n");
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let owner = definition(&fixture, &hir, "count");
    assert!(hir.is_supermacro(owner));
    assert_eq!(hir.supermacro_def(owner), None);
    let mut empty = EmptyHost;
    assert_eq!(
        empty.compile_definition(MacroDefinition {
            id: MacroDefId::new(0),
            owner,
            body: hir.body_id_of(owner).expect("the body is lowered"),
            hir: &hir,
            spec: hir.supermacro_spec(owner).expect("the contract is stored"),
        }),
        DefinitionOutcome::Failed,
    );
}

#[test]
fn the_macro_def_carries_mode_and_form() {
    let mut host = Recording::new(true);
    let hir = lower_hosted(INVOKED, &mut host);
    let owner = host.requests[0].owner;
    let mode = hir.supermacro_mode(owner).expect("the mode is recorded");
    assert!(mode.index() != 0, "the mode names a grammar");
}

#[test]
fn a_definition_is_in_the_macro_namespace() {
    let (fixture, hir) =
        lower("@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n");
    let owner = definition(&fixture, &hir, "count");
    let module = hir.module_of_def(owner);
    let scope = hir.module_scope(module).expect("the module has a scope");
    assert_eq!(
        scope.get(Namespace::Macro, hir.definitions().name(owner)),
        Some(owner),
        "a macro definition is published where a call looks for a macro"
    );
}

#[test]
fn a_supermacro_invocation_is_recorded() {
    let (fixture, mut hir) =
        lower("@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n");
    let owner = definition(&fixture, &hir, "count");
    let module = hir.module_of_def(owner);
    let span = hir.definitions().get(owner).name_span;
    let emitted = seal_lexer::Token::new(seal_lexer::TokenKind::Plus, span, false);
    hir.push_supermacro_expansion(std::sync::Arc::new(crate::SupermacroExpansion {
        definition: owner,
        form: crate::ExpansionForm::Bang,
        mode: crate::ExpansionMode::Expr,
        position: crate::InvocationPosition::Expr,
        call_span: span,
        call_path: span,
        module,
        depth: 0,
        // The fixture is not part of a chain, so it names the empty identity.
        chain: 0,
        context: seal_symbol::SyntaxContextId::ROOT,
        arguments: seal_hash::Fingerprint::default(),
        target: seal_hash::Fingerprint::default(),
        output: seal_hash::Fingerprint::default(),
        query_fingerprint: seal_hash::Fingerprint::default(),
        grants: vec!["lex"],
        api: 1,
        step_limit: 10_000_000,
        heap_limit: 64 * 1024 * 1024,
        reads: Vec::new(),
        cost: crate::ExpansionCost {
            steps: 3,
            tokens: 1,
            host_calls: 0,
            expansions: 1,
        },
        diagnostics: 0,
        parallel_safe: true,
        tokens: std::sync::Arc::from([emitted]),
        provenance: std::sync::Arc::from([crate::Provenance {
            token: 0,
            origin: crate::ExpansionOrigin::Source(span),
        }]),
        failed: false,
    }));
    let records = hir.supermacro_expansions();
    assert_eq!(records.len(), 1, "one invocation, one record");
    assert_eq!(records[0].definition, owner);
    assert_eq!(records[0].module, module);
    assert_eq!(records[0].form, crate::ExpansionForm::Bang);
    assert_eq!(records[0].cost.steps, 3);
    assert_eq!(
        records[0].printed(&seal_symbol::Interner::new()).trim(),
        "+",
        "the record keeps the stream its printout is made of"
    );
    assert_eq!(
        records[0].provenance[0].origin,
        crate::ExpansionOrigin::Source(span),
        "a record says where its token came from"
    );
    assert!(!records[0].failed);
}

#[test]
fn a_duplicate_definition_is_e2001() {
    let (fixture, _) = lower(
        "@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n\
         @supermacro\nfunc count(second: Invocation) -> Outcome<Expr> { let _ = second; }\n",
    );
    fixture.expect("E2001", "the macro `count` is defined twice");
}

#[test]
fn a_declarative_macro_with_the_same_name_is_e2001() {
    let (fixture, _) = lower(
        "macro count -> expr { ($value:expr) => $value }\n\
         @supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n",
    );
    fixture.expect("E2001", "the macro `count` is defined twice");
}

#[test]
fn a_value_use_is_e2314() {
    let (fixture, _) = lower(
        "@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n\
         func main() { let maker = count; let _ = maker; }\n",
    );
    fixture.expect("E2314", "is a macro, not a function");
}

#[test]
fn a_function_pointer_to_a_definition_is_e2314() {
    let (fixture, _) = lower(
        "@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n\
         func main() { let maker: func(Invocation) -> Outcome<Expr> = count; let _ = maker; }\n",
    );
    fixture.expect("E2314", "is a macro, not a function");
}

/// A host that names one body it needs once, then compiles.
struct Needy {
    needs: DefId,
    asked: bool,
    requests: Vec<Requested>,
}

impl MacroHost for Needy {
    fn compile_definition(&mut self, request: MacroDefinition<'_>) -> DefinitionOutcome {
        self.requests.push(Requested {
            id: request.id,
            owner: request.owner,
            body: request.body,
        });
        if self.asked {
            return DefinitionOutcome::Compiled;
        }
        self.asked = true;
        DefinitionOutcome::NeedsBodies(vec![self.needs])
    }

    fn expand(&mut self, _request: crate::ExpansionRequest<'_>) -> Option<crate::Expansion> {
        None
    }
}

#[test]
fn a_host_that_names_a_body_gets_it_before_the_second_attempt() {
    // A definition's unit is discovered by the host, which cannot lower bodies:
    // it names the missing callee and the pass lowers it before asking again.
    let source = format!(
        "{TYPES}public func helper() -> u64 {{ 1 }}\n\
         @supermacro\nfunc count(input: Invocation) -> Outcome<Expr> {{ let _ = input; helper() }}\n\
         func main() {{ let _ = count!(1); }}\n"
    );
    let fixture = Fixture::package(&[("main.sl", &source)]);
    // The first pass has no runtime, so it only publishes the declarations; it
    // gives the test the helper's handle.
    let mut empty = EmptyHost;
    let hir = lower_with(&fixture, &mut empty);
    let helper = definition(&fixture, &hir, "helper");
    drop(hir);

    let mut host = Needy {
        needs: helper,
        asked: false,
        requests: Vec::new(),
    };
    let hir = lower_with(&fixture, &mut host);
    assert_eq!(
        host.requests.len(),
        2,
        "the pass asked again after lowering"
    );
    assert_eq!(
        host.requests[0].body, host.requests[1].body,
        "both attempts compile the definition's own body"
    );
    assert!(
        hir.body_id_of(helper).is_some(),
        "the named body was lowered"
    );
    assert_eq!(
        hir.supermacro_def(host.requests[0].owner),
        Some(host.requests[0].id),
        "the definition is published once its unit is complete"
    );
}

#[test]
fn a_macro_body_that_calls_itself_is_e2315() {
    let (fixture, _) = lower(
        "@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> {\n\
           let _ = input;\n\
           count!(1)\n\
         }\n",
    );
    fixture.expect("E2315", "expands to a call to itself");
}

#[test]
fn a_macro_body_may_call_another_macro() {
    // The body of a macro is ordinary Seal code, so a declarative macro expands
    // inside it exactly as it does anywhere else. This is what keeps the two
    // engines one system: the composed call has no special case.
    let (fixture, hir) = lower(
        "macro twice -> expr { ($value:expr) => $value + $value }\n\
         @supermacro\nfunc count(input: Invocation) -> Outcome<Expr> {\n\
           let _ = input;\n\
           twice!(1)\n\
         }\n",
    );
    assert_eq!(fixture.codes(), Vec::<String>::new());
    let expansions = hir.expansions();
    assert_eq!(
        expansions.len(),
        1,
        "the inner call expanded: {expansions:?}"
    );
}

#[test]
fn a_rejected_declaration_is_not_a_macro() {
    // Two parameters break the contract, so the declaration is an ordinary
    // function: it is not published, not compiled, and not a value error either.
    let (fixture, hir) = lower(
        "@supermacro\nfunc bad(first: Invocation, second: Invocation) -> Outcome<Expr> {\n\
           let _ = first;\n  let _ = second;\n}\n",
    );
    let owner = definition(&fixture, &hir, "bad");
    assert!(!hir.is_supermacro(owner));
}

/// A fixture with the standard library's supermacro prelude and one user package.
fn prelude_fixture(user: &str) -> Fixture {
    use crate::tests::support::PackageSpec;
    let std_root = "module supermacro;";
    let std_prelude = "module supermacro::prelude;\n\npublic func reveal() -> u64 { 7 }";
    let specs = [
        PackageSpec {
            name: "std",
            files: &[("supermacro.sl", std_root), ("prelude.sl", std_prelude)],
            exposed: &["supermacro::prelude"],
            dependencies: &[],
        },
        PackageSpec {
            name: "main",
            files: &[("main.sl", user)],
            exposed: &[],
            dependencies: &[("std", 0)],
        },
    ];
    Fixture::from_packages(&specs).stdlib(0)
}

#[test]
fn a_macro_body_sees_std_supermacro_prelude() {
    let source = format!(
        "{TYPES}@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> {{\n\
           let _ = input;\n  let value = reveal();\n  let _ = value;\n}}\n"
    );
    let fixture = prelude_fixture(&source);
    let _ = fixture.lower_packages();
    assert_eq!(fixture.codes(), Vec::<String>::new());
}

#[test]
fn a_macro_signature_sees_the_same_prelude_as_its_body() {
    use crate::tests::support::PackageSpec;
    let std_prelude = "module supermacro::prelude;\n\
        public struct Invocation { a: u64 }\n\
        public struct Outcome<T> { value: T }\n\
        public struct Expr { a: u64 }\n\
        public func reveal() -> u64 { 7 }";
    let specs = [
        PackageSpec {
            name: "std",
            files: &[
                ("supermacro.sl", "module supermacro;"),
                ("prelude.sl", std_prelude),
            ],
            exposed: &["supermacro::prelude"],
            dependencies: &[],
        },
        PackageSpec {
            name: "main",
            files: &[(
                "main.sl",
                "@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> {\n  let _ = input;\n  let _ = reveal();\n}\n",
            )],
            exposed: &[],
            dependencies: &[("std", 0)],
        },
    ];
    let fixture = Fixture::from_packages(&specs).stdlib(0);
    let _ = fixture.lower_packages();
    assert_eq!(fixture.codes(), Vec::<String>::new());
}

#[test]
fn a_macro_helper_does_not_see_the_macro_prelude() {
    let source = "@macro_helper\nfunc helper() -> u64 { reveal() }\n";
    let fixture = prelude_fixture(source);
    let _ = fixture.lower_packages();
    assert!(
        fixture.codes().iter().any(|code| code == "E2002"),
        "a helper is ordinary code: {:?}",
        fixture.codes()
    );
}

#[test]
fn a_rejected_contract_still_gets_the_prelude() {
    // The mode is wrong, so the declaration is not a macro, but the author is
    // still writing one: the prelude must resolve instead of cascading into
    // unknown-name errors.
    let source = format!(
        "{TYPES}@supermacro\nfunc count(input: Invocation) -> Expr {{\n\
           let _ = input;\n  let _ = reveal();\n}}\n"
    );
    let fixture = prelude_fixture(&source);
    let _ = fixture.lower_packages();
    assert!(
        !fixture.codes().iter().any(|code| code == "E2002"),
        "the prelude stays installed for a rejected contract: {:?}",
        fixture.diagnostics()
    );
}

#[test]
fn a_missing_standard_library_has_no_macro_prelude() {
    let fixture = Fixture::new(
        "@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = reveal(); }\n",
    );
    let _ = fixture.lower();
    assert!(
        fixture.codes().iter().any(|code| code == "E2002"),
        "without the standard library there is no prelude: {:?}",
        fixture.codes()
    );
}

#[test]
fn an_ordinary_body_does_not() {
    let source = format!("{TYPES}func main() {{ let value = reveal(); let _ = value; }}\n");
    let fixture = prelude_fixture(&source);
    let _ = fixture.lower_packages();
    assert!(
        !fixture.codes().is_empty(),
        "the prelude belongs to macro bodies only"
    );
}

#[test]
fn an_explicit_import_shadows_the_prelude() {
    // The prelude is the last place a name is looked up, so an import wins and
    // the type annotation proves which definition the call used.
    let source = format!(
        "{TYPES}func reveal() -> bool {{ true }}\n\
         @supermacro\nfunc count(input: Invocation) -> Outcome<Expr> {{\n\
           let _ = input;\n  let value: bool = reveal();\n  let _ = value;\n}}\n"
    );
    let fixture = prelude_fixture(&source);
    let _ = fixture.lower_packages();
    assert_eq!(fixture.codes(), Vec::<String>::new());
}

#[test]
fn the_macro_prelude_shadows_the_package_prelude() {
    // Both preludes declare `reveal`, with different return types. The macro
    // prelude wins, so the annotation stays `u64`.
    let source = format!(
        "{TYPES}@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> {{\n\
           let _ = input;\n  let value: u64 = reveal();\n  let _ = value;\n}}\n"
    );
    let fixture = {
        use crate::tests::support::PackageSpec;
        let specs = [
            PackageSpec {
                name: "std",
                files: &[
                    ("supermacro.sl", "module supermacro;"),
                    (
                        "prelude.sl",
                        "module supermacro::prelude;\n\npublic func reveal() -> u64 { 7 }",
                    ),
                ],
                exposed: &["supermacro::prelude"],
                dependencies: &[],
            },
            PackageSpec {
                name: "main",
                files: &[
                    ("main.sl", source.as_str()),
                    (
                        "app_prelude.sl",
                        "module app_prelude;\n\ninternal func reveal() -> bool { true }",
                    ),
                ],
                exposed: &[],
                dependencies: &[("std", 0)],
            },
        ];
        Fixture::from_packages(&specs).stdlib(0)
    };
    let _ = fixture.lower_packages_with_prelude(1, 1, "app_prelude");
    assert_eq!(fixture.codes(), Vec::<String>::new());
}

#[test]
fn a_definition_in_another_package_is_visible_when_imported() {
    let std_source = format!(
        "{TYPES}@supermacro\npublic func count(input: Invocation) -> Outcome<Expr> {{\n\
           let _ = input;\n}}\n"
    );
    let user = format!("public use std::count;\n{TYPES}");
    let fixture = {
        use crate::tests::support::PackageSpec;
        let specs = [
            PackageSpec {
                name: "std",
                files: &[("std.sl", &std_source)],
                exposed: &[],
                dependencies: &[],
            },
            PackageSpec {
                name: "main",
                files: &[("main.sl", &user)],
                exposed: &[],
                dependencies: &[("std", 0)],
            },
        ];
        Fixture::from_packages(&specs).stdlib(0)
    };
    let _ = fixture.lower_packages();
    assert_eq!(fixture.codes(), Vec::<String>::new());
}

#[test]
fn a_flinched_body_is_not_lowered_twice() {
    // The host asks for a definition's body, and the finishing pass asks for
    // every body: the second request must find the first lowering instead of
    // building a second one.
    let mut host = Recording::new(true);
    let hir = lower_hosted(
        "@supermacro\nfunc count(input: Invocation) -> Outcome<Expr> { let _ = input; }\n\
         func helper() -> u64 { 1 }\n",
        &mut host,
    );
    assert_eq!(
        hir.bodies().len(),
        2 + 5,
        "one body per function, plus the five compiler-owned iterator defaults"
    );
}

#[test]
fn a_qualified_call_resolves() {
    // The module declaration has to come first, so the contract types are written
    // inside the module instead of being prepended.
    let known = format!(
        "module app;\n{TYPES}\
         @supermacro\npublic func other(input: Invocation) -> Outcome<Expr> {{ let _ = input; }}\n\
         @supermacro\npublic func count(input: Invocation) -> Outcome<Expr> {{ let _ = input; app::other!(1); }}\n"
    );
    let fixture = Fixture::package(&[("app.sl", &known)]);
    let _ = fixture.lower_package_exposing(&["app"]);
    assert_eq!(
        fixture.codes(),
        Vec::<String>::new(),
        "a qualified call reaches the definition it names"
    );
    let unknown = known.replace("app::other!", "app::missing!");
    let fixture = Fixture::package(&[("app.sl", &unknown)]);
    let _ = fixture.lower_package_exposing(&["app"]);
    assert!(
        !fixture.codes().is_empty(),
        "an unknown qualified name is still reported"
    );
}

/// A host that counts every compiled definition and produces no expansion.
struct Counting {
    compiled: Vec<DefId>,
}

impl Counting {
    fn new() -> Self {
        Self {
            compiled: Vec::new(),
        }
    }
}

impl MacroHost for Counting {
    fn compile_definition(&mut self, request: MacroDefinition<'_>) -> DefinitionOutcome {
        self.compiled.push(request.owner);
        DefinitionOutcome::Compiled
    }

    fn expand(&mut self, _request: crate::ExpansionRequest<'_>) -> Option<crate::Expansion> {
        None
    }
}

/// A host that asks for one helper body before compiling a definition.
struct NeedsHelper {
    helper: DefId,
    asked: bool,
}

impl MacroHost for NeedsHelper {
    fn compile_definition(&mut self, _request: MacroDefinition<'_>) -> DefinitionOutcome {
        if self.asked {
            return DefinitionOutcome::Compiled;
        }
        self.asked = true;
        DefinitionOutcome::NeedsBodies(vec![self.helper])
    }

    fn expand(&mut self, _request: crate::ExpansionRequest<'_>) -> Option<crate::Expansion> {
        None
    }
}

#[test]
fn a_macro_helper_body_does_not_capture_its_caller_locals() {
    let source = format!(
        "{TYPES}\
         @supermacro\n\
         func trigger(input: Invocation) -> Outcome<Expr> {{ let _ = input; }}\n\
         @macro_helper\n\
         func helper() -> u64 {{ message() }}\n\
         @macro_helper\n\
         func message() -> u64 {{ 7 }}\n\
         func main() -> u64 {{\n\
             let message = 1u64;\n\
             let _ = trigger!(1);\n\
             message\n\
         }}\n"
    );
    let fixture = Fixture::package(&[("main.sl", &source)]);
    let (plan, asts) = fixture.package_plan(&[]);
    let asts: Vec<_> = asts
        .into_iter()
        .map(|(file, ast)| (file, std::sync::Arc::new(ast)))
        .collect();
    let dcx = fixture.snapshot_dcx();
    let mut header_host = EmptyHost;
    let snapshot = crate::lower_package_header_snapshot(
        &plan,
        &asts,
        std::sync::Arc::clone(&dcx),
        fixture.shared_interner(),
        seal_ty::TyCtxt::with_c_abi(seal_ty::CAbiProperties::default()),
        &mut header_host,
    )
    .expect("the shared pass freezes into a snapshot");
    let main = definition(&fixture, snapshot.hir(), "main");
    let helper = definition(&fixture, snapshot.hir(), "helper");
    let message = definition(&fixture, snapshot.hir(), "message");
    let mut body_host = NeedsHelper {
        helper,
        asked: false,
    };
    let lowered = snapshot
        .lower_body_from_header(main, &dcx, &mut body_host)
        .expect("the snapshot lowers the body");
    assert!(
        body_host.asked,
        "the host asks for the helper body while lowering the caller"
    );
    let helper_body = lowered
        .hir
        .body_id_of(helper)
        .expect("the requested helper body is lowered");
    let body = lowered.hir.body(helper_body);
    let mut resolved = None;
    for expression in body.exprs().iter() {
        let ExprKind::Path { res, .. } = &expression.kind else {
            continue;
        };
        assert!(
            !matches!(res, Res::Local(_)),
            "the helper body must not resolve a caller local: {res:?}"
        );
        if let Res::Function(function) = res {
            resolved = Some(*function);
        }
    }
    assert_eq!(
        resolved,
        Some(message),
        "the helper call resolves its own module function"
    );
}

#[test]
fn a_body_pass_against_a_snapshot_recompiles_definitions_on_its_own_host() {
    let source = format!(
        "{TYPES}\
         @supermacro\nfunc list(input: Invocation) -> Outcome<Items> {{ let _ = input; }}\
         @supermacro\nfunc value(input: Invocation) -> Outcome<Expr> {{ let _ = input; }}\
         list!();\n\
         func main() {{ let _ = value!(1); }}\n"
    );
    let fixture = Fixture::package(&[("main.sl", &source)]);
    let (plan, asts) = fixture.package_plan(&[]);
    let asts: Vec<_> = asts
        .into_iter()
        .map(|(file, ast)| (file, std::sync::Arc::new(ast)))
        .collect();
    let dcx = fixture.snapshot_dcx();
    let mut header_host = Counting::new();
    let snapshot = crate::lower_package_header_snapshot(
        &plan,
        &asts,
        std::sync::Arc::clone(&dcx),
        fixture.shared_interner(),
        seal_ty::TyCtxt::with_c_abi(seal_ty::CAbiProperties::default()),
        &mut header_host,
    )
    .expect("the shared pass freezes into a snapshot");
    assert!(
        !header_host.compiled.is_empty(),
        "the header item call compiles the definitions"
    );
    let main = definition(&fixture, snapshot.hir(), "main");
    let mut body_host = Counting::new();
    let lowered = snapshot
        .lower_body_from_header(main, &dcx, &mut body_host)
        .expect("the snapshot lowers the body");
    assert!(
        !body_host.compiled.is_empty(),
        "the body pass compiles the definitions its host runs"
    );
    assert!(lowered.hir.body_id_of(main).is_some());
}

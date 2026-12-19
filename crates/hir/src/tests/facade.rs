//! The header/body facade.
//!
//! The header phase produces every declaration, signature, type, and module
//! table of a package without lowering a body, and the body phase lowers one
//! owner at a time into the same tree. These tests fix the contract: what the
//! header holds, that an on-demand body equals the batch body node for node,
//! which owners cannot be lowered alone, and that the batch path keeps the body
//! order the driver keys its cache by.

mod render;

use std::sync::Arc;

use seal_def::{DefId, DefKind};
use seal_ty::{CAbiProperties, TyCtxt};

use crate::tests::support::Fixture;
use crate::{Body, ExprKind, Hir, StmtKind};

use render::Rendering;

const ROOT: &str = "use api::helper;\n\
                    use api::unused;\n\
                    \n\
                    const LIMIT: i32 = 3;\n\
                    static mut COUNTER: i32 = 0;\n\
                    \n\
                    struct Point { x: i32 }\n\
                    \n\
                    trait Greeting {\n\
                        func name(self: *Self) -> i32 { 1 }\n\
                        func area(self: *Self) -> i32;\n\
                    }\n\
                    \n\
                    extern \"c\" {\n\
                        func puts();\n\
                    }\n\
                    \n\
                    func with_closure(value: i32) -> i32 {\n\
                        let plus = |offset: i32| value + offset;\n\
                        plus(1)\n\
                    }\n\
                    \n\
                    func with_local_static() -> i32 {\n\
                        static LOCAL: i32 = 1;\n\
                        let inner = LOCAL;\n\
                        inner\n\
                    }\n\
                    \n\
                    func uses_import() -> i32 { helper() }\n\
                    \n\
                    func main() { }\n";

const API: &str = "module api;\n\
                   \n\
                   public func helper() -> i32 { 1 }\n\
                   \n\
                   public func unused() -> i32 { 2 }\n";

fn package() -> Fixture {
    Fixture::package(&[("main.sl", ROOT), ("api.sl", API)])
}

fn def_named(fixture: &Fixture, hir: &Hir, kind: DefKind, name: &str) -> DefId {
    hir.definitions()
        .iter_enumerated()
        .find(|(_, data)| data.kind == kind && fixture.symbol(data.name) == name)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no {kind:?} named `{name}`"))
}

fn closure_def(body: &Body) -> DefId {
    body.exprs()
        .iter()
        .find_map(|expr| match &expr.kind {
            ExprKind::Closure { closure, .. } => Some(*closure),
            _ => None,
        })
        .expect("the body stores a closure")
}

fn local_static_def(body: &Body) -> DefId {
    body.stmts()
        .iter()
        .find_map(|stmt| match stmt.kind {
            StmtKind::Static { def } => Some(def),
            _ => None,
        })
        .expect("the body declares a static")
}

#[test]
fn the_header_phase_holds_declarations_and_no_bodies() {
    let fixture = package();
    let (plan, asts) = fixture.package_plan(&[]);
    let headers = crate::lower_package_headers(
        &plan,
        &asts,
        &fixture.dcx,
        &fixture.interner,
        CAbiProperties::default(),
    );

    let hir = headers.hir();
    assert!(hir.bodies().is_empty(), "the header phase lowers no body");
    let main = def_named(&fixture, hir, DefKind::Function, "main");
    assert!(hir.body_id_of(main).is_none());
    assert!(
        hir.module_scopes().count() > 0,
        "the declarations of each module are installed"
    );
    assert!(
        hir.imports(fixture.file_id()).is_some(),
        "the import table of each file is installed"
    );
    assert!(
        hir.api().items().is_empty(),
        "the API table is validated together with the bodies"
    );
    assert!(
        !fixture
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message().contains("never used")),
        "an unused import is reported only when every body is lowered"
    );
}

#[test]
fn an_on_demand_body_matches_the_batch_body() {
    let fixture = package();
    let batch = fixture.lower_package();

    let (plan, asts) = fixture.package_plan(&[]);
    let mut headers = crate::lower_package_headers(
        &plan,
        &asts,
        &fixture.dcx,
        &fixture.interner,
        CAbiProperties::default(),
    );

    let requests = [
        ("main", DefKind::Function),
        ("uses_import", DefKind::Function),
        ("with_local_static", DefKind::Function),
        ("with_closure", DefKind::Function),
        ("LIMIT", DefKind::Const),
        ("COUNTER", DefKind::Static),
        ("name", DefKind::TraitMethod),
    ];
    let owners: Vec<(&str, DefId)> = requests
        .iter()
        .map(|(name, kind)| (*name, def_named(&fixture, headers.hir(), *kind, name)))
        .collect();

    // Reverse declaration order: nothing in the body phase may depend on the
    // order the batch path lowers bodies in.
    for (name, owner) in owners.iter().rev() {
        let lowered = headers
            .lower_body(*owner)
            .unwrap_or_else(|| panic!("`{name}` has an independent body"));
        let on_demand = Rendering::new(&fixture, headers.hir()).body(headers.hir().body(lowered));
        let batch_body = batch
            .body_of(*owner)
            .unwrap_or_else(|| panic!("the batch lowers `{name}`"));
        let batch_rendering = Rendering::new(&fixture, &batch).body(batch_body);
        assert!(
            batch_rendering.starts_with("body "),
            "the rendering covers the body of `{name}`: {batch_rendering}"
        );
        if !batch_body.exprs().is_empty() {
            assert!(
                batch_rendering.contains("expr#"),
                "the rendering covers the expressions of `{name}`: {batch_rendering}"
            );
        }
        if *name == "with_closure" {
            assert!(
                batch_rendering.contains("Closure(")
                    && batch_rendering.contains("captures=[field="),
                "the rendering covers the closure: {batch_rendering}"
            );
        }
        if matches!(*name, "LIMIT" | "name") {
            assert!(
                batch_rendering.contains("ret=i32"),
                "the declared type is rendered as text: {batch_rendering}"
            );
        }
        assert_eq!(on_demand, batch_rendering, "the body of `{name}` differs");
        assert_eq!(
            headers.lower_body(*owner),
            Some(lowered),
            "`{name}` is lowered once"
        );
    }
}

#[test]
fn reference_pattern_bindings_render_deterministically() {
    let fixture = Fixture::new(
        "func main(value: *mut i32) -> i32 { match value { &mut ref mut owned => *owned } }",
    );
    let hir = fixture.lower();
    let owner = def_named(&fixture, &hir, DefKind::Function, "main");
    let body = hir.body_of(owner).expect("the function has a body");
    let rendered = Rendering::new(&fixture, &hir).body(body);
    assert!(
        rendered.contains("Reference(mutable=true, "),
        "the reference pattern renders its kind: {rendered}"
    );
    assert!(
        rendered.contains("ref=Some(Exclusive)"),
        "the binding renders its resolved modifier: {rendered}"
    );
}

#[test]
fn only_independent_owners_are_lowered_alone() {
    let fixture = package();
    let (plan, asts) = fixture.package_plan(&[]);
    let mut headers = crate::lower_package_headers(
        &plan,
        &asts,
        &fixture.dcx,
        &fixture.interner,
        CAbiProperties::default(),
    );

    let with_closure = def_named(&fixture, headers.hir(), DefKind::Function, "with_closure");
    let lowered = headers
        .lower_body(with_closure)
        .expect("a function has an independent body");
    let closure = closure_def(headers.hir().body(lowered));
    let with_static = def_named(
        &fixture,
        headers.hir(),
        DefKind::Function,
        "with_local_static",
    );
    let lowered = headers
        .lower_body(with_static)
        .expect("a function has an independent body");
    let local_static = local_static_def(headers.hir().body(lowered));

    assert!(
        headers.hir().body_id_of(closure).is_some(),
        "the enclosing body already lowered the closure"
    );
    assert!(
        headers.lower_body(closure).is_none(),
        "a closure belongs to the body that creates it"
    );
    assert!(
        headers.hir().body_id_of(local_static).is_some(),
        "the enclosing body already lowered the local static"
    );
    assert!(
        headers.lower_body(local_static).is_none(),
        "a local static belongs to the body that declares it"
    );

    let extern_function = def_named(&fixture, headers.hir(), DefKind::ExternFunction, "puts");
    assert!(headers.lower_body(extern_function).is_none());
    let bodyless_method = def_named(&fixture, headers.hir(), DefKind::TraitMethod, "area");
    assert!(headers.lower_body(bodyless_method).is_none());
    let point = def_named(&fixture, headers.hir(), DefKind::Struct, "Point");
    assert!(headers.lower_body(point).is_none());
}

#[test]
fn finishing_a_partial_header_lowers_the_rest() {
    let batch = package().lower_package();

    let fixture = package();
    let (plan, asts) = fixture.package_plan(&[]);
    let mut headers = crate::lower_package_headers(
        &plan,
        &asts,
        &fixture.dcx,
        &fixture.interner,
        CAbiProperties::default(),
    );

    let main = def_named(&fixture, headers.hir(), DefKind::Function, "main");
    let lowered = headers.lower_body(main).expect("main has a body");
    assert_eq!(
        lowered.index(),
        0,
        "a body lowered on demand takes the next free id"
    );
    assert_eq!(headers.hir().bodies().len(), 1);

    let hir = headers.finish();
    assert_eq!(
        hir.bodies().len(),
        batch.bodies().len(),
        "finish lowers every remaining body"
    );
    for body in batch.bodies() {
        assert!(
            hir.body_id_of(body.owner).is_some(),
            "the owner {:?} has a body",
            body.owner
        );
    }
    assert!(
        fixture
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.message().contains("never used")),
        "finish reports the import no body used"
    );
}

#[test]
fn a_frozen_header_snapshot_matches_the_whole_plan_for_every_body() {
    fn assert_send<T: Send>() {}
    assert_send::<crate::HeaderSnapshot>();

    let batch_fixture = package();
    let batch = batch_fixture.lower_package();
    let expected_diagnostics = batch_fixture.diagnostics();

    let fixture = package();
    let (plan, asts) = fixture.package_plan(&[]);
    let asts: Vec<_> = asts
        .into_iter()
        .map(|(file, ast)| (file, Arc::new(ast)))
        .collect();
    let dcx = fixture.snapshot_dcx();
    let mut host = crate::EmptyHost;
    let snapshot = crate::lower_package_header_snapshot(
        &plan,
        &asts,
        Arc::clone(&dcx),
        fixture.shared_interner(),
        TyCtxt::with_c_abi(CAbiProperties::default()),
        &mut host,
    )
    .expect("the shared pass freezes into a snapshot");

    // Every header body (compiler-owned defaults included) already exists in
    // the snapshot; every user owner lowers one at a time and matches the batch
    // body node for node.
    let owners: Vec<DefId> = snapshot.body_owners().collect();
    for body in batch.bodies() {
        let batch_rendering = Rendering::new(&batch_fixture, &batch).body(body);
        if let Some(snapshot_body) = snapshot.hir().body_id_of(body.owner) {
            let frozen =
                Rendering::new(&fixture, snapshot.hir()).body(snapshot.hir().body(snapshot_body));
            assert_eq!(
                frozen, batch_rendering,
                "the frozen header body of {:?} matches the batch",
                body.owner
            );
            continue;
        }
        if !owners.contains(&body.owner) {
            // A closure or local static belongs to its enclosing body and is
            // compared through `lower_all_from_header` below.
            continue;
        }
        let lowered = snapshot
            .lower_body_from_header(body.owner, &dcx, &mut host)
            .unwrap_or_else(|| panic!("the snapshot lowers {:?}", body.owner));
        let on_demand = Rendering::new(&fixture, &lowered.hir).body(lowered.hir.body(lowered.body));
        assert_eq!(
            on_demand, batch_rendering,
            "the snapshot body of {:?} matches the batch",
            body.owner
        );
    }

    let all = snapshot.lower_all_from_header(&dcx, &mut host);
    assert_eq!(all.bodies().len(), batch.bodies().len());
    for body in batch.bodies() {
        let expected = Rendering::new(&batch_fixture, &batch).body(body);
        let actual_body = all
            .body_id_of(body.owner)
            .unwrap_or_else(|| panic!("the snapshot plan lowers {:?}", body.owner));
        let actual = Rendering::new(&fixture, &all).body(all.body(actual_body));
        assert_eq!(actual, expected, "body {:?} matches the batch", body.owner);
    }
    assert_eq!(
        fixture.diagnostics(),
        expected_diagnostics,
        "the snapshot path emits the same diagnostics as the whole plan"
    );
}

#[test]
fn a_frozen_header_snapshot_matches_a_macro_package() {
    let source = "\
        public struct Carrier { value: i32 }\n\
        macro make -> item { () => { public func #made(input: Carrier) -> i32 { input.value } } }\n\
        macro twice -> expr { ($value:expr) => { $value + $value } }\n\
        make!();\n\
        public const LIMIT: i32 = twice!(3);\n\
        public static GLOBAL: i32 = twice!(4);\n\
        public trait Shape {\n\
            func area(self) -> i32;\n\
            func label(self) -> i32 { 9 }\n\
        }\n\
        public struct Unit { x: i32 }\n\
        impl Shape for Unit { func area(self) -> i32 { self.x } }\n\
        public func main(unit: Unit) -> i32 {\n\
            let add = |value: i32| value + 1;\n\
            made(unit) + LIMIT + GLOBAL + unit.area() + unit.label() + add(2)\n\
        }\n";
    let batch_fixture = Fixture::package(&[("main.sl", source)]);
    let batch = batch_fixture.lower_package();
    let expected_diagnostics = batch_fixture.diagnostics();

    let fixture = Fixture::package(&[("main.sl", source)]);
    let (plan, asts) = fixture.package_plan(&[]);
    let asts: Vec<_> = asts
        .into_iter()
        .map(|(file, ast)| (file, Arc::new(ast)))
        .collect();
    let dcx = fixture.snapshot_dcx();
    let mut host = crate::EmptyHost;
    let snapshot = crate::lower_package_header_snapshot(
        &plan,
        &asts,
        Arc::clone(&dcx),
        fixture.shared_interner(),
        TyCtxt::with_c_abi(CAbiProperties::default()),
        &mut host,
    )
    .expect("the shared pass freezes into a snapshot");

    let owners: Vec<DefId> = snapshot.body_owners().collect();
    for body in batch.bodies() {
        let batch_rendering = Rendering::new(&batch_fixture, &batch).body(body);
        if let Some(snapshot_body) = snapshot.hir().body_id_of(body.owner) {
            let frozen =
                Rendering::new(&fixture, snapshot.hir()).body(snapshot.hir().body(snapshot_body));
            assert_eq!(frozen, batch_rendering);
            continue;
        }
        if !owners.contains(&body.owner) {
            continue;
        }
        let lowered = snapshot
            .lower_body_from_header(body.owner, &dcx, &mut host)
            .unwrap_or_else(|| panic!("the snapshot lowers {:?}", body.owner));
        let on_demand = Rendering::new(&fixture, &lowered.hir).body(lowered.hir.body(lowered.body));
        assert_eq!(
            on_demand, batch_rendering,
            "the snapshot body of {:?} matches the batch",
            body.owner
        );
    }

    let all = snapshot.lower_all_from_header(&dcx, &mut host);
    assert_eq!(all.bodies().len(), batch.bodies().len());
    for body in batch.bodies() {
        let expected = Rendering::new(&batch_fixture, &batch).body(body);
        let actual_body = all
            .body_id_of(body.owner)
            .unwrap_or_else(|| panic!("the snapshot plan lowers {:?}", body.owner));
        let actual = Rendering::new(&fixture, &all).body(all.body(actual_body));
        assert_eq!(actual, expected, "body {:?} matches the batch", body.owner);
    }
    assert_eq!(fixture.diagnostics(), expected_diagnostics);
}

#[test]
fn the_batch_path_keeps_the_body_order() {
    let fixture = package();
    let hir = fixture.lower_package();
    let owners: Vec<String> = hir
        .bodies()
        .iter()
        .map(|body| fixture.symbol(hir.definitions().get(body.owner).name))
        .collect();
    assert_eq!(
        owners,
        [
            "all",
            "any",
            "count",
            "fold",
            "for_each",
            "LIMIT",
            "COUNTER",
            "closure",
            "with_closure",
            "LOCAL",
            "with_local_static",
            "uses_import",
            "main",
            "helper",
            "unused",
            "name",
        ],
        "values, then functions with their closures and locals, then trait defaults"
    );
    let ids: Vec<u32> = hir.bodies().iter().map(|body| body.id().index()).collect();
    assert_eq!(ids, (0..hir.bodies().len() as u32).collect::<Vec<_>>());
}

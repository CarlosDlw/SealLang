//! Graph projection and focus tests.

use seal_project::GraphKind;

use super::{fixture, load, monorepo, write};

#[test]
fn package_graphs_are_deterministic_and_contain_dependency_edges() {
    let fixture = monorepo("graph-packages");
    let project = load(&fixture);
    let first = project.graph(GraphKind::Packages);
    let second = project.graph(GraphKind::Packages);
    assert_eq!(first, second);
    assert_eq!(first.nodes.len(), 3);
    assert_eq!(first.edges.len(), 2);
    assert!(first.edges.iter().any(|edge| {
        edge.from == "app" && edge.to == "beta" && edge.label.as_deref() == Some("beta")
    }));
}

#[test]
fn target_and_action_graphs_follow_library_dependencies() {
    let fixture = monorepo("graph-actions");
    let project = load(&fixture);
    let targets = project.graph(GraphKind::Targets);
    assert!(
        targets
            .edges
            .iter()
            .any(|edge| edge.from == "app:app" && edge.to == "beta:beta")
    );
    let actions = project.graph(GraphKind::Actions);
    assert!(
        actions
            .nodes
            .iter()
            .all(|node| node.id.starts_with("build:"))
    );
}

#[test]
fn focus_and_reverse_keep_reachable_nodes() {
    let fixture = monorepo("graph-focus");
    let project = load(&fixture);
    let graph = project.graph(GraphKind::Packages);
    let descendants = graph.focused("app", false).expect("app exists");
    assert_eq!(descendants.nodes.len(), 3);
    let ancestors = graph.focused("alpha", true).expect("alpha exists");
    assert_eq!(ancestors.nodes.len(), 3);
    assert!(graph.focused("missing", false).is_none());
}

#[test]
fn module_graphs_link_imports() {
    let fixture = monorepo("graph-modules");
    let project = load(&fixture);
    let graph = project.graph(GraphKind::Modules);
    assert!(
        graph
            .edges
            .iter()
            .any(|edge| edge.from == "beta::root" && edge.to == "alpha::root")
    );
}

#[test]
fn module_graphs_link_local_module_imports() {
    let fixture = fixture("graph-local-modules");
    write(
        &fixture.root.join("seal.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    write(
        &fixture.root.join("src/lib.sl"),
        "use math::double;\n\npublic func answer() -> i32 { double(21) }\n",
    );
    write(
        &fixture.root.join("src/math.sl"),
        "module math;\n\npublic func double(value: i32) -> i32 { value * 2 }\n",
    );
    write(
        &fixture.root.join("src/text.sl"),
        "module text;\n\nuse math::double;\n\ninternal func scaled(value: i32) -> i32 { double(value) + 1 }\n",
    );
    write(
        &fixture.root.join("src/app/util.sl"),
        "module app::util;\n\nuse math::double;\n\ninternal func helper() -> i32 { double(1) }\n",
    );
    write(
        &fixture.root.join("src/other.sl"),
        "module other;\n\nuse root::app::util::helper;\n\ninternal func use_helper() -> i32 { helper() }\n",
    );
    let project = load(&fixture);
    let graph = project.graph(GraphKind::Modules);
    let has_edge = |from: &str, to: &str| {
        graph
            .edges
            .iter()
            .any(|edge| edge.from == from && edge.to == to)
    };
    assert!(has_edge("demo::root", "demo::math"));
    assert!(has_edge("demo::text", "demo::math"));
    assert!(has_edge("demo::app::util", "demo::math"));
    // `root::app::util::helper` names an item, so the edge reaches `app::util`.
    assert!(has_edge("demo::other", "demo::app::util"));
}

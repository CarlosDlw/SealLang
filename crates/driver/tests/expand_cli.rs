//! Acceptance tests for `sealc expand`.
//!
//! The command reports what the compiler did with each macro call, so the tests
//! run the real binary and pin the record layout: the header, the capture
//! extents, the printed tokens, the parent of a nested call, and the exit
//! status when the program does not compile.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A temporary source file removed on drop.
struct Source(PathBuf);

impl Source {
    fn new(name: &str, source: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "seal-expand-{}-{}-{name}.sl",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, source).expect("the source is writable");
        Self(path)
    }

    fn expand(&self) -> Output {
        self.expand_with(&[])
    }

    /// Runs the expansion with extra command-line flags.
    fn expand_with(&self, extra: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sealc"))
            .arg("expand")
            .args(extra)
            .arg(&self.0)
            .output()
            .expect("the compiler runs")
    }

    /// Returns the parsed `expand.v1` document.
    fn json(&self) -> serde_json::Value {
        let output = self.expand_with(&["--json"]);
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("the output is one JSON document")
    }

    /// Returns the stdout of a successful expansion.
    fn records(&self) -> String {
        let output = self.expand();
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("the path is UTF-8")
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Returns the lines that start a record.
fn headers(records: &str) -> Vec<&str> {
    records
        .lines()
        .filter(|line| !line.starts_with(' ') && line.contains("!"))
        .collect()
}

/// Returns the body lines of the record whose header contains `needle`.
fn record_body<'a>(records: &'a str, needle: &str) -> Vec<&'a str> {
    let start = records
        .find(needle)
        .unwrap_or_else(|| panic!("no record for {needle:?}: {records}"));
    let mut lines = records[start..].lines();
    let header = lines.next().unwrap_or_default();
    assert!(
        header.contains(needle),
        "the match must be on a record header: {header}"
    );
    lines.take_while(|line| !line.contains("! (rule")).collect()
}

#[test]
fn prints_one_record_per_call() {
    let source = Source::new(
        "two-calls",
        "macro make -> expr { () => 1 }\nfunc main() -> i32 { make!() + make!() }\n",
    );
    let records = source.records();

    let headers = headers(&records);
    assert_eq!(headers.len(), 2, "one record per call: {records}");
    for header in headers {
        assert!(
            header.contains("make!"),
            "each record names the macro: {header}"
        );
    }
}

#[test]
fn prints_the_rule_and_mark() {
    let source = Source::new(
        "rule-mark",
        "macro pick -> expr { (a) => 1; (b) => 2 }\nfunc main() -> i32 { pick!(b) }\n",
    );
    let records = source.records();

    assert!(
        records.contains("(rule 1, mark "),
        "the record names the matched rule, zero-based, and the mark: {records}"
    );
    let header = headers(&records)[0];
    let mark = header
        .rsplit("mark ")
        .next()
        .and_then(|rest| rest.trim_end_matches(')').parse::<u32>().ok());
    assert!(
        mark.is_some_and(|mark| mark > 0),
        "the mark is a number above zero: {header}"
    );
}

#[test]
fn prints_each_capture_extent() {
    let source = Source::new(
        "captures",
        "macro double -> expr { ($value:expr) => $value + $value }\n\
         func main() -> i32 { double!(7) }\n",
    );
    let records = source.records();

    let capture = records
        .lines()
        .find(|line| line.trim_start().starts_with("$value (expr) at "))
        .unwrap_or_else(|| panic!("the capture is listed: {records}"));
    assert!(
        capture.ends_with(": 7"),
        "the capture line shows the extent and the matched tokens: {capture}"
    );
    assert!(
        capture.contains(source.path()),
        "the extent points at the call's own file: {capture}"
    );
    assert!(
        capture.contains(":2:"),
        "the extent is on the call's line, not the matcher's: {capture}"
    );
}

#[test]
fn expands_const_generic_declarations_and_expressions() {
    let source = Source::new(
        "const-generics",
        "macro buffer -> item { () => { struct Buffer<const N: usize> { data: [u8; { N + 1 }] } } }\n\
         buffer!();\n\
         func main() -> i32 { 0 }\n",
    );
    let document = source.json();
    let record = document["records"]
        .as_array()
        .expect("a record list")
        .iter()
        .find(|record| record["macro"] == "buffer")
        .unwrap_or_else(|| panic!("the const generic item expansion is recorded: {document}"));
    let printed = record["printed"].as_str().expect("the printed tokens");
    let compact: String = printed.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        compact.contains("struct Buffer < const N : usize >"),
        "the const parameter keeps its tokens: {printed}"
    );
    assert!(
        compact.contains("[ u8 ; { N + 1 } ]") || compact.contains("[u8; { N + 1 }]"),
        "the const expression keeps its tokens: {printed}"
    );
}

#[test]
fn prints_nested_calls_with_parents() {
    let source = Source::new(
        "nested",
        "macro inner -> expr { () => 2 }\n\
         macro outer -> expr { () => inner!() * 3 }\n\
         func main() -> i32 { outer!() }\n",
    );
    let records = source.records();

    let body = record_body(&records, "inner! (rule 0");
    let parent = body
        .iter()
        .find(|line| line.trim_start().starts_with("parent: "))
        .unwrap_or_else(|| panic!("the nested record names its parent: {body:?}"));
    assert!(
        parent.contains("outer!"),
        "the parent is the call that wrote the nested one: {parent}"
    );
}

#[test]
fn prints_the_printed_tokens() {
    let source = Source::new(
        "printed",
        "macro bump -> expr { ($value:expr) => $value + 1 }\n\
         func main() -> i32 { bump!(2) }\n",
    );
    let records = source.records();

    let printed = records
        .lines()
        .find(|line| line.trim_start().starts_with("printed: "))
        .unwrap_or_else(|| panic!("the record shows the printed tokens: {records}"));
    assert!(
        printed.contains('2') && printed.contains('+') && printed.contains('1'),
        "the printed line keeps every token: {printed}"
    );
}

#[test]
fn prints_a_supermacro_record() {
    let source = Source::new(
        "supermacro-record",
        "use std::supermacro::{Expansion, Expr, Invocation, Outcome};\n\n\
         @supermacro\n\
         func pass(input: Invocation) -> Outcome<Expr> {\n\
         \x20   Outcome::Ok(Expansion::of(input.tokens()))\n\
         }\n\n\
         func main() -> i32 { pass!(7 + 2) as i32 }\n",
    );
    let records = source.records();

    let header = records
        .lines()
        .find(|line| line.contains("pass! (supermacro"))
        .unwrap_or_else(|| panic!("the invocation is recorded: {records}"));
    assert!(
        header.contains("form bang") && header.contains("mode Expr"),
        "the record names the form and the mode: {header}"
    );
    let cost = records
        .lines()
        .find(|line| line.trim_start().starts_with("cost: "))
        .unwrap_or_else(|| panic!("the record carries its cost: {records}"));
    assert!(
        cost.contains("steps") && cost.contains("tokens") && cost.contains("host calls"),
        "the cost names every counter: {cost}"
    );
    let printed = records
        .lines()
        .find(|line| line.trim_start().starts_with("printed: "))
        .unwrap_or_else(|| panic!("the record shows the produced tokens: {records}"));
    assert!(
        printed.contains('7') && printed.contains('+') && printed.contains('2'),
        "the printed line keeps the produced tokens: {printed}"
    );
}

#[test]
fn a_generated_unit_records_its_expansion() {
    let source = Source::new(
        "supermacro-item-json",
        "use std::supermacro::Invocation;\n\
         public struct Expansion<M> { stream: usize }\n\
         public enum Outcome<M> { Ok(Expansion<M>) }\n\
         public struct Item { a: u64 }\n\n\
         @supermacro\n\
         func make(input: Invocation) -> Outcome<Item> {\n\
         \x20   Outcome::Ok(Expansion { stream: input.tokens().handle() })\n\
         }\n\n\
         make!(func generated() -> u64 { 1 });\n\n\
         func main() -> i32 { generated() as i32 }\n",
    );
    let document = source.json();
    let records: Vec<_> = document["records"]
        .as_array()
        .expect("a record list")
        .iter()
        .filter(|record| record["kind"] == "supermacro")
        .collect();
    assert_eq!(
        records.len(),
        1,
        "one host item call, one record: {document}"
    );
    let record = records[0];
    assert_eq!(record["macro"], "make");
    assert_eq!(record["mode"], "Item");
    assert_eq!(record["position"], "item");
    assert_eq!(record["failed"], false);
    assert!(
        record["output"]
            .as_str()
            .is_some_and(|output| !output.is_empty()),
        "the record carries the output fingerprint: {record}"
    );
    assert!(
        record["provenance"]
            .as_array()
            .is_some_and(|entries| !entries.is_empty()),
        "the emitted tokens carry provenance: {record}"
    );
    assert!(
        record["cost"]["tokens"]
            .as_u64()
            .is_some_and(|tokens| tokens > 0),
        "the run reports the tokens it emitted: {record}"
    );
}

#[test]
fn seal_expand_shows_an_item_call() {
    let source = Source::new(
        "supermacro-item-text",
        "use std::supermacro::Invocation;\n\
         public struct Expansion<M> { stream: usize }\n\
         public enum Outcome<M> { Ok(Expansion<M>) }\n\
         public struct Item { a: u64 }\n\n\
         @supermacro\n\
         func make(input: Invocation) -> Outcome<Item> {\n\
         \x20   Outcome::Ok(Expansion { stream: input.tokens().handle() })\n\
         }\n\n\
         make!(func generated() -> u64 { 1 });\n\n\
         func main() -> i32 { generated() as i32 }\n",
    );
    let records = source.records();
    let body = record_body(&records, "make! (supermacro");
    assert!(
        body.iter()
            .any(|line| line.trim_start() == "position: item"),
        "the record names the invocation position: {body:?}"
    );
    assert!(
        body.iter()
            .any(|line| line.trim_start().starts_with("grants: ")),
        "the record carries the grants: {body:?}"
    );
    assert!(
        body.iter()
            .any(|line| line.trim_start().starts_with("cost: ")),
        "the record carries the cost: {body:?}"
    );
    assert!(
        body.iter()
            .any(|line| line.trim_start().starts_with("output: ")),
        "the record carries the output: {body:?}"
    );
}

#[test]
fn prints_the_expand_v1_document() {
    let source = Source::new(
        "declarative-json",
        "macro make -> expr { () => 1 }\nfunc main() -> i32 { make!() }\n",
    );
    let document = source.json();
    assert_eq!(document["version"], 1, "the schema is versioned");
    let records = document["records"].as_array().expect("a record list");
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record["kind"], "declarative");
    assert_eq!(record["macro"], "make");
    assert_eq!(
        record["printed"].as_str().map(str::trim),
        Some("1"),
        "the record keeps the produced tokens"
    );
    assert_eq!(record["call"]["start"]["line"], 2);
    assert_eq!(record["call"]["start"]["column"], 22);
    assert!(
        record["call"]["file"]
            .as_str()
            .is_some_and(|file| file.ends_with("declarative-json.sl")),
        "the span names the source file: {record}"
    );
    let stats = &document["stats"];
    assert_eq!(
        stats["executed"], 0,
        "a declarative expansion is not a supermacro run: {stats}"
    );
    assert_eq!(stats["chains"], 0);
    assert_eq!(stats["resident_bytes"], 0);
}

#[test]
fn the_json_document_records_supermacro_provenance() {
    let source = Source::new(
        "supermacro-json",
        "use std::supermacro::{Expansion, Expr, Invocation, Outcome};\n\n\
         @supermacro\n\
         func pass(input: Invocation) -> Outcome<Expr> {\n\
         \x20   Outcome::Ok(Expansion::of(input.tokens()))\n\
         }\n\n\
         func main() -> i32 { pass!(7) as i32 }\n",
    );
    let document = source.json();
    let record = document["records"]
        .as_array()
        .expect("a record list")
        .iter()
        .find(|record| record["kind"] == "supermacro")
        .unwrap_or_else(|| panic!("the invocation is recorded: {document}"));
    assert_eq!(record["form"], "bang");
    assert_eq!(record["mode"], "Expr");
    assert_eq!(record["position"], "expr");
    assert_eq!(record["failed"], false);
    assert_eq!(record["cost"]["tokens"], 1);
    let stats = &document["stats"];
    assert_eq!(stats["executed"], 1, "the invocation ran once: {stats}");
    assert_eq!(stats["hits"], 0);
    assert_eq!(stats["chains"], 1);
    assert_eq!(stats["max_depth"], 0);
    assert_eq!(stats["max_expansions"], 1);
    assert!(
        stats["resident_bytes"]
            .as_u64()
            .is_some_and(|bytes| bytes > 0),
        "the invocation is retained: {stats}"
    );
    let origin = &record["provenance"][0]["origin"];
    assert!(
        origin["source"]["file"]
            .as_str()
            .is_some_and(|file| file.ends_with("supermacro-json.sl")),
        "a passed-through token points at the caller: {origin}"
    );
    assert_eq!(origin["source"]["start"]["column"], 28);
    let stdout = source.expand_with(&["--json"]).stdout;
    let again = source.expand_with(&["--json"]).stdout;
    assert_eq!(stdout, again, "two runs print the same bytes");
}

/// Every fixture of the corpus matches the document stored beside it.
///
/// The corpus is the schema's regression test: a change to the record shape, a
/// span, a provenance entry, or a counter shows up as a diff in one of these
/// files. It is regenerated deliberately, never by the test:
///
/// ```text
/// cd crates/driver
/// for source in tests/golden/expand/*.sl; do
///   ../../target/release/sealc expand --json "$source" > "${source%.sl}.json"
/// done
/// ```
///
/// The flag is deliberately absent: a document written with `--timings=macros`
/// carries clock readings, and a golden can only be a function of its source.
#[test]
fn every_golden_expansion_matches_its_document() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory = manifest.join("tests/golden/expand");
    let mut sources: Vec<std::path::PathBuf> = std::fs::read_dir(&directory)
        .expect("the golden directory exists")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "sl"))
        .collect();
    sources.sort();
    assert!(
        sources.len() > 1,
        "the corpus covers more than one expansion form"
    );
    for source in sources {
        let name = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        // The record names the file as the command named it, so the corpus is
        // read relative to the manifest: an absolute path would make the golden
        // a fact about this checkout's location.
        let relative = source.strip_prefix(manifest).unwrap_or(&source);
        let output = Command::new(env!("CARGO_BIN_EXE_sealc"))
            .current_dir(manifest)
            .arg("expand")
            .arg("--json")
            .arg(relative)
            .output()
            .expect("the compiler runs");
        assert!(
            output.status.success(),
            "{name} expands: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let golden = std::fs::read_to_string(source.with_extension("json")).unwrap_or_else(|_| {
            panic!("{name} has no document beside it; regenerate the corpus with the command in this test's documentation")
        });
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            golden,
            "{name} differs from its golden"
        );
    }
}

#[test]
fn one_job_and_eight_jobs_print_the_same_document() {
    let source = Source::new(
        "macro-jobs-parity",
        "use std::supermacro::{Expansion, Expr, Invocation, Outcome};\n\n\
         @supermacro\n\
         func pass(input: Invocation) -> Outcome<Expr> {\n\
         \x20   Outcome::Ok(Expansion::of(input.tokens()))\n\
         }\n\n\
         func main() -> i32 {\n\
         \x20   (pass!(1) + pass!(2) + pass!(3) + pass!(4)) as i32\n\
         }\n",
    );
    let single = source.expand_with(&["--json", "--macro-jobs=1"]);
    let many = source.expand_with(&["--json", "--macro-jobs=8"]);
    assert!(
        single.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&single.stderr)
    );
    assert!(
        many.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&many.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&single.stdout),
        String::from_utf8_lossy(&many.stdout),
        "the worker count is not part of the report"
    );
}

#[test]
fn json_and_trace_are_rejected_together() {
    let source = Source::new("both-flags", "func main() -> i32 { 1 }\n");
    let output = source.expand_with(&["--json", "--trace"]);
    assert!(
        !output.status.success(),
        "the two output modes are exclusive"
    );
}

#[test]
fn prints_nothing_for_no_calls() {
    let source = Source::new("no-calls", "func main() -> i32 { 1 }\n");
    let output = source.expand();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.is_empty(),
        "a program without calls prints nothing: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn exits_nonzero_on_a_macro_error() {
    let source = Source::new(
        "macro-error",
        "macro make -> expr { (a) => 1 }\nfunc main() -> i32 { make!(b) }\n",
    );
    let output = source.expand();

    assert_eq!(
        output.status.code(),
        Some(1),
        "a macro error fails the command"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("error[E2222]"),
        "the diagnostic is printed: {stderr}"
    );
    assert!(
        output.stdout.is_empty(),
        "no record is printed for a call that did not expand"
    );
}

#[test]
fn the_document_reports_scope_sets() {
    let source = Source::new(
        "scope-sets",
        "macro make -> expr { () => 1 }\nfunc main() -> i32 { make!() + make!() }\n",
    );
    let document = source.json();
    let contexts = document["contexts"]
        .as_array()
        .expect("the document lists the contexts");

    let root = contexts
        .iter()
        .find(|entry| entry["id"] == 0)
        .expect("the root context is always present");
    assert_eq!(
        root["scopes"],
        serde_json::json!([]),
        "source has no scopes"
    );
    assert_eq!(root["mark"], serde_json::Value::Null);
    assert_eq!(root["marks"], serde_json::json!([]));

    let record = document["records"]
        .as_array()
        .and_then(|records| records.first())
        .expect("the call was recorded");
    let id = record["context"]
        .as_u64()
        .expect("a record names its context");
    let entry = contexts
        .iter()
        .find(|entry| entry["id"] == id)
        .expect("the record's context is in the document");
    assert_eq!(
        entry["mark"].as_u64(),
        Some(record["mark"].as_u64().expect("the record has a mark")),
        "a declarative expansion has one mark"
    );
    assert!(
        !entry["scopes"]
            .as_array()
            .expect("scopes is a list")
            .is_empty(),
        "the expansion's context carries scopes"
    );
    assert!(
        entry["scopes"]
            .as_array()
            .expect("scopes is a list")
            .windows(2)
            .all(|pair| pair[0].as_u64() <= pair[1].as_u64()),
        "scope handles are sorted"
    );
}

#[test]
fn the_context_list_is_sorted_and_deterministic() {
    let source = Source::new(
        "context-order",
        "macro make -> expr { () => 1 }\nfunc main() -> i32 { make!() + make!() }\n",
    );
    let first = source.json();
    let second = source.json();
    let contexts = first["contexts"]
        .as_array()
        .expect("the document lists the contexts");

    assert!(
        contexts
            .windows(2)
            .all(|pair| pair[0]["id"].as_u64() <= pair[1]["id"].as_u64()),
        "the contexts are sorted by id: {contexts:?}"
    );
    assert_eq!(
        first["contexts"], second["contexts"],
        "two runs report the same contexts"
    );
}

#[test]
fn every_record_names_its_context() {
    let source = Source::new(
        "record-context",
        concat!(
            "use std::supermacro::{Expansion, Expr, Invocation, Outcome};\n\n",
            "@supermacro\n",
            "func pass(input: Invocation) -> Outcome<Expr> {\n",
            "    Outcome::Ok(Expansion::of(input.tokens()))\n",
            "}\n\n",
            "macro two -> expr { () => 2 }\n\n",
            "func main() -> i32 { pass!(7) as i32 + two!() }\n",
        ),
    );
    let document = source.json();
    let contexts = document["contexts"]
        .as_array()
        .expect("the document lists the contexts");
    let records = document["records"]
        .as_array()
        .expect("the document lists the records");

    assert!(
        records.iter().any(|record| record["kind"] == "supermacro"),
        "the supermacro invocation was recorded: {records:?}"
    );
    for record in records {
        let id = record["context"]
            .as_u64()
            .unwrap_or_else(|| panic!("every record names its context: {record}"));
        assert!(
            contexts.iter().any(|entry| entry["id"] == id),
            "record context {id} is in the document's list"
        );
    }
}

#[test]
fn a_generated_item_call_appears_under_its_parent() {
    let source = Source::new(
        "generated",
        "macro gen -> item { () => { macro inner -> expr { () => 3 } public func `helper`() -> i32 { inner!() } } }\n\
         gen!();\n\
         func main() -> i32 { helper() }\n",
    );
    let records = source.records();

    let body = record_body(&records, "inner! (rule 0");
    assert!(
        body.iter()
            .any(|line| line.trim_start().starts_with("parent: ") && line.contains("gen!")),
        "the generated call is nested under the call that wrote it: {body:?}"
    );
}

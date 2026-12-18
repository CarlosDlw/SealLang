//! Deterministic source and workspace fixtures for the LSP benchmark harness.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The manifest used by workspace fixtures.
pub const MANIFEST: &str = "[project]\nname = \"demo\"\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n";

static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

/// A temporary workspace directory that removes itself on drop.
pub struct Fixture {
    root: PathBuf,
}

impl Fixture {
    /// Creates a fresh temporary fixture directory.
    pub fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "seal-lsp-bench-{name}-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the fixture directory is created");
        Self { root }
    }

    /// Creates a workspace fixture with a manifest and one source file.
    pub fn workspace(name: &str, relative: &str, text: &str) -> Self {
        let fixture = Self::new(name);
        fixture.write("seal.toml", MANIFEST);
        fixture.write(relative, text);
        fixture
    }

    /// Writes one file relative to the fixture root.
    pub fn write(&self, relative: &str, text: &str) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("the fixture parent directory is created");
        }
        std::fs::write(path, text).expect("the fixture file is written");
    }

    /// Returns the absolute path of one fixture file.
    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Returns the workspace root URI.
    pub fn root_uri(&self) -> String {
        format!("file://{}", self.root.display())
    }

    /// Returns the URI of one fixture file.
    pub fn uri(&self, relative: &str) -> String {
        format!("file://{}", self.path(relative).display())
    }

    /// Returns the root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Returns a small single-file source with hover, signature, and completion sites.
pub fn small_source() -> &'static str {
    "func helper(left: i32, right: i32) -> i32 {\n  left + right\n}\nfunc main() -> i32 {\n  let value = helper(1, 2);\n  value\n}\n"
}

/// Returns a file with approximately `lines` lines of simple functions.
pub fn functions_source(lines: usize) -> String {
    let mut text = String::with_capacity(lines * 64);
    let mut written = 0;
    let mut index = 0;
    while written < lines {
        text.push_str(&format!(
            "func f{index}(value: i32) -> i32 {{\n  let next = value + 1;\n  next\n}}\n\n"
        ));
        written += 6;
        index += 1;
    }
    text
}

/// Returns a file with many documented lines and one documented function.
pub fn huge_docs_source(lines: usize) -> String {
    let mut text = String::from("module docs;\n");
    for index in 0..lines {
        text.push_str(&format!(
            "/// Documentation line {index} with `code` and [a link](https://example.com).\n"
        ));
    }
    text.push_str("public func documented() -> i32 { 1 }\n");
    text
}

/// Returns a file with many type errors for the diagnostics payload scenarios.
pub fn huge_diagnostics_source(count: usize) -> String {
    let mut text = String::from("module broken;\n");
    for index in 0..count {
        text.push_str(&format!(
            "public func broken{index}() -> i32 {{ let value: i32 = true; value }}\n"
        ));
    }
    text
}

/// Returns a file with many callable names for the completion payload scenario.
pub fn huge_completion_source(count: usize) -> String {
    let mut text = String::from("module many;\n");
    for index in 0..count {
        text.push_str(&format!(
            "public func candidate{index}(value: i32) -> i32 {{ value + {index} }}\n"
        ));
    }
    text.push_str("func main() {\n  let value = \n}\n");
    text
}

/// Returns a file with many diagnostics that may produce code actions.
pub fn huge_code_actions_source(count: usize) -> String {
    let mut text = String::from("module actions;\n");
    for index in 0..count {
        text.push_str(&format!(
            "public func action{index}() -> i32 {{ let unused{index}: i32 = true; 0 }}\n"
        ));
    }
    text
}

/// Returns a macro-heavy source with approximately `lines` lines and many
/// supermacro calls, which force expansion work during header lowering.
pub fn macro_heavy_source(lines: usize) -> String {
    let mut text = String::from(
        "@supermacro\nfunc answer(input: Invocation) -> Outcome<Expr> {\n  let _ = input.tokens().len();\n  let expansion = Expansion::of(quote_text(\"42\"));\n  let _ = expansion.tokens();\n  Outcome::Ok(expansion)\n}\n",
    );
    let calls = (lines / 50).max(4);
    let mut written = 8;
    for index in 0..calls {
        text.push_str(&format!(
            "func use{index}() -> i32 {{\n  answer!() as i32\n}}\n"
        ));
        written += 4;
    }
    let mut pad = 0;
    while written < lines {
        text.push_str(&format!(
            "func pad{pad}(value: i32) -> i32 {{ value + {pad} }}\n"
        ));
        written += 1;
        pad += 1;
    }
    text
}

/// Returns the file set of a 100-file workspace.
pub fn workspace_files(count: usize) -> Vec<(String, String)> {
    let mut files = Vec::with_capacity(count + 1);
    files.push((
        "src/main.sl".to_owned(),
        "module main;\nfunc main() -> i32 { 0 }\n".to_owned(),
    ));
    for index in 0..count.saturating_sub(1) {
        files.push((
            format!("src/file{index}.sl"),
            format!("module file{index};\npublic func value{index}() -> i32 {{ {index} }}\n"),
        ));
    }
    files
}

/// Finds the zero-based line and byte column of the `occurrence`th match.
pub fn position_of(text: &str, needle: &str, occurrence: usize) -> Option<(u32, u32)> {
    let mut start = 0;
    let mut found = None;
    for _ in 0..=occurrence {
        let index = text[start..].find(needle)?;
        found = Some(start + index);
        start += index + needle.len();
    }
    let offset = found?;
    let before = &text[..offset];
    let line = before.matches('\n').count();
    let column = before
        .rsplit_once('\n')
        .map_or(before.len(), |(_, tail)| tail.len());
    Some((u32::try_from(line).ok()?, u32::try_from(column).ok()?))
}

#[cfg(test)]
mod tests {
    use super::{
        MANIFEST, functions_source, huge_code_actions_source, huge_completion_source,
        huge_diagnostics_source, huge_docs_source, macro_heavy_source, position_of,
        workspace_files,
    };

    #[test]
    fn generated_sources_are_deterministic_and_nonempty() {
        assert_eq!(functions_source(50), functions_source(50));
        assert!(functions_source(50).contains("func f0"));
        assert!(huge_docs_source(10).contains("Documentation line 9"));
        assert!(huge_diagnostics_source(5).contains("broken4"));
        assert!(huge_completion_source(5).contains("candidate4"));
        assert!(huge_code_actions_source(5).contains("unused4"));
        assert!(macro_heavy_source(100).contains("@supermacro"));
        assert!(macro_heavy_source(100).contains("answer!()"));
    }

    #[test]
    fn workspace_files_include_primary_and_requested_count() {
        let files = workspace_files(100);
        assert_eq!(files.len(), 100);
        assert_eq!(files[0].0, "src/main.sl");
        assert!(files.iter().any(|(path, _)| path == "src/file98.sl"));
        assert!(MANIFEST.contains("edition = \"2026\""));
    }

    #[test]
    fn positions_are_one_based_columns() {
        let source = "func main() {\n  let value = 1;\n}\n";
        assert_eq!(position_of(source, "value", 0), Some((1, 6)));
        assert_eq!(position_of(source, "missing", 0), None);
    }
}

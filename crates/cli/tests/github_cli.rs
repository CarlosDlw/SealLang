//! End-to-end tests for `seal add --git` with a local GitHub API fixture.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

static NEXT: AtomicU64 = AtomicU64::new(0);

const SHA: &str = "1111111111111111111111111111111111111111";
const BAD_SHA: &str = "2222222222222222222222222222222222222222";
const MONO_SHA: &str = "3333333333333333333333333333333333333333";

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(name: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "seal-github-cli-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temporary root");
    Fixture { root }
}

fn seal() -> Command {
    Command::new(env!("CARGO_BIN_EXE_seal"))
}

fn output(command: &mut Command) -> Output {
    command.output().expect("the seal binary runs")
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "status: {:?}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write(path: &Path, contents: impl AsRef<[u8]>) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent");
    }
    std::fs::write(path, contents).expect("write");
}

fn project(root: &Path, name: &str, main_source: &str) -> PathBuf {
    let project = root.join(name);
    write(
        &project.join("seal.toml"),
        format!(
            "[project]\nname = \"{name}\"\nlanguage = \"0.1\"\n\n\
             [package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\n"
        ),
    );
    write(&project.join("src/main.sl"), main_source);
    project
}

fn archive(entries: &[(&str, &str)]) -> Vec<u8> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for (path, contents) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_path(path).expect("archive path");
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append(&header, contents.as_bytes())
            .expect("archive entry");
    }
    builder
        .into_inner()
        .expect("tar finish")
        .finish()
        .expect("gzip finish")
}

fn widget_manifest() -> &'static str {
    "[package]\nname = \"widget\"\nversion = \"1.2.0\"\nedition = \"2026\"\n\n\
     [package.api]\nexpose = [\"root\"]\n"
}

#[derive(Clone)]
struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn new(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type,
            body,
        }
    }

    fn json(body: String) -> Self {
        Self::new(200, "application/json", body.into_bytes())
    }

    fn archive(body: Vec<u8>) -> Self {
        Self::new(200, "application/x-gzip", body)
    }
}

struct Server {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Server {
    fn start(routes: BTreeMap<String, Response>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture server");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let address = listener.local_addr().expect("server address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let routes = Arc::new(routes);
        let thread_requests = Arc::clone(&requests);
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut request = Vec::new();
                        let mut buffer = [0u8; 1024];
                        loop {
                            match stream.read(&mut buffer) {
                                Ok(0) => break,
                                Ok(count) => {
                                    request.extend_from_slice(&buffer[..count]);
                                    if request.windows(4).any(|window| window == b"\r\n\r\n")
                                        || request.len() > 16 * 1024
                                    {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        let text = String::from_utf8_lossy(&request);
                        let path = text
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("/")
                            .to_owned();
                        thread_requests.lock().expect("requests").push(path.clone());
                        let response = routes.get(&path).cloned().unwrap_or_else(|| {
                            Response::new(404, "text/plain", b"not found".to_vec())
                        });
                        let reason = match response.status {
                            200 => "OK",
                            403 => "Forbidden",
                            404 => "Not Found",
                            _ => "Error",
                        };
                        let header = format!(
                            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            response.status,
                            reason,
                            response.content_type,
                            response.body.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&response.body);
                        let _ = stream.flush();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            address,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        format!("http://{}/", self.address)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests").clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn widget_routes() -> BTreeMap<String, Response> {
    let mut routes = BTreeMap::new();
    routes.insert(
        "/repos/acme/widget/commits/HEAD".to_owned(),
        Response::json(format!("{{\"sha\":\"{SHA}\"}}")),
    );
    routes.insert(
        "/repos/acme/widget/commits/main".to_owned(),
        Response::json(format!("{{\"sha\":\"{SHA}\"}}")),
    );
    routes.insert(
        format!("/repos/acme/widget/tarball/{SHA}"),
        Response::archive(archive(&[
            ("widget-1111111/seal.toml", widget_manifest()),
            (
                "widget-1111111/src/lib.sl",
                "public func answer() -> i32 { 42 }\n",
            ),
        ])),
    );
    routes
}

fn command_with_server(server: &Server) -> Command {
    let mut command = seal();
    command
        .env("SEAL_GITHUB_API_URL", server.url())
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .env_remove("SEAL_REGISTRY_URL");
    command
}

#[test]
fn github_add_installs_a_path_dependency_and_runs_offline() {
    let fixture = fixture("install");
    let server = Server::start(widget_routes());
    let project = project(
        &fixture.root,
        "demo",
        "use widget::answer;\n\nfunc main() -> i32 { answer() }\n",
    );
    let add = output(
        command_with_server(&server)
            .arg("add")
            .arg("widget@^1.2")
            .arg("--git")
            .arg("https://github.com/Acme/Widget")
            .arg("--yes")
            .arg("--project")
            .arg(&project),
    );
    assert_success(&add);
    assert!(
        server
            .requests()
            .iter()
            .any(|path| path == "/repos/acme/widget/commits/HEAD"),
        "requests: {:?}",
        server.requests()
    );
    let manifest = std::fs::read_to_string(project.join("seal.toml")).expect("manifest");
    assert!(
        manifest.contains(&format!("widget = {{ path = \"deps/acme/widget/{SHA}\" }}")),
        "{manifest}"
    );
    let lock = std::fs::read_to_string(project.join("seal.lock")).expect("lockfile");
    assert!(
        lock.contains(&format!("path+deps/acme/widget/{SHA}")),
        "{lock}"
    );
    assert!(
        project
            .join(format!("deps/acme/widget/{SHA}/seal.toml"))
            .is_file()
    );
    assert!(
        project
            .join(format!("deps/acme/widget/{SHA}/.seal-github.toml"))
            .is_file()
    );
    let build = output(
        command_with_server(&server)
            .arg("build")
            .arg("--offline")
            .arg("--project")
            .arg(&project),
    );
    assert_success(&build);
    let run = output(
        command_with_server(&server)
            .arg("run")
            .arg("--offline")
            .arg("--project")
            .arg(&project),
    );
    assert_eq!(
        run.status.code(),
        Some(42),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let offline_add = output(
        command_with_server(&server)
            .arg("add")
            .arg("widget")
            .arg("--git")
            .arg("acme/widget")
            .arg("--rev")
            .arg(SHA)
            .arg("--offline")
            .arg("--yes")
            .arg("--project")
            .arg(&project),
    );
    assert_success(&offline_add);
    let identity_add = output(
        command_with_server(&server)
            .arg("add")
            .arg("acme/widget")
            .arg("--git")
            .arg("acme/widget")
            .arg("--yes")
            .arg("--project")
            .arg(&project),
    );
    assert_success(&identity_add);
    let manifest = std::fs::read_to_string(project.join("seal.toml")).expect("manifest");
    assert_eq!(
        manifest.matches(&format!("deps/acme/widget/{SHA}")).count(),
        1,
        "{manifest}"
    );
}

#[test]
fn github_add_uses_a_package_subdirectory() {
    let fixture = fixture("subdir");
    let mut routes = BTreeMap::new();
    routes.insert(
        "/repos/acme/mono/commits/HEAD".to_owned(),
        Response::json(format!("{{\"sha\":\"{MONO_SHA}\"}}")),
    );
    routes.insert(
        format!("/repos/acme/mono/tarball/{MONO_SHA}"),
        Response::archive(archive(&[
            ("mono-main/README.md", "monorepo\n"),
            ("mono-main/crates/widget/seal.toml", widget_manifest()),
            (
                "mono-main/crates/widget/src/lib.sl",
                "public func answer() -> i32 { 42 }\n",
            ),
        ])),
    );
    let server = Server::start(routes);
    let project = project(
        &fixture.root,
        "demo",
        "use widget::answer;\n\nfunc main() -> i32 { answer() }\n",
    );
    let add = output(
        command_with_server(&server)
            .arg("add")
            .arg("--git")
            .arg("acme/mono")
            .arg("--path")
            .arg("crates/widget")
            .arg("--yes")
            .arg("--project")
            .arg(&project),
    );
    assert_success(&add);
    let manifest = std::fs::read_to_string(project.join("seal.toml")).expect("manifest");
    assert!(
        manifest.contains(&format!(
            "widget = {{ path = \"deps/acme/mono/{MONO_SHA}/crates/widget\" }}"
        )),
        "{manifest}"
    );
    let run = output(
        command_with_server(&server)
            .arg("run")
            .arg("--project")
            .arg(&project),
    );
    assert_eq!(run.status.code(), Some(42));
}

#[test]
fn github_add_dry_run_version_mismatch_and_rollback() {
    let fixture = fixture("rollback");
    let server = Server::start(widget_routes());
    let project = project(
        &fixture.root,
        "demo",
        "use widget::answer;\n\nfunc main() -> i32 { answer() }\n",
    );
    let original = std::fs::read_to_string(project.join("seal.toml")).expect("manifest");
    let dry_run = output(
        command_with_server(&server)
            .arg("add")
            .arg("--git")
            .arg("acme/widget")
            .arg("--dry-run")
            .arg("--project")
            .arg(&project),
    );
    assert_success(&dry_run);
    assert_eq!(
        std::fs::read_to_string(project.join("seal.toml")).expect("manifest"),
        original
    );
    assert!(!project.join("seal.lock").exists());
    assert!(!project.join("deps").exists());
    let mismatch = output(
        command_with_server(&server)
            .arg("add")
            .arg("widget@^2")
            .arg("--git")
            .arg("acme/widget")
            .arg("--yes")
            .arg("--project")
            .arg(&project),
    );
    assert_eq!(mismatch.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&mismatch.stderr).contains("E8023"),
        "stderr: {}",
        String::from_utf8_lossy(&mismatch.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(project.join("seal.toml")).expect("manifest"),
        original
    );
    assert!(!project.join("deps").exists());
    let broken = project.join("broken");
    write(
        &broken.join("seal.toml"),
        "[project]\nname = \"broken\"\n[package]\nname = \"broken\"\nversion = \"0.1.0\"\n",
    );
    write(
        &broken.join("src/main.sl"),
        "use widget::missing;\n\nfunc main() -> i32 { missing() }\n",
    );
    let original_broken = std::fs::read_to_string(broken.join("seal.toml")).expect("manifest");
    let failed = output(
        command_with_server(&server)
            .arg("add")
            .arg("widget")
            .arg("--git")
            .arg("acme/widget")
            .arg("--yes")
            .arg("--project")
            .arg(&broken),
    );
    assert!(!failed.status.success());
    assert_eq!(
        std::fs::read_to_string(broken.join("seal.toml")).expect("manifest"),
        original_broken
    );
    assert!(!broken.join("seal.lock").exists());
    assert!(!broken.join("deps").exists());
}

#[test]
fn github_add_rejects_invalid_packages_and_http_errors() {
    let fixture = fixture("errors");
    let mut routes = widget_routes();
    routes.insert(
        "/repos/acme/bad/commits/HEAD".to_owned(),
        Response::json(format!("{{\"sha\":\"{BAD_SHA}\"}}")),
    );
    routes.insert(
        format!("/repos/acme/bad/tarball/{BAD_SHA}"),
        Response::archive(archive(&[(
            "bad-main/src/lib.sl",
            "public func x() -> i32 { 1 }\n",
        )])),
    );
    routes.insert(
        "/repos/acme/forbidden/commits/HEAD".to_owned(),
        Response::new(
            403,
            "application/json",
            b"{\"message\":\"forbidden\"}".to_vec(),
        ),
    );
    let server = Server::start(routes);
    let project = project(&fixture.root, "demo", "func main() -> i32 { 0 }\n");
    let bad_source = output(
        command_with_server(&server)
            .arg("add")
            .arg("--git")
            .arg("http://github.com/acme/widget")
            .arg("--yes")
            .arg("--project")
            .arg(&project),
    );
    assert_eq!(bad_source.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&bad_source.stderr).contains("E8024"),
        "stderr: {}",
        String::from_utf8_lossy(&bad_source.stderr)
    );
    let missing = output(
        command_with_server(&server)
            .arg("add")
            .arg("--git")
            .arg("acme/missing")
            .arg("--yes")
            .arg("--project")
            .arg(&project),
    );
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("E8025"),
        "stderr: {}",
        String::from_utf8_lossy(&missing.stderr)
    );
    let forbidden = output(
        command_with_server(&server)
            .arg("add")
            .arg("--git")
            .arg("acme/forbidden")
            .arg("--yes")
            .arg("--project")
            .arg(&project),
    );
    assert_eq!(forbidden.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&forbidden.stderr);
    assert!(stderr.contains("E8084"), "stderr: {stderr}");
    assert!(stderr.contains("GITHUB_TOKEN"), "stderr: {stderr}");
    let bad_package = output(
        command_with_server(&server)
            .arg("add")
            .arg("--git")
            .arg("acme/bad")
            .arg("--yes")
            .arg("--project")
            .arg(&project),
    );
    assert_eq!(bad_package.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&bad_package.stderr);
    assert!(stderr.contains("E8027"), "stderr: {stderr}");
    assert!(!project.join("deps").exists());
    let manifest = std::fs::read_to_string(project.join("seal.toml")).expect("manifest");
    assert!(!manifest.contains("widget"), "{manifest}");
}

#[test]
fn github_remove_deletes_the_managed_snapshot_and_rolls_back_on_failure() {
    let fixture = fixture("remove");
    let server = Server::start(widget_routes());
    let demo = project(&fixture.root, "demo", "func main() -> i32 { 0 }\n");
    let added = output(
        command_with_server(&server)
            .arg("add")
            .arg("widget")
            .arg("--git")
            .arg("acme/widget")
            .arg("--yes")
            .arg("--project")
            .arg(&demo),
    );
    assert_success(&added);
    let snapshot = demo.join(format!("deps/acme/widget/{SHA}"));
    assert!(snapshot.is_dir());
    let original = std::fs::read_to_string(demo.join("seal.toml")).expect("manifest");
    let dry_run = output(
        command_with_server(&server)
            .arg("remove")
            .arg("widget")
            .arg("--dry-run")
            .arg("--project")
            .arg(&demo),
    );
    assert_success(&dry_run);
    assert!(String::from_utf8_lossy(&dry_run.stdout).contains("would remove GitHub snapshot"));
    assert!(snapshot.is_dir());
    assert_eq!(
        std::fs::read_to_string(demo.join("seal.toml")).expect("manifest"),
        original
    );
    let removed = output(
        command_with_server(&server)
            .arg("remove")
            .arg("widget")
            .arg("--yes")
            .arg("--project")
            .arg(&demo),
    );
    assert_success(&removed);
    assert!(!snapshot.exists());
    assert!(!demo.join("deps").exists());
    let manifest = std::fs::read_to_string(demo.join("seal.toml")).expect("manifest");
    assert!(!manifest.contains("widget"), "{manifest}");
    let lock = std::fs::read_to_string(demo.join("seal.lock")).expect("lockfile");
    assert!(!lock.contains("widget"), "{lock}");

    let uses = project(
        &fixture.root,
        "uses",
        "use widget::answer;\n\nfunc main() -> i32 { answer() }\n",
    );
    let added = output(
        command_with_server(&server)
            .arg("add")
            .arg("widget")
            .arg("--git")
            .arg("acme/widget")
            .arg("--yes")
            .arg("--project")
            .arg(&uses),
    );
    assert_success(&added);
    let uses_snapshot = uses.join(format!("deps/acme/widget/{SHA}"));
    let uses_manifest = std::fs::read_to_string(uses.join("seal.toml")).expect("manifest");
    let failed = output(
        command_with_server(&server)
            .arg("remove")
            .arg("widget")
            .arg("--yes")
            .arg("--project")
            .arg(&uses),
    );
    assert_eq!(failed.status.code(), Some(1));
    assert!(uses_snapshot.is_dir());
    assert_eq!(
        std::fs::read_to_string(uses.join("seal.toml")).expect("manifest"),
        uses_manifest
    );
}

#[test]
fn github_add_uses_a_relative_path_from_a_workspace_member() {
    let fixture = fixture("workspace");
    let server = Server::start(widget_routes());
    write(
        &fixture.root.join("seal.toml"),
        "[project]\nname = \"mono\"\nmembers = [\"crates/*\"]\n\
         default-members = [\"crates/app\"]\n",
    );
    write(
        &fixture.root.join("crates/app/seal.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2026\"\n",
    );
    write(
        &fixture.root.join("crates/app/src/main.sl"),
        "use widget::answer;\n\nfunc main() -> i32 { answer() }\n",
    );
    let added = output(
        command_with_server(&server)
            .arg("add")
            .arg("widget")
            .arg("--git")
            .arg("acme/widget")
            .arg("--package")
            .arg("app")
            .arg("--yes")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_success(&added);
    let manifest =
        std::fs::read_to_string(fixture.root.join("crates/app/seal.toml")).expect("manifest");
    assert!(
        manifest.contains(&format!(
            "widget = {{ path = \"../../deps/acme/widget/{SHA}\" }}"
        )),
        "{manifest}"
    );
    let run = output(
        command_with_server(&server)
            .arg("run")
            .arg("--project")
            .arg(&fixture.root),
    );
    assert_eq!(
        run.status.code(),
        Some(42),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

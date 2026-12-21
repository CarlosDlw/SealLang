//! Direct GitHub repository installation used before a hosted registry exists.
//!
//! A repository snapshot is resolved to an immutable commit, downloaded
//! through the GitHub REST API, extracted with the same safety limits as a
//! registry archive, and installed below `deps/<owner>/<repo>/<commit>/`.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;
use walkdir::WalkDir;

use crate::archive;
use crate::error::{RegistryError, RegistryResult};

const DEFAULT_API: &str = "https://api.github.com/";
const MARKER: &str = ".seal-github.toml";
const MAX_JSON: usize = 2 * 1024 * 1024;
const MAX_ARCHIVE: usize = 512 * 1024 * 1024;
const MAX_REV: usize = 256;
const MAX_SUBDIR: usize = 1024;
const MAX_TOKEN: usize = 4096;
const USER_AGENT: &str = concat!("seal/", env!("CARGO_PKG_VERSION"));

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A parsed GitHub repository source.
///
/// `parse` accepts `User/Name`, `https://github.com/User/Name`,
/// `https://github.com/User/Name.git`, and
/// `git@github.com:User/Name.git`. Owner and repository are normalized to
/// lowercase, matching GitHub's case-insensitive identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubSource {
    owner: String,
    repo: String,
    rev: Option<String>,
    subdir: Option<String>,
}

impl GitHubSource {
    /// Parses a repository spelling or URL.
    pub fn parse(input: &str) -> RegistryResult<Self> {
        let text = input.trim();
        if text.is_empty() {
            return Err(source_error("the GitHub repository cannot be empty"));
        }
        if text
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(source_error(
                "the GitHub repository contains whitespace or control characters",
            ));
        }
        let (owner, repo) = if let Some(rest) = text.strip_prefix("git@github.com:") {
            let rest = rest.strip_suffix(".git").unwrap_or(rest);
            split_owner_repo(rest)?
        } else if text.starts_with("https://") || text.starts_with("http://") {
            parse_repository_url(text)?
        } else if text.starts_with("github.com/") {
            parse_repository_url(&format!("https://{text}"))?
        } else if text.contains("://") {
            return Err(source_error(format!(
                "`{input}` is not a supported GitHub URL; use https://github.com/User/Name or User/Name"
            )));
        } else {
            split_owner_repo(text)?
        };
        Ok(Self {
            owner: owner.to_ascii_lowercase(),
            repo: repo.to_ascii_lowercase(),
            rev: None,
            subdir: None,
        })
    }

    /// Sets the branch, tag, or commit to install.
    pub fn with_rev(mut self, rev: Option<&str>) -> RegistryResult<Self> {
        self.rev = rev.map(validate_rev).transpose()?;
        Ok(self)
    }

    /// Sets the package subdirectory inside the repository snapshot.
    pub fn with_subdir(mut self, subdir: Option<&str>) -> RegistryResult<Self> {
        self.subdir = subdir.map(validate_subdir).transpose()?;
        Ok(self)
    }

    /// Returns the normalized repository owner.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Returns the normalized repository name.
    pub fn repo(&self) -> &str {
        &self.repo
    }

    /// Returns `owner/repo`.
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// Returns the requested revision, when one was supplied.
    pub fn rev(&self) -> Option<&str> {
        self.rev.as_deref()
    }

    /// Returns the package subdirectory inside the snapshot, when supplied.
    pub fn subdir(&self) -> Option<&str> {
        self.subdir.as_deref()
    }

    /// Returns the canonical browser URL.
    pub fn url(&self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.repo)
    }

    /// Returns the marker source string.
    pub fn source_string(&self) -> String {
        format!("github+{}", self.url())
    }
}

/// A verified GitHub snapshot installed inside the project.
#[derive(Clone, Debug)]
pub struct GitHubInstalled {
    /// The repository owner.
    pub owner: String,
    /// The repository name.
    pub repo: String,
    /// The resolved commit hash.
    pub commit: String,
    /// The requested revision, when one was supplied.
    pub rev: Option<String>,
    /// The archive SHA-256 digest, as `sha256:<hex>`.
    pub archive: String,
    /// The deterministic snapshot tree digest, as `sha256:<hex>`.
    pub tree: String,
    /// The package name declared by the installed manifest.
    pub package_name: String,
    /// The package version declared by the installed manifest.
    pub package_version: String,
    /// The snapshot directory relative to the project root.
    pub snapshot: String,
    /// The package directory relative to the project root.
    pub package_path: String,
    /// The absolute package root.
    pub package_root: PathBuf,
    /// Whether this call created the snapshot.
    pub created: bool,
}

/// Returns the managed snapshot directory that contains `package_root`.
///
/// The path must lie below `<project_root>/deps/<owner>/<repo>/<commit>/` and
/// the snapshot must carry a marker that matches that directory.
pub fn managed_snapshot(project_root: &Path, package_root: &Path) -> Option<PathBuf> {
    let project_root = project_root.canonicalize().ok()?;
    let package_root = package_root.canonicalize().ok()?;
    let relative = package_root.strip_prefix(&project_root).ok()?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => parts.push(name.to_str()?.to_owned()),
            _ => return None,
        }
    }
    if parts.len() < 4 || parts[0] != "deps" {
        return None;
    }
    let owner = &parts[1];
    let repo = &parts[2];
    let commit = &parts[3];
    if !is_commit_sha(commit) {
        return None;
    }
    let snapshot = project_root
        .join("deps")
        .join(owner)
        .join(repo)
        .join(commit);
    let text = std::fs::read_to_string(snapshot.join(MARKER)).ok()?;
    let marker: Marker = toml::from_str(&text).ok()?;
    let expected_source = format!("github+https://github.com/{owner}/{repo}");
    if marker.version != 1
        || marker.owner != *owner
        || marker.repo != *repo
        || marker.commit != *commit
        || marker.source != expected_source
    {
        return None;
    }
    Some(snapshot)
}

/// Resolves, downloads, verifies, and installs a GitHub repository snapshot.
///
/// The snapshot lives under `deps/<owner>/<repo>/<commit>/`. An existing
/// snapshot is reused only when its marker and tree digest match. An unmarked
/// directory is never overwritten (`E8089`).
pub fn install(
    project_root: &Path,
    source: &GitHubSource,
    offline: bool,
) -> RegistryResult<GitHubInstalled> {
    let base = api_base()?;
    let client = GitHubClient::new(offline)?;
    let commit = if offline {
        let Some(rev) = source.rev() else {
            return Err(RegistryError::offline(
                "offline GitHub installation needs an exact commit in `--rev`",
            ));
        };
        if !is_commit_sha(rev) {
            return Err(RegistryError::offline(format!(
                "`{rev}` is not an exact commit; offline GitHub installation needs a 40-character commit hash"
            )));
        }
        rev.to_ascii_lowercase()
    } else {
        resolve_commit(&client, &base, source)?
    };
    let destination = project_root
        .join("deps")
        .join(source.owner())
        .join(source.repo())
        .join(&commit);
    if destination.exists() {
        let marker = verify_installed(&destination, source, &commit)?;
        let (package_name, package_version) = validate_package(&destination, source, &commit)?;
        return Ok(installed(
            source,
            &commit,
            &marker,
            package_name,
            package_version,
            &destination,
            false,
        ));
    }
    if offline {
        return Err(RegistryError::offline(format!(
            "the GitHub snapshot `{}` at `{commit}` is not installed under `deps/`; run without `--offline`",
            source.full_name()
        )));
    }
    let tarball = api_url(
        &base,
        &["repos", source.owner(), source.repo(), "tarball", &commit],
    )?;
    let bytes = client.get(&tarball, "application/vnd.github+json", MAX_ARCHIVE)?;
    let archive_digest = digest_bytes(&bytes);
    let temporary_root = project_root.join("deps").join(".tmp");
    std::fs::create_dir_all(&temporary_root).map_err(|error| {
        RegistryError::cache(format!(
            "cannot create `{}`: {error}",
            temporary_root.display()
        ))
    })?;
    let staging = temporary_root.join(format!(
        "snapshot-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> RegistryResult<GitHubInstalled> {
        archive::extract_github_archive(&bytes, &staging)?;
        let (package_name, package_version) = validate_package(&staging, source, &commit)?;
        let tree = tree_digest(&staging)?;
        let marker = Marker {
            version: 1,
            source: source.source_string(),
            owner: source.owner().to_owned(),
            repo: source.repo().to_owned(),
            rev: source.rev().map(ToOwned::to_owned),
            commit: commit.clone(),
            archive: archive_digest.clone(),
            tree: tree.clone(),
        };
        let text = toml::to_string_pretty(&marker).map_err(|error| {
            RegistryError::cache(format!("cannot encode the GitHub marker: {error}"))
        })?;
        std::fs::write(staging.join(MARKER), text).map_err(|error| {
            RegistryError::cache(format!(
                "cannot write the marker in `{}`: {error}",
                staging.display()
            ))
        })?;
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                RegistryError::cache(format!("cannot create `{}`: {error}", parent.display()))
            })?;
        }
        match std::fs::rename(&staging, &destination) {
            Ok(()) => {}
            Err(_error) if destination.exists() => {
                let _ = std::fs::remove_dir_all(&staging);
                let marker = verify_installed(&destination, source, &commit)?;
                let (package_name, package_version) =
                    validate_package(&destination, source, &commit)?;
                return Ok(installed(
                    source,
                    &commit,
                    &marker,
                    package_name,
                    package_version,
                    &destination,
                    false,
                ));
            }
            Err(error) => {
                return Err(RegistryError::cache(format!(
                    "cannot install the GitHub snapshot at `{}`: {error}",
                    destination.display()
                )));
            }
        }
        Ok(GitHubInstalled {
            owner: source.owner().to_owned(),
            repo: source.repo().to_owned(),
            commit: commit.clone(),
            rev: source.rev().map(ToOwned::to_owned),
            archive: archive_digest.clone(),
            tree: tree.clone(),
            package_name,
            package_version,
            snapshot: snapshot_relative(source, &commit),
            package_path: package_relative(source, &commit),
            package_root: package_root(&destination, source),
            created: true,
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_dir(&temporary_root);
        let _ = std::fs::remove_dir(project_root.join("deps"));
    } else {
        let _ = std::fs::remove_dir(&temporary_root);
    }
    result
}

fn installed(
    source: &GitHubSource,
    commit: &str,
    marker: &Marker,
    package_name: String,
    package_version: String,
    destination: &Path,
    created: bool,
) -> GitHubInstalled {
    GitHubInstalled {
        owner: source.owner().to_owned(),
        repo: source.repo().to_owned(),
        commit: commit.to_owned(),
        rev: source.rev().map(ToOwned::to_owned),
        archive: marker.archive.clone(),
        tree: marker.tree.clone(),
        package_name,
        package_version,
        snapshot: snapshot_relative(source, commit),
        package_path: package_relative(source, commit),
        package_root: package_root(destination, source),
        created,
    }
}

fn snapshot_relative(source: &GitHubSource, commit: &str) -> String {
    format!("deps/{}/{}/{}", source.owner(), source.repo(), commit)
}

fn package_relative(source: &GitHubSource, commit: &str) -> String {
    match source.subdir() {
        Some(subdir) => format!("{}/{subdir}", snapshot_relative(source, commit)),
        None => snapshot_relative(source, commit),
    }
}

fn package_root(snapshot: &Path, source: &GitHubSource) -> PathBuf {
    match source.subdir() {
        Some(subdir) => {
            let mut path = snapshot.to_path_buf();
            for component in subdir.split('/') {
                path.push(component);
            }
            path
        }
        None => snapshot.to_path_buf(),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Marker {
    version: u32,
    source: String,
    owner: String,
    repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rev: Option<String>,
    commit: String,
    archive: String,
    tree: String,
}

fn verify_installed(
    destination: &Path,
    source: &GitHubSource,
    commit: &str,
) -> RegistryResult<Marker> {
    let path = destination.join(MARKER);
    let text = std::fs::read_to_string(&path).map_err(|error| {
        RegistryError::cache(format!(
            "the snapshot `{}` has no valid `{MARKER}` marker ({error}); refusing to overwrite an unmarked directory",
            destination.display()
        ))
    })?;
    let marker: Marker = toml::from_str(&text).map_err(|error| {
        RegistryError::cache(format!(
            "the snapshot `{}` has an invalid `{MARKER}` marker: {error}",
            destination.display()
        ))
    })?;
    if marker.version != 1 {
        return Err(RegistryError::cache(format!(
            "the snapshot `{}` uses marker format {}, but this client understands 1",
            destination.display(),
            marker.version
        )));
    }
    if marker.source != source.source_string()
        || marker.owner != source.owner()
        || marker.repo != source.repo()
        || marker.commit != commit
    {
        return Err(RegistryError::cache(format!(
            "the snapshot `{}` does not belong to `{}` at `{commit}`",
            destination.display(),
            source.full_name()
        )));
    }
    if !valid_digest(&marker.archive) || !valid_digest(&marker.tree) {
        return Err(RegistryError::cache(format!(
            "the snapshot `{}` has an invalid digest in its marker",
            destination.display()
        )));
    }
    let actual = tree_digest(destination)?;
    if actual != marker.tree {
        return Err(RegistryError::cache(format!(
            "the snapshot `{}` does not match its recorded tree digest; remove it and reinstall",
            destination.display()
        )));
    }
    Ok(marker)
}

fn validate_package(
    snapshot: &Path,
    source: &GitHubSource,
    commit: &str,
) -> RegistryResult<(String, String)> {
    let root = package_root(snapshot, source);
    let manifest_path = root.join("seal.toml");
    if !manifest_path.is_file() {
        let location = match source.subdir() {
            Some(subdir) => format!(" at `{subdir}`"),
            None => String::new(),
        };
        return Err(RegistryError::archive(format!(
            "the GitHub repository `{}` at `{commit}` has no `seal.toml`{location}",
            source.full_name()
        )));
    }
    let loaded = seal_manifest::load(&manifest_path).map_err(|error| {
        RegistryError::archive(format!(
            "the GitHub repository `{}` at `{commit}` has an invalid `seal.toml`: {error}",
            source.full_name()
        ))
    })?;
    let package = loaded.manifest.package.as_ref().ok_or_else(|| {
        RegistryError::archive(format!(
            "the GitHub repository `{}` at `{commit}` has no `[package]` table in `seal.toml`",
            source.full_name()
        ))
    })?;
    if matches!(package.name.as_str(), "core" | "std") {
        return Err(RegistryError::archive(format!(
            "the package name `{}` is reserved for the standard library; rename the package",
            package.name
        )));
    }
    let version = semver::Version::parse(&package.version).map_err(|error| {
        RegistryError::archive(format!(
            "the package `{}` in `{}` has the invalid version `{}`: {error}",
            package.name,
            source.full_name(),
            package.version
        ))
    })?;
    Ok((package.name.clone(), version.to_string()))
}

fn tree_digest(root: &Path) -> RegistryResult<String> {
    let mut files = Vec::new();
    for entry in WalkDir::new(root).follow_links(false) {
        let entry = entry.map_err(|error| {
            RegistryError::cache(format!("cannot walk `{}`: {error}", root.display()))
        })?;
        let file_type = entry.file_type();
        if file_type.is_symlink() {
            return Err(RegistryError::cache(format!(
                "the snapshot `{}` contains the symbolic link `{}`",
                root.display(),
                entry.path().display()
            )));
        }
        if file_type.is_dir() {
            continue;
        }
        if !file_type.is_file() {
            return Err(RegistryError::cache(format!(
                "the snapshot `{}` contains the special file `{}`",
                root.display(),
                entry.path().display()
            )));
        }
        let relative = entry.path().strip_prefix(root).map_err(|_| {
            RegistryError::cache(format!("`{}` is outside its root", entry.path().display()))
        })?;
        if relative == Path::new(MARKER) {
            continue;
        }
        files.push((relative.to_path_buf(), entry.path().to_path_buf()));
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = Sha256::new();
    for (relative, path) in files {
        let name = relative.to_string_lossy().replace('\\', "/");
        hasher.update(name.as_bytes());
        hasher.update([0]);
        let bytes = std::fs::read(&path).map_err(|error| {
            RegistryError::cache(format!("cannot read `{}`: {error}", path.display()))
        })?;
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .map(|meta| meta.permissions().mode() & 0o111)
                .unwrap_or(0);
            hasher.update([if mode != 0 { 1 } else { 0 }]);
        }
    }
    Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
}

fn digest_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn valid_digest(text: &str) -> bool {
    let Some(hex) = text.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn resolve_commit(
    client: &GitHubClient,
    base: &Url,
    source: &GitHubSource,
) -> RegistryResult<String> {
    if let Some(rev) = source.rev()
        && is_commit_sha(rev)
    {
        return Ok(rev.to_ascii_lowercase());
    }
    let reference = source.rev().unwrap_or("HEAD");
    let url = api_url(
        base,
        &["repos", source.owner(), source.repo(), "commits", reference],
    )?;
    let body = client.get(&url, "application/vnd.github+json", MAX_JSON)?;
    parse_commit_json(&body, source)
}

fn parse_commit_json(body: &[u8], source: &GitHubSource) -> RegistryResult<String> {
    #[derive(Deserialize)]
    struct CommitPayload {
        sha: String,
    }
    let payload: CommitPayload = serde_json::from_slice(body).map_err(|error| {
        RegistryError::index(format!(
            "GitHub returned an invalid commit document for `{}`: {error}",
            source.full_name()
        ))
    })?;
    let sha = payload.sha.to_ascii_lowercase();
    if !is_commit_sha(&sha) {
        return Err(RegistryError::index(format!(
            "GitHub returned the invalid commit `{}` for `{}`",
            payload.sha,
            source.full_name()
        )));
    }
    Ok(sha)
}

fn is_commit_sha(text: &str) -> bool {
    (text.len() == 40 || text.len() == 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

struct GitHubClient {
    agent: ureq::Agent,
    token: Option<String>,
    offline: bool,
}

impl GitHubClient {
    fn new(offline: bool) -> RegistryResult<Self> {
        let token = github_token()?;
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .max_redirects(5)
            .build();
        Ok(Self {
            agent: ureq::Agent::new_with_config(config),
            token,
            offline,
        })
    }

    fn get(&self, url: &Url, accept: &str, limit: usize) -> RegistryResult<Vec<u8>> {
        if self.offline {
            return Err(RegistryError::offline(format!(
                "`{url}` requires network access; run without `--offline`"
            )));
        }
        let mut last_error = None;
        for attempt in 0..3 {
            let mut request = self
                .agent
                .get(url.as_str())
                .header("User-Agent", USER_AGENT)
                .header("Accept", accept);
            if url.host_str() == Some("api.github.com") || accept == "application/vnd.github+json" {
                request = request.header("X-GitHub-Api-Version", "2022-11-28");
            }
            if let Some(token) = &self.token {
                request = request.header("Authorization", format!("Bearer {token}"));
            }
            match request.call() {
                Ok(mut response) => {
                    let status = response.status().as_u16();
                    if status == 200 {
                        return response
                            .body_mut()
                            .with_config()
                            .limit(limit as u64)
                            .read_to_vec()
                            .map_err(|error| {
                                RegistryError::new(
                                    "E8038",
                                    format!(
                                        "cannot read `{url}` within the {limit} byte limit: {error}"
                                    ),
                                )
                            });
                    }
                    if status == 404 {
                        return Err(RegistryError::index(format!(
                            "GitHub has no repository, revision, or archive at `{url}`; check the source and access"
                        )));
                    }
                    if status == 401 || status == 403 {
                        let rate = response
                            .headers()
                            .get("x-ratelimit-remaining")
                            .and_then(|value| value.to_str().ok());
                        let message = if rate == Some("0") {
                            format!(
                                "GitHub rate limit reached for `{url}`; set GITHUB_TOKEN to raise the limit"
                            )
                        } else {
                            format!(
                                "GitHub rejected the request to `{url}`; set GITHUB_TOKEN for a private repository"
                            )
                        };
                        return Err(RegistryError::credentials(message));
                    }
                    if matches!(status, 429 | 500 | 502 | 503 | 504) && attempt + 1 < 3 {
                        last_error = Some(RegistryError::index(format!(
                            "GitHub returned HTTP {status} for `{url}`"
                        )));
                        std::thread::sleep(Duration::from_millis(100 * (1 << attempt)));
                        continue;
                    }
                    return Err(RegistryError::index(format!(
                        "GitHub returned HTTP {status} for `{url}`"
                    )));
                }
                Err(error) if attempt + 1 < 3 => {
                    last_error = Some(RegistryError::index(format!(
                        "cannot fetch `{url}`: {error}"
                    )));
                    std::thread::sleep(Duration::from_millis(100 * (1 << attempt)));
                }
                Err(error) => {
                    return Err(RegistryError::index(format!(
                        "cannot fetch `{url}`: {error}"
                    )));
                }
            }
        }
        Err(last_error.unwrap_or_else(|| RegistryError::index(format!("cannot fetch `{url}`"))))
    }
}

fn github_token() -> RegistryResult<Option<String>> {
    for name in ["GITHUB_TOKEN", "GH_TOKEN"] {
        let Ok(value) = std::env::var(name) else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        if value.len() > MAX_TOKEN
            || value
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
        {
            return Err(RegistryError::credentials(format!(
                "the `{name}` environment variable contains invalid characters"
            )));
        }
        return Ok(Some(value));
    }
    Ok(None)
}

fn api_base() -> RegistryResult<Url> {
    let text = std::env::var("SEAL_GITHUB_API_URL")
        .ok()
        .unwrap_or_else(|| DEFAULT_API.to_owned());
    let mut url = Url::parse(&text).map_err(|error| {
        RegistryError::config(format!("invalid `SEAL_GITHUB_API_URL` `{text}`: {error}"))
    })?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(RegistryError::config(
            "`SEAL_GITHUB_API_URL` must not embed credentials",
        ));
    }
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&url) => {}
        "http" => {
            return Err(RegistryError::config(
                "`SEAL_GITHUB_API_URL` must use HTTPS; plain HTTP is allowed only for a loopback test server",
            ));
        }
        scheme => {
            return Err(RegistryError::config(format!(
                "`SEAL_GITHUB_API_URL` uses the unsupported scheme `{scheme}`"
            )));
        }
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(RegistryError::config(
            "`SEAL_GITHUB_API_URL` must not contain a query or fragment",
        ));
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

fn is_loopback(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
    )
}

fn api_url(base: &Url, segments: &[&str]) -> RegistryResult<Url> {
    let mut url = base.clone();
    url.path_segments_mut()
        .map_err(|()| RegistryError::config("the GitHub API base cannot have a path"))?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

fn source_error(message: impl Into<String>) -> RegistryError {
    RegistryError::new("E8024", message)
}

fn parse_repository_url(text: &str) -> RegistryResult<(String, String)> {
    let url = Url::parse(text)
        .map_err(|error| source_error(format!("`{text}` is not a valid GitHub URL: {error}")))?;
    if url.scheme() != "https" {
        return Err(source_error(
            "GitHub repository URLs must use https://github.com/User/Name",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(source_error(
            "a GitHub repository URL must not embed credentials",
        ));
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    if host != "github.com" && host != "www.github.com" {
        return Err(source_error(format!(
            "`{text}` is not a github.com repository URL"
        )));
    }
    if url.port().is_some() {
        return Err(source_error("a GitHub repository URL must not name a port"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(source_error(
            "a GitHub repository URL must not contain a query or fragment",
        ));
    }
    let path = url.path().trim_matches('/');
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() != 2 || segments.iter().any(|segment| segment.is_empty()) {
        return Err(source_error(format!(
            "`{text}` does not name a repository root; use https://github.com/User/Name and pass --rev/--path for other views"
        )));
    }
    let repo = segments[1].strip_suffix(".git").unwrap_or(segments[1]);
    validate_segment(segments[0], "owner")?;
    validate_segment(repo, "repository")?;
    Ok((segments[0].to_owned(), repo.to_owned()))
}

fn split_owner_repo(text: &str) -> RegistryResult<(String, String)> {
    let mut parts = text.split('/');
    let owner = parts.next().unwrap_or("");
    let repo = parts.next().unwrap_or("");
    if parts.next().is_some() || owner.is_empty() || repo.is_empty() {
        return Err(source_error(format!(
            "`{text}` is not a GitHub repository; use User/Name or https://github.com/User/Name"
        )));
    }
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    validate_segment(owner, "owner")?;
    validate_segment(repo, "repository")?;
    Ok((owner.to_owned(), repo.to_owned()))
}

fn validate_segment(segment: &str, kind: &str) -> RegistryResult<()> {
    if segment.is_empty()
        || segment.len() > 100
        || segment == "."
        || segment == ".."
        || !segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(source_error(format!(
            "`{segment}` is not a valid GitHub {kind} name"
        )));
    }
    Ok(())
}

fn validate_rev(rev: &str) -> RegistryResult<String> {
    if rev.is_empty()
        || rev.len() > MAX_REV
        || rev
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        || rev.contains("..")
        || rev.contains("@{")
        || rev.ends_with(".lock")
        || rev.starts_with('/')
        || rev.ends_with('/')
        || rev.starts_with('-')
        || rev
            .chars()
            .any(|character| matches!(character, '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
        || rev
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(source_error(format!(
            "`{rev}` is not a valid GitHub revision"
        )));
    }
    Ok(rev.to_owned())
}

fn validate_subdir(subdir: &str) -> RegistryResult<String> {
    let text = subdir.trim();
    let text = text.trim_end_matches('/');
    if text.is_empty() || text.len() > MAX_SUBDIR {
        return Err(source_error(format!(
            "`{subdir}` is not a valid repository subdirectory"
        )));
    }
    if text.starts_with('/')
        || text.contains('\\')
        || text.chars().any(char::is_control)
        || text
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(source_error(format!(
            "`{subdir}` is not a valid repository subdirectory"
        )));
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_spellings_normalize_to_owner_and_repo() {
        for input in [
            "User/Name",
            "user/name",
            "https://github.com/User/Name",
            "https://github.com/User/Name/",
            "https://github.com/User/Name.git",
            "https://www.github.com/user/name",
            "github.com/User/Name",
            "git@github.com:User/Name.git",
        ] {
            let source = GitHubSource::parse(input).unwrap_or_else(|error| {
                panic!("{input} should parse: {error}");
            });
            assert_eq!(source.full_name(), "user/name", "{input}");
            assert_eq!(source.url(), "https://github.com/user/name");
        }
    }

    #[test]
    fn invalid_repository_spellings_are_rejected() {
        for input in [
            "",
            "   ",
            "justone",
            "a/b/c",
            "a/..",
            "../b",
            "a/b c",
            "http://github.com/a/b",
            "https://user:secret@github.com/a/b",
            "https://gitlab.com/a/b",
            "https://github.com/a/b/tree/main",
            "https://github.com/a/b?x=1",
            "git@gitlab.com:a/b.git",
            "ftp://github.com/a/b",
        ] {
            let error = GitHubSource::parse(input).unwrap_err();
            assert_eq!(error.code(), "E8024", "{input}: {error}");
            assert!(!error.message().contains("secret"), "{input}: {error}");
        }
    }

    #[test]
    fn revisions_and_subdirectories_are_validated() {
        let source = GitHubSource::parse("user/name").unwrap();
        let with = source
            .clone()
            .with_rev(Some("v1.2.3"))
            .unwrap()
            .with_subdir(Some("packages/lib/"))
            .unwrap();
        assert_eq!(with.rev(), Some("v1.2.3"));
        assert_eq!(with.subdir(), Some("packages/lib"));
        assert_eq!(
            package_relative(&with, "abc"),
            "deps/user/name/abc/packages/lib"
        );
        for rev in [
            "", "a b", "a..b", "a/../b", "/main", "main/", "-main", "a~b", "a^.b",
        ] {
            let error = source.clone().with_rev(Some(rev)).unwrap_err();
            assert_eq!(error.code(), "E8024", "{rev}: {error}");
        }
        for path in ["", "/root", "../escape", "a//b", "a\\b", ".", "a/./b"] {
            let error = source.clone().with_subdir(Some(path)).unwrap_err();
            assert_eq!(error.code(), "E8024", "{path}: {error}");
        }
    }

    #[test]
    fn commit_documents_are_validated() {
        let source = GitHubSource::parse("user/name").unwrap();
        let sha = "D4B4F4137B1C173631ADA92A8A43BC59F3AE5727";
        assert_eq!(
            parse_commit_json(format!("{{\"sha\":\"{sha}\"}}").as_bytes(), &source).unwrap(),
            sha.to_ascii_lowercase()
        );
        for body in [
            &b"not json"[..],
            &b"{\"sha\":\"short\"}"[..],
            &b"{\"sha\":\"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz\"}"[..],
        ] {
            let error = parse_commit_json(body, &source).unwrap_err();
            assert_eq!(error.code(), "E8025", "{error}");
        }
    }

    #[test]
    fn digests_require_lowercase_sha256_hex() {
        assert!(valid_digest(&digest_bytes(b"hello")));
        assert!(!valid_digest("sha256:abc"));
        assert!(!valid_digest("md5:abc"));
        assert!(!valid_digest(&format!("sha256:{}", "A".repeat(64))));
    }

    #[test]
    fn managed_snapshots_require_a_matching_marker() {
        let root = std::env::temp_dir().join(format!(
            "seal-github-managed-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let commit = "a".repeat(40);
        let snapshot = root.join("deps/acme/widget").join(&commit);
        let package = snapshot.join("crates/pkg");
        std::fs::create_dir_all(&package).unwrap();
        assert!(managed_snapshot(&root, &package).is_none());
        let marker = Marker {
            version: 1,
            source: "github+https://github.com/acme/widget".to_owned(),
            owner: "acme".to_owned(),
            repo: "widget".to_owned(),
            rev: Some("main".to_owned()),
            commit: commit.clone(),
            archive: digest_bytes(b"archive"),
            tree: digest_bytes(b"tree"),
        };
        std::fs::write(
            snapshot.join(MARKER),
            toml::to_string_pretty(&marker).unwrap(),
        )
        .unwrap();
        assert_eq!(
            managed_snapshot(&root, &package),
            Some(snapshot.canonicalize().unwrap())
        );
        let mismatched = Marker {
            owner: "other".to_owned(),
            ..marker
        };
        std::fs::write(
            snapshot.join(MARKER),
            toml::to_string_pretty(&mismatched).unwrap(),
        )
        .unwrap();
        assert!(managed_snapshot(&root, &package).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}

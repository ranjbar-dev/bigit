//! Hardened Git network operations against user-supplied remotes (pull and push mirrors,
//! imports by URL). Git's own HTTP client cannot use `SafeClient`, so the same policy is
//! enforced around the process instead:
//!
//! * the caller vets the URL with `SafeClient::vet` (scheme, canonical host, no userinfo,
//!   every resolved address public or allowlisted) and passes the vetted addresses; Git is
//!   pinned to them with `http.curloptResolve`, so it never resolves the name itself (no
//!   DNS rebinding between the check and the connection). Git before 2.37 ignores that
//!   key silently, so remote operations refuse to run on an older Git
//!   ([`git_version_supported`]);
//! * redirects are never followed (`http.followRedirects=false`), so a remote cannot
//!   bounce the request to an internal address;
//! * only `https` (and `http` when the caller allows it for an allowlisted destination)
//!   is enabled: `protocol.allow=never` plus `GIT_ALLOW_PROTOCOL`, so `file://`, `ext::`,
//!   `ssh` and `git://` are refused by Git as well as by the URL check;
//! * no system or global configuration, no credential helpers, no askpass, no prompts,
//!   no proxies from the environment (the environment is cleared), no hooks, no
//!   submodule recursion, object checks on (`fetch.fsckObjects`);
//! * credentials go in an `Authorization` header passed through the environment
//!   (`GIT_CONFIG_*`), never in the URL or the argument list;
//! * a deadline kills the process, and a fetch that writes more than `max_bytes` of pack
//!   data is killed (packs are always kept, `fetch.unpackLimit=1`, so the growth of
//!   `objects/pack` is the received size);
//! * Git's output is never returned: failures are reduced to a fixed classification,
//!   so remote text and URLs never reach logs or API responses.
use crate::error::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_core::net::target::Url;
use secrecy::{ExposeSecret, SecretString};
use std::{
    fmt,
    io::Read,
    net::IpAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

/// Username and password (or token) for HTTP Basic authentication.
pub struct Credentials {
    pub username: String,
    pub password: SecretString,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials(..)")
    }
}

/// A vetted remote: the URL (no userinfo) and the addresses it may be reached at.
pub struct Remote {
    url: String,
    resolve: Option<String>,
    plain_http: bool,
    auth: Option<SecretString>,
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Remote").field("url", &self.url).finish()
    }
}

/// Why a remote operation failed. The variants are fixed classes; no remote output is kept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoteError {
    #[error("the remote URL is not allowed")]
    Invalid,
    #[error("authentication failed")]
    Auth,
    #[error("repository not found")]
    NotFound,
    #[error("the remote answered with a redirect, which is not followed")]
    Redirect,
    #[error("could not connect to the remote")]
    Connect,
    #[error("TLS verification failed")]
    Tls,
    #[error("the operation timed out")]
    Timeout,
    #[error("the remote repository exceeds the size limit")]
    TooLarge,
    #[error("the remote rejected the update")]
    Rejected,
    #[error("the Git operation failed")]
    Failed,
    #[error("the local repository is unavailable")]
    Storage,
    /// The installed Git cannot pin the vetted addresses (`http.curloptResolve`).
    #[error("the server's Git is too old for remote operations (2.37 or newer is required)")]
    GitTooOld,
}

/// The oldest Git that honours `http.curloptResolve` (added in Git 2.37.0). An older Git
/// ignores the unknown key and resolves the host itself, which reopens DNS rebinding.
pub const MIN_GIT_VERSION: (u32, u32, u32) = (2, 37, 0);

/// `major.minor.patch` of `git --version` output (`git version 2.43.0`,
/// `git version 2.39.3 (Apple Git-145)`, `git version 2.45.1.windows.1`, `2.37.0.rc1`).
pub fn parse_git_version(output: &str) -> Option<(u32, u32, u32)> {
    let version = output.trim().strip_prefix("git version ")?;
    let version = version.split_whitespace().next()?;
    let mut parts = version.split('.');
    let mut number = |required: bool| -> Option<u32> {
        match parts.next() {
            Some(p) => {
                let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
                if digits.is_empty() {
                    if required { None } else { Some(0) }
                } else {
                    digits.parse().ok()
                }
            }
            None if required => None,
            None => Some(0),
        }
    };
    Some((number(true)?, number(true)?, number(false)?))
}

/// Whether a `git --version` output is new enough for remote operations.
pub fn version_supported(output: &str) -> bool {
    parse_git_version(output).is_some_and(|v| v >= MIN_GIT_VERSION)
}

/// The installed Git's version output, read once per process (blocking).
pub fn git_version() -> Option<&'static str> {
    static VERSION: OnceLock<Option<String>> = OnceLock::new();
    VERSION
        .get_or_init(|| {
            let out = crate::repo::command(Path::new("."))
                .arg("--version")
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        })
        .as_deref()
}

/// Whether the installed Git can run remote operations safely (checked once, blocking).
/// When it cannot, every fetch, push and `ls-remote` fails with [`RemoteError::GitTooOld`].
pub fn git_version_supported() -> bool {
    git_version().is_some_and(version_supported)
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub timeout: Duration,
    /// Most pack bytes a fetch may write.
    pub max_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(600),
            max_bytes: 2 * 1024 * 1024 * 1024,
        }
    }
}

impl Remote {
    /// `url` must already be vetted (http or https, canonical host, no userinfo); `port`
    /// and `addresses` are what vetting returned. Plain `http` must be explicitly allowed
    /// (allowlisted destinations only).
    pub fn new(
        url: &Url,
        port: u16,
        addresses: &[IpAddr],
        allow_http: bool,
        credentials: Option<&Credentials>,
    ) -> std::result::Result<Self, RemoteError> {
        let plain_http = match url.scheme() {
            "https" => false,
            "http" if allow_http => true,
            _ => return Err(RemoteError::Invalid),
        };
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || addresses.is_empty()
            || url.as_str().len() > 2048
            || url
                .as_str()
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(RemoteError::Invalid);
        }
        let host = url.host_str().ok_or(RemoteError::Invalid)?;
        let resolve = match url.host() {
            Some(url::Host::Domain(name)) => {
                if name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
                {
                    return Err(RemoteError::Invalid);
                }
                let list = addresses
                    .iter()
                    .map(|ip| match ip {
                        IpAddr::V4(v4) => v4.to_string(),
                        IpAddr::V6(v6) => format!("[{v6}]"),
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                Some(format!("{host}:{port}:{list}"))
            }
            // A literal address: nothing to resolve, and it must be the vetted one.
            Some(url::Host::Ipv4(v4)) if addresses == [IpAddr::V4(v4)] => None,
            Some(url::Host::Ipv6(v6)) if addresses == [IpAddr::V6(v6)] => None,
            _ => return Err(RemoteError::Invalid),
        };
        if url.port_or_known_default() != Some(port) {
            return Err(RemoteError::Invalid);
        }
        let auth = credentials
            .map(|c| {
                if c.username.contains(':')
                    || c.username.len() > 255
                    || c.password.expose_secret().len() > 1024
                    || c.username
                        .chars()
                        .chain(c.password.expose_secret().chars())
                        .any(char::is_control)
                {
                    return Err(RemoteError::Invalid);
                }
                let raw = format!("{}:{}", c.username, c.password.expose_secret());
                Ok(SecretString::from(format!(
                    "Authorization: Basic {}",
                    STANDARD.encode(raw)
                )))
            })
            .transpose()?;
        Ok(Self {
            url: url.as_str().to_owned(),
            resolve,
            plain_http,
            auth,
        })
    }

    /// The hardened command for `repo` talking to this remote.
    fn command(&self, repo: &Path) -> Command {
        let mut cmd = crate::repo::command(repo);
        let protocols = if self.plain_http {
            "http:https"
        } else {
            "https"
        };
        cmd.env("GIT_ALLOW_PROTOCOL", protocols)
            .env("GIT_PROTOCOL_FROM_USER", "0")
            .args([
                "-c",
                "protocol.git.allow=never",
                "-c",
                if self.plain_http {
                    "protocol.http.allow=always"
                } else {
                    "protocol.http.allow=never"
                },
                "-c",
                "protocol.https.allow=always",
                "-c",
                "http.followRedirects=false",
                "-c",
                "http.sslVerify=true",
                "-c",
                "http.proxy=",
                "-c",
                "http.emptyAuth=false",
                "-c",
                "http.lowSpeedLimit=1024",
                "-c",
                "http.lowSpeedTime=60",
                "-c",
                "credential.helper=",
                "-c",
                "core.askPass=",
                "-c",
                "core.hooksPath=disabled-hooks",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "gc.auto=0",
                "-c",
                "maintenance.auto=false",
                "-c",
                "fetch.writeCommitGraph=false",
                "-c",
                "fetch.fsckObjects=true",
                "-c",
                "transfer.fsckObjects=true",
                "-c",
                "fetch.unpackLimit=1",
                "-c",
                "transfer.unpackLimit=1",
                "-c",
                "submodule.recurse=false",
                "-c",
                "fetch.recurseSubmodules=false",
                "-c",
                "push.recurseSubmodules=no",
                "-c",
                "push.gpgSign=false",
                "-c",
                "push.followTags=false",
            ]);
        if let Some(resolve) = &self.resolve {
            cmd.arg("-c").arg(format!("http.curloptResolve={resolve}"));
        }
        if let Some(header) = &self.auth {
            cmd.env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "http.extraHeader")
                .env("GIT_CONFIG_VALUE_0", header.expose_secret());
        }
        cmd
    }

    /// `git fetch` of `refspecs` (validated by the caller) into `repo`.
    pub fn fetch(
        &self,
        repo: &Path,
        refspecs: &[String],
        limits: Limits,
    ) -> std::result::Result<(), RemoteError> {
        if !git_version_supported() {
            return Err(RemoteError::GitTooOld);
        }
        if refspecs.is_empty() || refspecs.iter().any(|r| !refspec_valid(r)) {
            return Err(RemoteError::Invalid);
        }
        let mut cmd = self.command(repo);
        cmd.args([
            "fetch",
            "--quiet",
            "--no-tags",
            "--prune",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-auto-gc",
            "--no-auto-maintenance",
            "--end-of-options",
            &self.url,
        ])
        .args(refspecs);
        run(cmd, repo, limits, 0).map(|_| ()).map_err(Into::into)
    }

    /// `git push --porcelain` of `refspecs`; returns the refs the remote rejected.
    pub fn push(
        &self,
        repo: &Path,
        refspecs: &[String],
        prune: bool,
        limits: Limits,
    ) -> std::result::Result<Vec<String>, RemoteError> {
        if !git_version_supported() {
            return Err(RemoteError::GitTooOld);
        }
        if refspecs.is_empty() || refspecs.iter().any(|r| !refspec_valid(r)) {
            return Err(RemoteError::Invalid);
        }
        let mut cmd = self.command(repo);
        cmd.args(["push", "--porcelain", "--no-verify", "--no-signed"]);
        if prune {
            cmd.arg("--prune");
        }
        cmd.args(["--end-of-options", &self.url]).args(refspecs);
        let (ok, stdout) = match run(cmd, repo, limits, 1 << 20) {
            Ok(out) => (true, out),
            Err(Failure::Exit(out)) => (false, out),
            Err(Failure::Class(e)) => return Err(e),
        };
        let mut rejected = Vec::new();
        for line in String::from_utf8_lossy(&stdout).lines() {
            let mut fields = line.split('\t');
            if let (Some("!"), Some(spec)) = (fields.next(), fields.next()) {
                let target = spec.rsplit_once(':').map_or(spec, |(_, to)| to);
                if rejected.len() < 1000 {
                    rejected.push(target.to_owned());
                }
            }
        }
        if !ok && rejected.is_empty() {
            return Err(RemoteError::Failed);
        }
        Ok(rejected)
    }

    /// The remote's default branch (`HEAD` symref), if it advertises one.
    pub fn default_branch(
        &self,
        repo: &Path,
        limits: Limits,
    ) -> std::result::Result<Option<String>, RemoteError> {
        if !git_version_supported() {
            return Err(RemoteError::GitTooOld);
        }
        let mut cmd = self.command(repo);
        cmd.args([
            "ls-remote",
            "--symref",
            "--end-of-options",
            &self.url,
            "HEAD",
        ]);
        let out = run(cmd, repo, limits, 64 * 1024).map_err(RemoteError::from)?;
        Ok(String::from_utf8_lossy(&out).lines().find_map(|l| {
            let target = l.strip_prefix("ref: refs/heads/")?.strip_suffix("\tHEAD")?;
            bigit_core::refs::valid(target, false).then(|| target.to_owned())
        }))
    }
}

/// `+src:dst` refspecs over `refs/` (globs allowed), nothing else.
fn refspec_valid(spec: &str) -> bool {
    let spec = spec.strip_prefix('+').unwrap_or(spec);
    let Some((src, dst)) = spec.split_once(':') else {
        return false;
    };
    let side = |s: &str| {
        s.starts_with("refs/")
            && s.len() <= 1024
            && s.matches('*').count() <= 1
            && !s.contains("..")
            && !s.contains("//")
            && !s.ends_with('/')
            && s.bytes().all(|b| {
                b.is_ascii_graphic() && !matches!(b, b'~' | b'^' | b':' | b'?' | b'[' | b'\\')
            })
    };
    side(src) && side(dst) && src.matches('*').count() == dst.matches('*').count()
}

enum Failure {
    /// Non-zero exit; stdout as far as it was read.
    Exit(Vec<u8>),
    Class(RemoteError),
}

impl From<Failure> for RemoteError {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Exit(_) => RemoteError::Failed,
            Failure::Class(e) => e,
        }
    }
}

fn pack_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok()?.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

fn classify(stderr: &str) -> RemoteError {
    let s = stderr.to_ascii_lowercase();
    if s.contains("returned error: 401")
        || s.contains("returned error: 403")
        || s.contains("authentication failed")
        || s.contains("could not read username")
        || s.contains("could not read password")
        || s.contains("access denied")
    {
        RemoteError::Auth
    } else if s.contains("returned error: 30") || s.contains("redirect") {
        RemoteError::Redirect
    } else if s.contains("returned error: 404")
        || s.contains("not found")
        || s.contains("does not appear to be a git repository")
    {
        RemoteError::NotFound
    } else if s.contains("ssl") || s.contains("certificate") || s.contains("tls") {
        RemoteError::Tls
    } else if s.contains("failed to connect")
        || s.contains("couldn't connect")
        || s.contains("could not resolve")
        || s.contains("connection refused")
        || s.contains("timed out")
    {
        RemoteError::Connect
    } else {
        RemoteError::Failed
    }
}

/// Kills Git and the helpers it started (`git-remote-https`, `fetch-pack`, `index-pack`):
/// killing only the top process would leave a transfer running.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Runs a network Git process with the deadline and the pack size watchdog. Returns at
/// most `max_stdout` bytes of standard output.
fn run(
    mut cmd: Command,
    repo: &Path,
    limits: Limits,
    max_stdout: usize,
) -> std::result::Result<Vec<u8>, Failure> {
    let packs: PathBuf = repo.join("objects").join("pack");
    let before = pack_bytes(&packs);
    // Its own process group, so the helpers it starts can be killed with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| Failure::Class(RemoteError::Storage))?;
    let (Some(mut stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        kill_tree(&mut child);
        return Err(Failure::Class(RemoteError::Storage));
    };
    let out = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = (&mut stdout)
            .take(max_stdout as u64)
            .read_to_end(&mut bytes);
        // Drain the rest so the child never blocks on a full pipe.
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
        bytes
    });
    let err = thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut stderr = stderr;
        let _ = (&mut stderr).take(16 * 1024).read_to_end(&mut bytes);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        bytes
    });
    let start = Instant::now();
    let verdict = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(_) => break Err(RemoteError::Storage),
        }
        if start.elapsed() > limits.timeout {
            break Err(RemoteError::Timeout);
        }
        if pack_bytes(&packs).saturating_sub(before) > limits.max_bytes {
            break Err(RemoteError::TooLarge);
        }
        thread::sleep(Duration::from_millis(20));
    };
    // A transfer can finish between two checks: measure once more at the end.
    let verdict = match verdict {
        Ok(status) if pack_bytes(&packs).saturating_sub(before) > limits.max_bytes => {
            let _ = status;
            Err(RemoteError::TooLarge)
        }
        other => other,
    };
    if verdict.is_err() {
        kill_tree(&mut child);
    }
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    match verdict {
        Err(e) => {
            // A killed fetch leaves its temporary pack behind; remove it.
            if let Ok(entries) = std::fs::read_dir(&packs) {
                for e in entries.flatten() {
                    if e.file_name().to_string_lossy().starts_with("tmp_") {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
            Err(Failure::Class(e))
        }
        Ok(status) if status.success() => Ok(stdout),
        Ok(_) => {
            let class = classify(&String::from_utf8_lossy(&stderr));
            if class == RemoteError::Failed {
                Err(Failure::Exit(stdout))
            } else {
                Err(Failure::Class(class))
            }
        }
    }
}

/// Refs under `prefix` with their object ids, in name order.
pub fn refs(repo: &Path, prefix: &str) -> Result<Vec<(String, String)>> {
    if !prefix.starts_with("refs/") || !prefix.ends_with('/') || prefix.contains("..") {
        return Err(Error::Invalid);
    }
    // Ref names cannot contain spaces, so a space separates the two fields.
    let (status, out) = crate::exec::output(
        crate::exec::git(repo).args([
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "--",
            prefix,
        ]),
        64 << 20,
    )?;
    if !status.success() {
        return Err(Error::Storage);
    }
    let mut rows = Vec::new();
    for line in String::from_utf8_lossy(&out).lines() {
        let (name, oid) = line.rsplit_once(' ').ok_or(Error::Storage)?;
        rows.push((name.to_owned(), oid.to_owned()));
    }
    Ok(rows)
}

/// One ref change for [`update_refs`]: `old` and `new` are object ids or the zero id.
pub struct RefChange {
    pub name: String,
    pub old: String,
    pub new: String,
}

/// Applies all changes atomically with compare-and-swap on every old value.
pub fn update_refs(repo: &Path, changes: &[RefChange]) -> Result<()> {
    use std::io::Write;
    if changes.is_empty() {
        return Ok(());
    }
    let mut input = Vec::new();
    for c in changes {
        if !c.name.starts_with("refs/")
            || c.name.contains("..")
            || c.name.bytes().any(|b| b.is_ascii_control() || b == b' ')
            || !bigit_core::refs::oid(&c.old)
            || !bigit_core::refs::oid(&c.new)
        {
            return Err(Error::Invalid);
        }
        writeln!(input, "update {} {} {}", c.name, c.new, c.old)?;
    }
    let mut file = tempfile::tempfile()?;
    file.write_all(&input)?;
    std::io::Seek::rewind(&mut file)?;
    let status = crate::exec::git(repo)
        .args(["update-ref", "--stdin"])
        .stdin(file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Stale)
    }
}

/// Whether `ancestor` is reachable from `descendant`.
pub fn is_ancestor(repo: &Path, ancestor: &str, descendant: &str) -> Result<bool> {
    if !bigit_core::refs::oid(ancestor) || !bigit_core::refs::oid(descendant) {
        return Err(Error::Invalid);
    }
    let status = crate::exec::git(repo)
        .args(["merge-base", "--is-ancestor", ancestor, descendant])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(Error::Storage),
    }
}

/// Whether the commit exists in the repository.
pub fn has_commit(repo: &Path, sha: &str) -> Result<bool> {
    if !bigit_core::refs::oid(sha) {
        return Err(Error::Invalid);
    }
    Ok(crate::exec::git(repo)
        .args(["cat-file", "-e", &format!("{sha}^{{commit}}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .success())
}

/// Commits in `head` that are not in `base`.
pub fn count_commits(repo: &Path, base: &str, head: &str) -> Result<i64> {
    if !bigit_core::refs::oid(base) || !bigit_core::refs::oid(head) {
        return Err(Error::Invalid);
    }
    let out = crate::exec::success(
        crate::exec::git(repo).args(["rev-list", "--count", head, &format!("^{base}"), "--"]),
        64,
    )?;
    String::from_utf8_lossy(&out)
        .trim()
        .parse()
        .map_err(|_| Error::Storage)
}

/// Points `HEAD` at a branch.
pub fn set_head(repo: &Path, branch: &str) -> Result<()> {
    if !bigit_core::refs::valid(branch, false) {
        return Err(Error::Invalid);
    }
    let status = crate::exec::git(repo)
        .args(["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    status.success().then_some(()).ok_or(Error::Storage)
}

#[cfg(test)]
mod tests;

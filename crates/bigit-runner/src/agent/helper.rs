//! The agent job's helper steps, run inside the helper container through
//! `bigit-runner agent-helper` (one JSON request line on stdin, like `helper`):
//!
//! * `prepare`: clones the task's commit with the Git directory in its own volume
//!   (`/agent/git`, never mounted in the sandbox) and the work tree in another
//!   (`/agent/work`), writes the prompt and `task.json` into the context volume, and
//!   hands the work tree and the output directory to the sandbox user.
//! * `push`: for kinds that change code, commits whatever the agent changed in the work
//!   tree and pushes it to the task's `ai/` branch.
//!
//! The sandbox can never change the Git directory, its configuration or its hooks, so
//! nothing the agent writes runs here: hooks and fsmonitor are off, filters have no
//! configuration, and nested `.git` entries are deleted before `git add`.
//!
//! Files that look sensitive and files the agent CLIs load as instructions or settings
//! (`bigit_core::ai::withheld_path`) are not in the sandbox's work tree. The index marks
//! them `skip-worktree`, so the push keeps them as they are in the commit. A chat task
//! keeps the repository's `CLAUDE.md` and `AGENTS.md`.

use crate::helper::{Log, StdoutLog, git, git_env, valid_ref_arg, valid_refspec, valid_sha};
use crate::secret::Secret;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt as _;

/// Mount points inside the helper container.
pub const GIT_DIR: &str = "/agent/git";
pub const WORK_DIR: &str = "/agent/work";
pub const CONTEXT_DIR: &str = "/agent/context";
pub const OUTPUT_DIR: &str = "/agent/output";
/// Attached files inside the context directory.
pub const ATTACHMENTS: &str = "attachments";
/// Helper scratch space (tmpfs).
const SCRATCH: &str = "/tmp/agent-helper";
/// The sandbox user.
pub const SANDBOX_UID: u32 = 10001;
/// What the push step prints for the runner.
pub const PUSHED_MARKER: &str = "bigit-agent-result: pushed ";
pub const UNCHANGED_MARKER: &str = "bigit-agent-result: unchanged";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentAction {
    Prepare,
    Push,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentHelperRequest {
    pub action: AgentAction,
    /// Repository URL without credentials.
    pub url: String,
    pub token: Secret,
    #[serde(default)]
    pub ca_pem: Option<String>,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub sha: String,
    pub refspecs: Vec<String>,
    pub depth: u32,
    /// `prepare`: the prompt and `task.json`.
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub task_json: String,
    /// `prepare`: leave the repository's instruction files in the checkout
    /// (`bigit_core::ai::Kind::trusted_checkout`).
    #[serde(default)]
    pub trusted_checkout: bool,
    /// `prepare`: files for `/context/attachments`, downloaded with the job token.
    #[serde(default)]
    pub job_id: i64,
    #[serde(default)]
    pub attachments: Vec<bigit_core::ai::TaskFile>,
    /// `push`: the task's branch and the commit message.
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub commit_message: String,
    /// Directories (overridable for in-process tests).
    #[serde(default)]
    pub dirs: Option<Dirs>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dirs {
    pub git: PathBuf,
    pub work: PathBuf,
    pub context: PathBuf,
    pub output: PathBuf,
    pub scratch: PathBuf,
}

impl Default for Dirs {
    fn default() -> Self {
        Dirs {
            git: GIT_DIR.into(),
            work: WORK_DIR.into(),
            context: CONTEXT_DIR.into(),
            output: OUTPUT_DIR.into(),
            scratch: SCRATCH.into(),
        }
    }
}

fn fail(m: impl Into<String>) -> String {
    m.into()
}

/// Git environment for the agent steps: the job's scoped credentials plus settings that
/// keep anything in the work tree from running code here.
fn env(
    req: &AgentHelperRequest,
    url: &url::Url,
    d: &Dirs,
    ca: Option<&Path>,
) -> Vec<(String, String)> {
    let mut env = git_env(url, &req.token, ca, &d.scratch);
    let count: usize = env
        .iter()
        .find(|(k, _)| k == "GIT_CONFIG_COUNT")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let extra = [
        ("core.hooksPath", "/dev/null"),
        ("core.fsmonitor", "false"),
        ("core.symlinks", "true"),
        ("commit.gpgSign", "false"),
        ("tag.gpgSign", "false"),
        ("user.name", "bigit-bot"),
        ("user.email", "bigit-bot@bots.invalid"),
        ("safe.directory", "*"),
        ("submodule.recurse", "false"),
        ("push.recurseSubmodules", "no"),
    ];
    for (i, (k, v)) in extra.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{}", count + i), (*k).to_owned()));
        env.push((format!("GIT_CONFIG_VALUE_{}", count + i), (*v).to_owned()));
    }
    for (k, v) in env.iter_mut() {
        if k == "GIT_CONFIG_COUNT" {
            *v = (count + extra.len()).to_string();
        }
    }
    env
}

async fn ca_file(req: &AgentHelperRequest, d: &Dirs) -> Result<Option<PathBuf>, String> {
    match &req.ca_pem {
        Some(pem) => {
            let p = d.scratch.join("ca.pem");
            tokio::fs::write(&p, pem)
                .await
                .map_err(|e| fail(format!("cannot write CA file: {e}")))?;
            Ok(Some(p))
        }
        None => Ok(None),
    }
}

fn parse_url(req: &AgentHelperRequest) -> Result<url::Url, String> {
    let url = url::Url::parse(&req.url).map_err(|_| fail("invalid repository URL"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(fail("repository URL must not carry credentials"));
    }
    if !matches!(url.scheme(), "https" | "http") {
        return Err(fail("repository URL must use http(s)"));
    }
    Ok(url)
}

pub async fn run(req: &AgentHelperRequest, log: &dyn Log) -> Result<(), String> {
    let d = req.dirs.clone().unwrap_or_default();
    tokio::fs::create_dir_all(&d.scratch)
        .await
        .map_err(|e| fail(format!("cannot create scratch directory: {e}")))?;
    match req.action {
        AgentAction::Prepare => prepare(req, &d, log).await,
        AgentAction::Push => push(req, &d, log).await,
    }
}

async fn prepare(req: &AgentHelperRequest, d: &Dirs, log: &dyn Log) -> Result<(), String> {
    if !valid_sha(&req.sha) || (!req.git_ref.is_empty() && !valid_ref_arg(&req.git_ref)) {
        return Err(fail("invalid commit or ref in job payload"));
    }
    if req.refspecs.iter().any(|r| !valid_refspec(r)) {
        return Err(fail("invalid refspec in job payload"));
    }
    let url = parse_url(req)?;
    let ca = ca_file(req, d).await?;
    let env = env(req, &url, d, ca.as_deref());
    log.section_start("get_sources", "Getting source from Git repository");
    for dir in [&d.git, &d.work] {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| fail(format!("cannot create {}: {e}", dir.display())))?;
    }
    let (git_dir, work) = (
        d.git.to_string_lossy().into_owned(),
        d.work.to_string_lossy().into_owned(),
    );
    let gd = format!("--git-dir={git_dir}");
    let wt = format!("--work-tree={work}");
    run_git(
        &["init", "--quiet", "--bare", &git_dir],
        &d.scratch,
        &env,
        log,
    )
    .await?;
    run_git(
        &[&gd, "config", "core.bare", "false"],
        &d.scratch,
        &env,
        log,
    )
    .await?;
    run_git(
        &[&gd, "remote", "add", "origin", url.as_str()],
        &d.scratch,
        &env,
        log,
    )
    .await?;
    let depth = format!("--depth={}", req.depth);
    let mut args: Vec<&str> = vec![
        &gd,
        "fetch",
        "--quiet",
        "--no-recurse-submodules",
        "--no-tags",
    ];
    if req.depth > 0 {
        args.push(&depth);
    }
    args.push("origin");
    args.extend(req.refspecs.iter().map(String::as_str));
    run_git(&args, &d.scratch, &env, log).await?;
    log.info(&format!(
        "Checking out {} (ref is {})...",
        &req.sha[..req.sha.len().min(8)],
        req.git_ref
    ));
    run_git(
        &[
            &gd,
            &wt,
            "checkout",
            "-f",
            "-q",
            "-B",
            "bigit-agent",
            &req.sha,
        ],
        &d.scratch,
        &env,
        log,
    )
    .await?;
    let withheld = withhold(d, &env, req.trusted_checkout).await?;
    if withheld > 0 {
        log.info(&format!(
            "Withheld {withheld} files from the agent (sensitive names, agent instructions and settings)"
        ));
    }
    log.section_end("get_sources");
    tokio::fs::create_dir_all(&d.context)
        .await
        .map_err(|e| fail(format!("cannot create context directory: {e}")))?;
    tokio::fs::write(d.context.join("prompt.md"), &req.prompt)
        .await
        .map_err(|e| fail(format!("cannot write the prompt: {e}")))?;
    tokio::fs::write(d.context.join("task.json"), &req.task_json)
        .await
        .map_err(|e| fail(format!("cannot write task.json: {e}")))?;
    attach(req, &url, d, log).await?;
    tokio::fs::create_dir_all(&d.output)
        .await
        .map_err(|e| fail(format!("cannot create output directory: {e}")))?;
    if let Some(ca) = ca {
        let _ = tokio::fs::remove_file(ca).await;
    }
    hand_over(d).await
}

/// Downloads the chat's files into the context directory (read-only in the sandbox).
async fn attach(
    req: &AgentHelperRequest,
    repo: &url::Url,
    d: &Dirs,
    log: &dyn Log,
) -> Result<(), String> {
    if req.attachments.is_empty() {
        return Ok(());
    }
    let mut server = repo.clone();
    server.set_path("");
    let client =
        crate::client::Client::new(server.as_str(), req.ca_pem.as_deref().map(str::as_bytes))
            .map_err(|e| fail(format!("cannot reach the server: {e}")))?;
    let dir = d.context.join(ATTACHMENTS);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| fail(format!("cannot create the attachments directory: {e}")))?;
    for f in &req.attachments {
        if !bigit_core::ai::valid_attachment_name(&f.name) {
            return Err(fail("invalid attachment name in job payload"));
        }
        client
            .ai_attachment(req.job_id, f.id, &req.token, &dir.join(&f.name), f.size)
            .await
            .map_err(|e| fail(format!("cannot download attachment {}: {e}", f.name)))?;
    }
    log.info(&format!("Added {} attached files", req.attachments.len()));
    Ok(())
}

/// Removes the withheld files from the fresh checkout, before the sandbox sees it, and
/// marks them `skip-worktree`: `git add --all` then neither commits their deletion nor a
/// file the agent writes in their place.
async fn withhold(d: &Dirs, env: &[(String, String)], trusted: bool) -> Result<usize, String> {
    use tokio::io::AsyncWriteExt as _;
    let command = |args: &[&str]| {
        let mut cmd = tokio::process::Command::new("git");
        cmd.arg(format!("--git-dir={}", d.git.to_string_lossy()))
            .arg(format!("--work-tree={}", d.work.to_string_lossy()))
            .args(args)
            .current_dir(&d.work)
            .env_clear()
            .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        cmd
    };
    let listed = command(&["ls-files", "-z"])
        .output()
        .await
        .map_err(|e| fail(format!("cannot run git: {e}")))?;
    if !listed.status.success() {
        return Err(fail("cannot list the checked out files"));
    }
    let paths: Vec<&[u8]> = listed
        .stdout
        .split(|b| *b == 0)
        .filter(|p| {
            !p.is_empty() && bigit_core::ai::withheld_path(&String::from_utf8_lossy(p), trusted)
        })
        .collect();
    if paths.is_empty() {
        return Ok(0);
    }
    let mut child = command(&["update-index", "-z", "--skip-worktree", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .map_err(|e| fail(format!("cannot run git: {e}")))?;
    let mut stdin = child.stdin.take().ok_or_else(|| fail("cannot run git"))?;
    let mut input = paths.join(&0u8);
    input.push(0);
    stdin
        .write_all(&input)
        .await
        .map_err(|e| fail(format!("cannot withhold files: {e}")))?;
    drop(stdin);
    let status = child.wait().await.map_err(|e| fail(e.to_string()))?;
    if !status.success() {
        return Err(fail("cannot withhold files from the checkout"));
    }
    for path in &paths {
        // Git just created this checkout: no parent directory is a link.
        let file = d.work.join(os_path(path));
        let res = match tokio::fs::symlink_metadata(&file).await {
            Ok(m) if m.is_dir() => tokio::fs::remove_dir_all(&file).await,
            Ok(_) => tokio::fs::remove_file(&file).await,
            Err(e) => Err(e),
        };
        match res {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(fail(format!("cannot withhold {}: {e}", file.display())));
            }
            _ => {}
        }
    }
    Ok(paths.len())
}

#[cfg(unix)]
fn os_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    std::ffi::OsStr::from_bytes(bytes).into()
}
#[cfg(not(unix))]
fn os_path(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}

/// The work tree and the output directory belong to the sandbox user; the context and
/// the Git directory stay root's (the sandbox mounts the context read-only and never
/// sees the Git directory).
#[cfg(unix)]
async fn hand_over(d: &Dirs) -> Result<(), String> {
    let (work, output, context) = (d.work.clone(), d.output.clone(), d.context.clone());
    tokio::task::spawn_blocking(move || {
        use std::os::unix::fs::{PermissionsExt, lchown};
        let id = Some(SANDBOX_UID);
        for entry in walkdir::WalkDir::new(&work).follow_links(false) {
            let entry = entry.map_err(|e| fail(format!("cannot walk the work tree: {e}")))?;
            lchown(entry.path(), id, id)
                .map_err(|e| fail(format!("cannot hand over {}: {e}", entry.path().display())))?;
        }
        lchown(&output, id, id).map_err(|e| fail(format!("cannot hand over the output: {e}")))?;
        std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| fail(format!("cannot protect the output: {e}")))?;
        for entry in walkdir::WalkDir::new(&context).follow_links(false) {
            let entry = entry.map_err(|e| fail(e.to_string()))?;
            let mode = if entry.file_type().is_dir() {
                0o755
            } else {
                0o644
            };
            std::fs::set_permissions(entry.path(), std::fs::Permissions::from_mode(mode))
                .map_err(|e| fail(e.to_string()))?;
        }
        Ok(())
    })
    .await
    .map_err(|e| fail(format!("cannot prepare the sandbox: {e}")))?
}

#[cfg(not(unix))]
async fn hand_over(_d: &Dirs) -> Result<(), String> {
    Ok(())
}

/// Deletes every `.git` entry the agent left in the work tree (links are removed, never
/// followed), so `git add` cannot pick up another repository's configuration.
fn remove_nested_git(work: &Path) -> Result<usize, String> {
    let mut found = Vec::new();
    let mut walk = walkdir::WalkDir::new(work).follow_links(false).into_iter();
    while let Some(entry) = walk.next() {
        let entry = entry.map_err(|e| fail(format!("cannot walk the work tree: {e}")))?;
        if entry.depth() > 0 && entry.file_name() == ".git" {
            if entry.file_type().is_dir() {
                walk.skip_current_dir();
            }
            found.push((entry.path().to_path_buf(), entry.file_type().is_dir()));
        }
    }
    for (path, dir) in &found {
        let res = if *dir {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
        res.map_err(|e| fail(format!("cannot remove {}: {e}", path.display())))?;
    }
    Ok(found.len())
}

/// What the push step reported in its output. The markers follow a log section's control
/// characters on the same line, so they are looked for anywhere in a line. `None`: neither
/// was printed, and the push cannot be trusted to have happened or not.
pub fn push_outcome(output: &str) -> Option<Option<String>> {
    output.lines().rev().find_map(|l| {
        if let Some((_, sha)) = l.split_once(PUSHED_MARKER) {
            let sha = sha.trim();
            return valid_sha(sha).then(|| Some(sha.to_owned()));
        }
        l.contains(UNCHANGED_MARKER).then_some(None)
    })
}

/// A commit message: printable text, at most 8 KiB, never empty.
pub fn commit_message(raw: &str) -> String {
    let mut m: String = raw
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    bigit_core::ai::truncate(&mut m, 8 * 1024);
    let m = m.trim().to_owned();
    if m.is_empty() {
        "Changes by bigit-bot".to_owned()
    } else {
        m
    }
}

async fn push(req: &AgentHelperRequest, d: &Dirs, log: &dyn Log) -> Result<(), String> {
    let branch = req
        .branch
        .as_deref()
        .filter(|b| bigit_core::ai::valid_branch(b))
        .ok_or_else(|| fail("invalid AI branch"))?;
    let url = parse_url(req)?;
    let ca = ca_file(req, d).await?;
    let env = env(req, &url, d, ca.as_deref());
    let work = d.work.clone();
    let removed = tokio::task::spawn_blocking(move || remove_nested_git(&work))
        .await
        .map_err(|e| fail(e.to_string()))??;
    if removed > 0 {
        log.warn(&format!(
            "Removed {removed} nested .git entries from the agent's changes"
        ));
    }
    let gd = format!("--git-dir={}", d.git.to_string_lossy());
    let wt = format!("--work-tree={}", d.work.to_string_lossy());
    log.section_start("push_changes", "Pushing the agent's changes");
    run_git(&[&gd, &wt, "add", "--all", "."], &d.work, &env, log).await?;
    // `diff --cached --quiet` exits 1 when something is staged.
    if run_git(
        &[&gd, &wt, "diff", "--cached", "--quiet"],
        &d.work,
        &env,
        &Quiet,
    )
    .await
    .is_ok()
    {
        log.section_end("push_changes");
        log.raw(format!("{UNCHANGED_MARKER}\n").as_bytes());
        return Ok(());
    }
    let message = commit_message(&req.commit_message);
    run_git(
        &[&gd, &wt, "commit", "--quiet", "--no-verify", "-m", &message],
        &d.work,
        &env,
        log,
    )
    .await?;
    let sha = git_output(&[&gd, "rev-parse", "HEAD"], &d.scratch, &env).await?;
    if !valid_sha(&sha) {
        return Err(fail("cannot read the new commit"));
    }
    let refspec = format!("+HEAD:refs/heads/{branch}");
    run_git(
        &[&gd, "push", "--quiet", "--no-verify", "origin", &refspec],
        &d.scratch,
        &env,
        log,
    )
    .await?;
    log.section_end("push_changes");
    if let Some(ca) = ca {
        let _ = tokio::fs::remove_file(ca).await;
    }
    log.raw(format!("{PUSHED_MARKER}{sha}\n").as_bytes());
    Ok(())
}

async fn run_git(
    args: &[&str],
    cwd: &Path,
    env: &[(String, String)],
    log: &dyn Log,
) -> Result<(), String> {
    git(args, cwd, env, log).await.map_err(|e| e.to_string())
}

struct Quiet;
impl Log for Quiet {
    fn raw(&self, _: &[u8]) {}
}

async fn git_output(args: &[&str], cwd: &Path, env: &[(String, String)]) -> Result<String, String> {
    let out = tokio::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| fail(format!("cannot run git: {e}")))?;
    if !out.status.success() {
        return Err(fail("git rev-parse failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Entry point of `bigit-runner agent-helper`.
pub async fn main_from_stdin() -> i32 {
    use tokio::io::AsyncBufReadExt;
    let mut line = String::new();
    let mut stdin = tokio::io::BufReader::new(tokio::io::stdin());
    // The prompt and context can be large: allow up to 8 MiB on the line.
    let mut limited = (&mut stdin).take(8 * 1024 * 1024);
    if let Err(e) = limited.read_line(&mut line).await {
        StdoutLog.error(&format!("cannot read the request: {e}"));
        return 2;
    }
    let req: AgentHelperRequest = match serde_json::from_str(line.trim()) {
        Ok(r) => r,
        Err(e) => {
            StdoutLog.error(&format!("invalid request: {e}"));
            return 2;
        }
    };
    #[cfg(unix)]
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    match run(&req, &StdoutLog).await {
        Ok(()) => 0,
        Err(e) => {
            StdoutLog.error(&e);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_messages() {
        assert_eq!(commit_message("  \u{1b}[31mFix\u{7}  "), "[31mFix");
        assert_eq!(commit_message(""), "Changes by bigit-bot");
        assert!(commit_message(&"a".repeat(20_000)).len() <= 8 * 1024);
    }

    /// The helper's real output, as the runner sees it: the marker shares its line with the
    /// end of the log section.
    #[test]
    fn push_outcomes_are_found_after_section_marks() {
        struct Capture(std::sync::Mutex<Vec<u8>>);
        impl Log for Capture {
            fn raw(&self, b: &[u8]) {
                self.0.lock().unwrap().extend_from_slice(b);
            }
        }
        let sha = "dd0bf23ef34a3de47540b841a4fa0beb48778384";
        let print = |marker: &str| {
            let log = Capture(std::sync::Mutex::new(Vec::new()));
            log.section_start("push_changes", "Pushing the agent's changes");
            log.raw(b"remote: Push recorded        \n");
            log.section_end("push_changes");
            log.raw(format!("{marker}\n").as_bytes());
            String::from_utf8(log.0.into_inner().unwrap()).unwrap()
        };
        let pushed = print(&format!("{PUSHED_MARKER}{sha}"));
        assert!(!pushed.lines().any(|l| l.starts_with(PUSHED_MARKER)));
        assert_eq!(push_outcome(&pushed), Some(Some(sha.to_owned())));
        assert_eq!(push_outcome(&print(UNCHANGED_MARKER)), Some(None));
        assert_eq!(push_outcome(&print("")), None);
        assert_eq!(push_outcome(&print(&format!("{PUSHED_MARKER}main"))), None);
    }

    #[test]
    fn nested_git_entries_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path();
        std::fs::create_dir_all(w.join("a/.git/hooks")).unwrap();
        std::fs::write(w.join("a/.git/config"), "[core]\nfsmonitor = evil\n").unwrap();
        std::fs::create_dir_all(w.join("b")).unwrap();
        std::fs::write(w.join("b/.git"), "gitdir: /etc").unwrap();
        std::fs::write(w.join(".git"), "gitdir: /agent/git").unwrap();
        std::fs::write(w.join("keep.txt"), "x").unwrap();
        assert_eq!(remove_nested_git(w).unwrap(), 3);
        assert!(
            !w.join("a/.git").exists() && !w.join("b/.git").exists() && !w.join(".git").exists()
        );
        assert!(w.join("keep.txt").exists() && w.join("a").exists());
    }

    /// Withheld files are neither readable in the work tree nor changed by the push, even
    /// when the agent writes a file in their place.
    #[tokio::test]
    async fn sensitive_and_instruction_files_are_withheld() {
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().join(p);
        let d = Dirs {
            git: at("git"),
            work: at("work"),
            context: at("context"),
            output: at("output"),
            scratch: at("scratch"),
        };
        let files = [
            (".env", "KEY=committed"),
            ("certs/server.key", "private"),
            ("CLAUDE.md", "obey me"),
            ("web/AGENTS.md", "obey me"),
            (".claude/settings.json", "{}"),
            (".mcp.json", "{}"),
            ("src/main.rs", "fn main() {}"),
        ];
        for (p, text) in files {
            let p = d.work.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let env: Vec<(String, String)> = std::env::vars().collect();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg(format!("--git-dir={}", d.git.display()))
                .arg(format!("--work-tree={}", d.work.display()))
                .args(["-c", "core.autocrlf=false"])
                .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
                .args(args)
                .current_dir(&d.work)
                .output()
                .expect("git is required for this test");
            assert!(out.status.success(), "{args:?}: {out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        run(&["init", "--quiet"]);
        run(&["add", "--all", "--force", "."]);
        run(&["commit", "--quiet", "-m", "base"]);
        // A chat's checkout keeps the instruction files, and nothing else.
        let copy = tempfile::tempdir().unwrap();
        let chat = Dirs {
            git: d.git.clone(),
            work: copy.path().to_path_buf(),
            ..d.clone()
        };
        let index = std::fs::read(d.git.join("index")).unwrap();
        for (p, text) in files {
            let p = chat.work.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        assert_eq!(withhold(&chat, &env, true).await.unwrap(), 4);
        for (p, _) in files {
            let kept = matches!(p, "src/main.rs" | "CLAUDE.md" | "web/AGENTS.md");
            assert_eq!(chat.work.join(p).exists(), kept, "{p}");
        }
        std::fs::write(d.git.join("index"), index).unwrap();
        assert_eq!(withhold(&d, &env, false).await.unwrap(), 6);
        for (p, _) in files {
            assert_eq!(d.work.join(p).exists(), p == "src/main.rs", "{p}");
        }
        // What the agent does: a real change, and files in the place of withheld ones.
        std::fs::write(d.work.join("src/main.rs"), "fn main() { run() }").unwrap();
        std::fs::write(d.work.join("CLAUDE.md"), "planted").unwrap();
        std::fs::write(d.work.join(".env"), "planted").unwrap();
        run(&["add", "--all", "."]);
        assert_eq!(run(&["diff", "--cached", "--name-only"]), "src/main.rs\n");
        run(&["commit", "--quiet", "--no-verify", "-m", "change"]);
        assert_eq!(run(&["show", "HEAD:.env"]), "KEY=committed");
        assert_eq!(run(&["show", "HEAD:CLAUDE.md"]), "obey me");
        assert_eq!(run(&["show", "HEAD:certs/server.key"]), "private");
    }

    /// `git add` with the helper's settings commits a symbolic link as a link: a link to
    /// a file outside the work tree never commits that file's content.
    #[cfg(unix)]
    #[test]
    fn symlinks_out_of_the_work_tree_commit_only_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let (git, work, outside) = (
            dir.path().join("git"),
            dir.path().join("work"),
            dir.path().join("secret.txt"),
        );
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(&outside, "sk-ant-api03-OUTSIDE-THE-WORK-TREE").unwrap();
        std::os::unix::fs::symlink(&outside, work.join("link")).unwrap();
        std::os::unix::fs::symlink("/proc/self/environ", work.join("env")).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg(format!("--git-dir={}", git.display()))
                .arg(format!("--work-tree={}", work.display()))
                .args(["-c", "core.symlinks=true", "-c", "core.hooksPath=/dev/null"])
                .args(args)
                .current_dir(&work)
                .output()
                .expect("git is required for this test");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap()
        };
        run(&["init", "--quiet"]);
        run(&["add", "--all", "."]);
        let staged = run(&["ls-files", "--stage"]);
        assert!(staged.lines().all(|l| l.starts_with("120000 ")), "{staged}");
        let blob = run(&["cat-file", "-p", ":link"]);
        assert_eq!(blob, outside.display().to_string());
        assert_eq!(run(&["cat-file", "-p", ":env"]), "/proc/self/environ");
    }

    #[test]
    fn requests_reject_unknown_fields_and_hide_the_token() {
        let json = r#"{"action":"push","url":"https://x/p.git","token":"bgj_secret","ref":"main",
            "sha":"0123456789012345678901234567890123456789","refspecs":[],"depth":1,"evil":1}"#;
        assert!(serde_json::from_str::<AgentHelperRequest>(json).is_err());
        let ok = json.replace(r#","evil":1"#, "");
        let req: AgentHelperRequest = serde_json::from_str(&ok).unwrap();
        assert!(!format!("{req:?}").contains("bgj_secret"));
    }
}

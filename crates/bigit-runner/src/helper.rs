//! Job phases that run next to the build: fetching sources, restoring and
//! saving the cache, downloading dependency artifacts, uploading artifacts and
//! waiting for services.
//!
//! The Docker executor runs these inside the helper container through
//! `bigit-runner helper`, which reads one [`HelperRequest`] as a JSON line on
//! standard input (so the job token never appears in the container's command
//! line, environment or `docker inspect`). The shell executor calls them
//! in-process.

use crate::archive;
use crate::client::Client;
use crate::protocol::{Artifact, Cache, Dependency, GitStrategy, SubmoduleStrategy};
use crate::secret::Secret;
use crate::trace::{Trace, section_end, section_start};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HelperAction {
    /// Sources, cache restore, dependency artifacts.
    Prepare,
    /// Cache save, artifact upload.
    Finish,
    /// Wait for service ports.
    WaitServices,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitRequest {
    /// Clone URL without credentials.
    pub url: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub sha: String,
    pub refspecs: Vec<String>,
    pub depth: u32,
    pub strategy: GitStrategy,
    pub submodule_strategy: SubmoduleStrategy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperRequest {
    pub action: HelperAction,
    pub server_url: String,
    #[serde(default)]
    pub ca_pem: Option<String>,
    pub job_id: i64,
    pub project_id: i64,
    pub token: Secret,
    pub project_dir: String,
    /// Scratch directory outside the project directory.
    pub tmp_dir: String,
    #[serde(default)]
    pub git: Option<GitRequest>,
    #[serde(default)]
    pub cache: Vec<Cache>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
    #[serde(default)]
    pub job_succeeded: bool,
    pub max_artifact_size: u64,
    pub max_extract_size: u64,
    /// `host:port` targets for [`HelperAction::WaitServices`].
    #[serde(default)]
    pub wait_for: Vec<String>,
    #[serde(default)]
    pub wait_timeout: u64,
    /// Set by the Docker executor: who runs the job's script. `prepare` then
    /// creates the job's scratch and home directories and hands the build
    /// directory to that user. `None` for the shell executor.
    #[serde(default)]
    pub build_user: Option<BuildUser>,
}

/// User of the build container, as the helper needs to know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BuildUser {
    /// The image's own user, unknown to the runner: files stay world-writable
    /// (umask 0) as with GitLab's helper.
    Image,
    /// A numeric uid:gid: the build tree is chowned to it.
    Id { uid: u32, gid: u32 },
}

/// The job's private scratch directory (scripts, file variables), mode 0700.
pub fn job_scratch_dir(tmp_dir: &str) -> String {
    format!("{}/job", tmp_dir.trim_end_matches('/'))
}

/// The job's `HOME`, mode 0700.
pub fn job_home_dir(tmp_dir: &str) -> String {
    format!("{}/home", tmp_dir.trim_end_matches('/'))
}

#[derive(Debug, thiserror::Error)]
pub enum HelperError {
    #[error("{0}")]
    Failed(String),
}

fn fail(msg: impl Into<String>) -> HelperError {
    HelperError::Failed(msg.into())
}

/// Where helper output goes: the job trace (in-process) or stdout (container).
pub trait Log: Send + Sync {
    fn raw(&self, data: &[u8]);
    fn info(&self, s: &str) {
        self.raw(format!("\x1b[32;1m{s}\x1b[0;m\n").as_bytes());
    }
    fn warn(&self, s: &str) {
        self.raw(format!("\x1b[0;33mWARNING: {s}\x1b[0;m\n").as_bytes());
    }
    fn error(&self, s: &str) {
        self.raw(format!("\x1b[31;1mERROR: {s}\x1b[0;m\n").as_bytes());
    }
    fn section_start(&self, name: &str, header: &str) {
        let ts = time::OffsetDateTime::now_utc().unix_timestamp();
        self.raw(section_start(ts, name, header, false).as_bytes());
    }
    fn section_end(&self, name: &str) {
        let ts = time::OffsetDateTime::now_utc().unix_timestamp();
        self.raw(section_end(ts, name).as_bytes());
    }
}

impl Log for Trace {
    fn raw(&self, data: &[u8]) {
        self.write(data);
    }
}

/// Writes to standard output (inside the helper container).
pub struct StdoutLog;

impl Log for StdoutLog {
    fn raw(&self, data: &[u8]) {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(data);
        let _ = out.flush();
    }
}

pub async fn run(req: &HelperRequest, log: &dyn Log) -> Result<(), HelperError> {
    match req.action {
        HelperAction::Prepare => prepare(req, log).await,
        HelperAction::Finish => finish(req, log).await,
        HelperAction::WaitServices => wait_services(req, log).await,
    }
}

fn client(req: &HelperRequest) -> Result<Client, HelperError> {
    Client::new(&req.server_url, req.ca_pem.as_deref().map(str::as_bytes))
        .map_err(|e| fail(format!("cannot create HTTP client: {e}")))
}

pub async fn prepare(req: &HelperRequest, log: &dyn Log) -> Result<(), HelperError> {
    let project = PathBuf::from(&req.project_dir);
    let tmp = PathBuf::from(&req.tmp_dir);
    tokio::fs::create_dir_all(&tmp)
        .await
        .map_err(|e| fail(format!("cannot create {}: {e}", tmp.display())))?;
    #[cfg(unix)]
    if req.build_user.is_some() {
        // The helper's own scratch space stays root-owned so the job cannot
        // plant links for the helper that runs after it.
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .await
            .map_err(|e| fail(format!("cannot protect {}: {e}", tmp.display())))?;
    }
    log.section_start("get_sources", "Getting source from Git repository");
    let res = match &req.git {
        Some(git) => get_sources(git, req, &project, &tmp, log).await,
        None => Ok(()),
    };
    log.section_end("get_sources");
    res?;
    if req.cache.iter().any(|c| c.policy.pulls()) {
        log.section_start("restore_cache", "Restoring cache");
        restore_caches(req, &project, &tmp, log).await;
        log.section_end("restore_cache");
    }
    let deps: Vec<&Dependency> = req
        .dependencies
        .iter()
        .filter(|d| d.artifact_file.is_some())
        .collect();
    if !deps.is_empty() {
        log.section_start("download_artifacts", "Downloading artifacts");
        let res = download_artifacts(req, &deps, &project, &tmp, log).await;
        log.section_end("download_artifacts");
        res?;
    }
    if let Some(user) = req.build_user {
        let (project, tmp) = (project.clone(), tmp.clone());
        tokio::task::spawn_blocking(move || hand_over(user, &project, &tmp))
            .await
            .map_err(|e| fail(format!("cannot prepare the build directory: {e}")))??;
    }
    Ok(())
}

/// Creates the job's scratch and home directories and gives the build tree
/// to the job's user. Links are changed themselves (lchown), never followed.
#[cfg(unix)]
fn hand_over(user: BuildUser, project: &Path, tmp: &Path) -> Result<(), HelperError> {
    use std::os::unix::fs::{PermissionsExt, lchown};
    let tmp_s = tmp.to_string_lossy();
    let dirs = [
        PathBuf::from(job_scratch_dir(&tmp_s)),
        PathBuf::from(job_home_dir(&tmp_s)),
    ];
    for d in &dirs {
        if std::fs::symlink_metadata(d).is_ok() {
            std::fs::remove_dir_all(d)
                .map_err(|e| fail(format!("cannot reset {}: {e}", d.display())))?;
        }
        std::fs::create_dir(d).map_err(|e| fail(format!("cannot create {}: {e}", d.display())))?;
    }
    std::fs::create_dir_all(project)
        .map_err(|e| fail(format!("cannot create {}: {e}", project.display())))?;
    match user {
        BuildUser::Image => {
            // Unknown user: world-writable with the sticky bit, as /tmp.
            for d in &dirs {
                std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o1777))
                    .map_err(|e| fail(format!("cannot set mode on {}: {e}", d.display())))?;
            }
        }
        BuildUser::Id { uid, gid } => {
            let chown = |p: &Path| {
                lchown(p, Some(uid), Some(gid))
                    .map_err(|e| fail(format!("cannot chown {}: {e}", p.display())))
            };
            for d in &dirs {
                chown(d)?;
                std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| fail(format!("cannot set mode on {}: {e}", d.display())))?;
            }
            for e in walkdir::WalkDir::new(project).follow_links(false) {
                let e = e.map_err(|e| fail(format!("cannot walk the build directory: {e}")))?;
                chown(e.path())?;
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn hand_over(_user: BuildUser, _project: &Path, _tmp: &Path) -> Result<(), HelperError> {
    Err(fail("the build directory can only be prepared on Unix"))
}

pub async fn finish(req: &HelperRequest, log: &dyn Log) -> Result<(), HelperError> {
    let project = PathBuf::from(&req.project_dir);
    let tmp = PathBuf::from(&req.tmp_dir);
    tokio::fs::create_dir_all(&tmp)
        .await
        .map_err(|e| fail(format!("cannot create {}: {e}", tmp.display())))?;
    let caches: Vec<&Cache> = req
        .cache
        .iter()
        .filter(|c| c.policy.pushes() && c.when.applies(req.job_succeeded))
        .collect();
    if !caches.is_empty() {
        log.section_start("archive_cache", "Saving cache");
        save_caches(req, &caches, &project, &tmp, log).await;
        log.section_end("archive_cache");
    }
    let arts: Vec<&Artifact> = req
        .artifacts
        .iter()
        .filter(|a| a.when.applies(req.job_succeeded))
        .collect();
    if !arts.is_empty() {
        let section = if req.job_succeeded {
            "upload_artifacts_on_success"
        } else {
            "upload_artifacts_on_failure"
        };
        log.section_start(section, "Uploading artifacts");
        let res = upload_artifacts(req, &arts, &project, &tmp, log).await;
        log.section_end(section);
        res?;
    }
    Ok(())
}

// ------------------------------------------------------------------- git --

pub(crate) fn valid_sha(s: &str) -> bool {
    (7..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn valid_ref_arg(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && !s.contains([
            '\0', '\n', '\r', ' ', '\t', '~', '^', ':', '?', '*', '[', '\\',
        ])
        && !s.contains("..")
}

pub(crate) fn valid_refspec(s: &str) -> bool {
    let s = s.strip_prefix('+').unwrap_or(s);
    if s.is_empty() || s.starts_with('-') || s.contains(['\0', '\n', '\r', ' ', '\t']) {
        return false;
    }
    s.split(':').count() <= 2 && !s.contains("..")
}

/// Origin of a URL with a trailing slash (`https://host:port/`), used to scope
/// the auth header so it is never sent to other hosts (e.g. submodules).
fn origin_prefix(u: &url::Url) -> String {
    let mut s = format!("{}://{}", u.scheme(), u.host_str().unwrap_or_default());
    if let Some(p) = u.port() {
        s.push_str(&format!(":{p}"));
    }
    s.push('/');
    s
}

/// Environment for git: no system/global config, no prompts, protocol
/// restricted to http(s), and the job token as an `Authorization` header
/// scoped to the BiGit origin through `GIT_CONFIG_*` (never in argv or in
/// `.git/config`).
pub fn git_env(
    url: &url::Url,
    token: &Secret,
    ca_file: Option<&Path>,
    home: &Path,
) -> Vec<(String, String)> {
    let basic = base64::engine::general_purpose::STANDARD
        .encode(format!("gitlab-ci-token:{}", token.expose()));
    let mut cfg: Vec<(String, String)> = vec![
        ("protocol.allow".into(), "never".into()),
        ("protocol.https.allow".into(), "always".into()),
        ("credential.helper".into(), String::new()),
        ("core.askPass".into(), String::new()),
        ("advice.detachedHead".into(), "false".into()),
        ("fetch.recurseSubmodules".into(), "false".into()),
        ("gc.auto".into(), "0".into()),
        ("init.defaultBranch".into(), "main".into()),
        (
            format!("http.{}.extraHeader", origin_prefix(url)),
            format!("Authorization: Basic {basic}"),
        ),
    ];
    if url.scheme() == "http" {
        cfg.push(("protocol.http.allow".into(), "always".into()));
    }
    if let Some(ca) = ca_file {
        cfg.push(("http.sslCAInfo".into(), ca.to_string_lossy().into_owned()));
    }
    let mut env = vec![
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
        ("GIT_LFS_SKIP_SMUDGE".into(), "1".into()),
        ("HOME".into(), home.to_string_lossy().into_owned()),
        ("LANG".into(), "C.UTF-8".into()),
        ("GIT_CONFIG_COUNT".into(), cfg.len().to_string()),
    ];
    for (i, (k, v)) in cfg.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{i}"), k));
        env.push((format!("GIT_CONFIG_VALUE_{i}"), v));
    }
    if let Ok(path) = std::env::var("PATH") {
        env.push(("PATH".into(), path));
    }
    #[cfg(windows)]
    for k in ["SYSTEMROOT", "TEMP", "TMP"] {
        if let Ok(v) = std::env::var(k) {
            env.push((k.into(), v));
        }
    }
    env
}

async fn pipe_to_log(mut r: impl AsyncRead + Unpin, log: &dyn Log) {
    let mut buf = vec![0u8; 8192];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => log.raw(&buf[..n]),
        }
    }
}

pub(crate) async fn git(
    args: &[&str],
    cwd: &Path,
    env: &[(String, String)],
    log: &dyn Log,
) -> Result<(), HelperError> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| fail(format!("cannot run git: {e}")))?;
    let out = child.stdout.take();
    let err = child.stderr.take();
    let (status, _, _) = tokio::join!(
        child.wait(),
        async {
            if let Some(o) = out {
                pipe_to_log(o, log).await;
            }
        },
        async {
            if let Some(e) = err {
                pipe_to_log(e, log).await;
            }
        }
    );
    let status = status.map_err(|e| fail(format!("git failed: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(fail(format!(
            "git {} failed with {}",
            args.first().copied().unwrap_or(""),
            status
        )))
    }
}

async fn get_sources(
    g: &GitRequest,
    req: &HelperRequest,
    project: &Path,
    tmp: &Path,
    log: &dyn Log,
) -> Result<(), HelperError> {
    if g.strategy == GitStrategy::None {
        log.info("Skipping Git repository setup (GIT_STRATEGY=none)");
        return tokio::fs::create_dir_all(project)
            .await
            .map_err(|e| fail(format!("cannot create project directory: {e}")));
    }
    if !valid_sha(&g.sha) {
        return Err(fail("invalid commit SHA in job payload"));
    }
    if !g.git_ref.is_empty() && !valid_ref_arg(&g.git_ref) {
        return Err(fail("invalid ref in job payload"));
    }
    let mut refspecs = g.refspecs.clone();
    if refspecs.is_empty() {
        refspecs = vec![
            "+refs/heads/*:refs/remotes/origin/*".into(),
            "+refs/tags/*:refs/tags/*".into(),
        ];
    }
    if let Some(bad) = refspecs.iter().find(|r| !valid_refspec(r)) {
        return Err(fail(format!("invalid refspec `{bad}` in job payload")));
    }
    let url = url::Url::parse(&g.url).map_err(|_| fail("invalid repository URL"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(fail("repository URL must not carry credentials"));
    }
    let ca_file = match &req.ca_pem {
        Some(pem) => {
            let p = tmp.join("ca.pem");
            tokio::fs::write(&p, pem)
                .await
                .map_err(|e| fail(format!("cannot write CA file: {e}")))?;
            Some(p)
        }
        None => None,
    };
    let env = git_env(&url, &req.token, ca_file.as_deref(), tmp);
    if g.depth > 0 {
        log.info(&format!(
            "Fetching changes with git depth set to {}...",
            g.depth
        ));
    } else {
        log.info("Fetching changes...");
    }
    // The project directory is fresh for every job: init + fetch is a clone.
    if tokio::fs::metadata(project.join(".git")).await.is_ok() {
        let _ = tokio::fs::remove_dir_all(project).await;
    }
    tokio::fs::create_dir_all(project)
        .await
        .map_err(|e| fail(format!("cannot create project directory: {e}")))?;
    let p = project.to_string_lossy().into_owned();
    git(&["init", "--quiet", &p], tmp, &env, log).await?;
    git(
        &["remote", "add", "origin", g.url.as_str()],
        project,
        &env,
        log,
    )
    .await?;
    let depth = format!("--depth={}", g.depth);
    let mut args: Vec<&str> = vec!["fetch", "--prune", "--quiet", "--no-recurse-submodules"];
    if g.depth > 0 {
        args.push(&depth);
    }
    args.push("origin");
    args.extend(refspecs.iter().map(String::as_str));
    git(&args, project, &env, log).await?;
    log.info(&format!(
        "Checking out {} as detached HEAD (ref is {})...",
        &g.sha[..g.sha.len().min(8)],
        g.git_ref
    ));
    git(&["checkout", "-f", "-q", &g.sha], project, &env, log)
        .await
        .map_err(|e| {
            fail(format!(
                "{e}; the commit may be outside the fetched history (increase GIT_DEPTH)"
            ))
        })?;
    match g.submodule_strategy {
        SubmoduleStrategy::None => {}
        s => {
            log.info("Updating submodules...");
            git(&["submodule", "sync", "--quiet"], project, &env, log).await?;
            let mut args = vec!["submodule", "update", "--init"];
            if s == SubmoduleStrategy::Recursive {
                args.push("--recursive");
            }
            git(&args, project, &env, log).await?;
        }
    }
    if let Some(ca) = ca_file {
        let _ = tokio::fs::remove_file(ca).await;
    }
    Ok(())
}

// ----------------------------------------------------------------- cache --

fn valid_cache_key(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 255
        && k != "."
        && k != ".."
        && !k.contains(['/', '\\', '\0'])
        && !k.chars().any(char::is_control)
}

async fn restore_caches(req: &HelperRequest, project: &Path, tmp: &Path, log: &dyn Log) {
    let client = match client(req) {
        Ok(c) => c,
        Err(e) => {
            log.warn(&e.to_string());
            return;
        }
    };
    for (i, c) in req
        .cache
        .iter()
        .enumerate()
        .filter(|(_, c)| c.policy.pulls())
    {
        if !valid_cache_key(&c.key) {
            log.warn(&format!("Invalid cache key `{}`, skipped", c.key));
            continue;
        }
        log.info(&format!("Checking cache for {}...", c.key));
        let file = tmp.join(format!("cache-{i}.tar.zst"));
        match client
            .cache_get(
                req.project_id,
                &c.key,
                &req.token,
                &file,
                req.max_extract_size,
            )
            .await
        {
            Ok(None) => log.warn(&format!("No cache found for {}", c.key)),
            Ok(Some(_)) => {
                let (f, p, max) = (file.clone(), project.to_path_buf(), req.max_extract_size);
                let res =
                    tokio::task::spawn_blocking(move || archive::extract_tar_zst(&f, &p, max))
                        .await;
                match res {
                    Ok(Ok(warnings)) => {
                        for w in warnings {
                            log.warn(&w);
                        }
                        log.info(&format!("Successfully extracted cache {}", c.key));
                    }
                    Ok(Err(e)) => log.warn(&format!("Failed to extract cache {}: {e}", c.key)),
                    Err(e) => log.warn(&format!("Failed to extract cache {}: {e}", c.key)),
                }
            }
            Err(e) => log.warn(&format!("Failed to download cache {}: {e}", c.key)),
        }
        let _ = tokio::fs::remove_file(&file).await;
    }
}

async fn save_caches(
    req: &HelperRequest,
    caches: &[&Cache],
    project: &Path,
    tmp: &Path,
    log: &dyn Log,
) {
    let client = match client(req) {
        Ok(c) => c,
        Err(e) => {
            log.warn(&e.to_string());
            return;
        }
    };
    for (i, c) in caches.iter().enumerate() {
        if !valid_cache_key(&c.key) {
            log.warn(&format!("Invalid cache key `{}`, skipped", c.key));
            continue;
        }
        log.info(&format!("Creating cache {}...", c.key));
        let file = tmp.join(format!("cache-out-{i}.tar.zst"));
        let (paths, p, f) = (c.paths.clone(), project.to_path_buf(), file.clone());
        let built = tokio::task::spawn_blocking(move || {
            let collected = archive::collect(&p, &paths, &[])?;
            if collected.entries.is_empty() {
                return Ok((collected.warnings, false));
            }
            archive::write_tar_zst(&p, &collected.entries, &f)?;
            Ok::<_, archive::ArchiveError>((collected.warnings, true))
        })
        .await;
        match built {
            Ok(Ok((warnings, has_files))) => {
                for w in warnings {
                    log.warn(&w);
                }
                if !has_files {
                    log.warn(&format!("No files to cache for {}", c.key));
                    continue;
                }
                match client
                    .cache_put(req.project_id, &c.key, &req.token, &file)
                    .await
                {
                    Ok(()) => log.info(&format!("Created cache {}", c.key)),
                    Err(e) => log.warn(&format!("Failed to upload cache {}: {e}", c.key)),
                }
            }
            Ok(Err(e)) => log.warn(&format!("Failed to create cache {}: {e}", c.key)),
            Err(e) => log.warn(&format!("Failed to create cache {}: {e}", c.key)),
        }
        let _ = tokio::fs::remove_file(&file).await;
    }
}

// ------------------------------------------------------------- artifacts --

async fn download_artifacts(
    req: &HelperRequest,
    deps: &[&Dependency],
    project: &Path,
    tmp: &Path,
    log: &dyn Log,
) -> Result<(), HelperError> {
    let client = client(req)?;
    for d in deps {
        log.info(&format!(
            "Downloading artifacts for {} ({})...",
            d.name, d.job_id
        ));
        let file = tmp.join(format!("artifacts-{}.zip", d.job_id));
        client
            .download_artifacts(d.job_id, &req.token, &file, req.max_extract_size)
            .await
            .map_err(|e| {
                fail(format!(
                    "Downloading artifacts for {} ({}) failed: {e}",
                    d.name, d.job_id
                ))
            })?;
        let (f, p, max) = (file.clone(), project.to_path_buf(), req.max_extract_size);
        let res = tokio::task::spawn_blocking(move || archive::extract_zip(&f, &p, max))
            .await
            .map_err(|e| fail(e.to_string()))?;
        let _ = tokio::fs::remove_file(&file).await;
        let warnings = res.map_err(|e| {
            fail(format!(
                "Extracting artifacts of {} ({}) failed: {e}",
                d.name, d.job_id
            ))
        })?;
        for w in warnings {
            log.warn(&w);
        }
    }
    Ok(())
}

fn archive_file_name(name: Option<&str>) -> String {
    let base: String = name
        .unwrap_or("artifacts")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    let base = base.trim_matches('.');
    if base.is_empty() {
        "artifacts.zip".into()
    } else {
        format!("{base}.zip")
    }
}

async fn upload_artifacts(
    req: &HelperRequest,
    arts: &[&Artifact],
    project: &Path,
    tmp: &Path,
    log: &dyn Log,
) -> Result<(), HelperError> {
    let client = client(req)?;
    for (i, a) in arts.iter().enumerate() {
        if !a.paths.is_empty() {
            let file = tmp.join(format!("artifacts-out-{i}.zip"));
            let (paths, excl, p, f) = (
                a.paths.clone(),
                a.exclude.clone(),
                project.to_path_buf(),
                file.clone(),
            );
            let built = tokio::task::spawn_blocking(move || {
                let collected = archive::collect(&p, &paths, &excl)?;
                if collected.entries.is_empty() {
                    return Ok((collected.warnings, 0usize));
                }
                let mut w = collected.warnings;
                w.extend(archive::write_zip(&p, &collected.entries, &f)?);
                Ok::<_, archive::ArchiveError>((w, collected.entries.len()))
            })
            .await
            .map_err(|e| fail(e.to_string()))?
            .map_err(|e| fail(format!("Creating the artifacts archive failed: {e}")))?;
            for w in built.0 {
                log.warn(&w);
            }
            if built.1 == 0 {
                log.warn("No files to upload");
            } else {
                let size = tokio::fs::metadata(&file)
                    .await
                    .map(|m| m.len())
                    .unwrap_or(0);
                if size > req.max_artifact_size {
                    let _ = tokio::fs::remove_file(&file).await;
                    return Err(fail(format!(
                        "Uploading artifacts failed: the archive is {size} bytes, over the limit of {} bytes",
                        req.max_artifact_size
                    )));
                }
                log.info(&format!(
                    "Uploading artifacts... ({} files, {size} bytes)",
                    built.1
                ));
                let name = archive_file_name(a.name.as_deref());
                let mut query = vec![("artifact_type", "archive"), ("artifact_format", "zip")];
                if let Some(e) = a.expire_in.as_deref() {
                    query.push(("expire_in", e));
                }
                let res = client
                    .upload_artifact(req.job_id, &req.token, &file, &name, &query)
                    .await;
                let _ = tokio::fs::remove_file(&file).await;
                res.map_err(|e| fail(format!("Uploading artifacts failed: {e}")))?;
                log.info("Uploading artifacts as \"archive\" to coordinator... ok");
            }
        }
        if !a.reports.junit.is_empty() {
            let file = tmp.join(format!("junit-{i}.gz"));
            let (paths, p, f) = (a.reports.junit.clone(), project.to_path_buf(), file.clone());
            let n = tokio::task::spawn_blocking(move || {
                let collected = archive::collect(&p, &paths, &[])?;
                let n = archive::write_gzip_concat(&p, &collected.entries, &f)?;
                Ok::<_, archive::ArchiveError>((collected.warnings, n))
            })
            .await
            .map_err(|e| fail(e.to_string()))?
            .map_err(|e| fail(format!("Creating the JUnit report failed: {e}")))?;
            for w in n.0 {
                log.warn(&w);
            }
            if n.1 > 0 {
                let mut query = vec![("artifact_type", "junit"), ("artifact_format", "gzip")];
                if let Some(e) = a.expire_in.as_deref() {
                    query.push(("expire_in", e));
                }
                let res = client
                    .upload_artifact(req.job_id, &req.token, &file, "junit.xml.gz", &query)
                    .await;
                let _ = tokio::fs::remove_file(&file).await;
                res.map_err(|e| fail(format!("Uploading the JUnit report failed: {e}")))?;
                log.info("Uploading artifacts as \"junit\" to coordinator... ok");
            } else {
                let _ = tokio::fs::remove_file(&file).await;
            }
        }
    }
    Ok(())
}

// -------------------------------------------------------------- services --

pub async fn wait_services(req: &HelperRequest, log: &dyn Log) -> Result<(), HelperError> {
    let deadline = Instant::now() + Duration::from_secs(req.wait_timeout.max(1));
    let mut failed = Vec::new();
    for target in &req.wait_for {
        let mut ok = false;
        while Instant::now() < deadline {
            let attempt = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::net::TcpStream::connect(target.as_str()),
            )
            .await;
            if let Ok(Ok(_)) = attempt {
                ok = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if !ok {
            failed.push(target.clone());
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        for t in &failed {
            log.warn(&format!("Service {t} did not accept connections in time"));
        }
        Err(fail("some services are not reachable"))
    }
}

/// Entry point of `bigit-runner helper`: one JSON request line on stdin.
pub async fn main_from_stdin() -> i32 {
    let mut line = String::new();
    let mut stdin = tokio::io::BufReader::new(tokio::io::stdin());
    use tokio::io::AsyncBufReadExt;
    if let Err(e) = stdin.read_line(&mut line).await {
        StdoutLog.error(&format!("cannot read helper request: {e}"));
        return 2;
    }
    let req: HelperRequest = match serde_json::from_str(line.trim()) {
        Ok(r) => r,
        Err(e) => {
            StdoutLog.error(&format!("invalid helper request: {e}"));
            return 2;
        }
    };
    #[cfg(unix)]
    {
        // With a known job user the tree is chowned to it, so files keep
        // normal permissions. With the image's (unknown) user they must stay
        // writable by anyone, as GitLab's helper does.
        let mask = match req.build_user {
            Some(BuildUser::Id { .. }) => rustix::fs::Mode::from_raw_mode(0o022),
            _ => rustix::fs::Mode::empty(),
        };
        rustix::process::umask(mask);
    }
    match run(&req, &StdoutLog).await {
        Ok(()) => 0,
        Err(e) => {
            StdoutLog.error(&e.to_string());
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validators() {
        assert!(valid_sha("0123abcd"));
        assert!(!valid_sha("--upload-pack=x"));
        assert!(valid_ref_arg("main"));
        assert!(valid_ref_arg("feature/x-1"));
        assert!(!valid_ref_arg("-x"));
        assert!(!valid_ref_arg("a..b"));
        assert!(valid_refspec("+refs/heads/main:refs/remotes/origin/main"));
        assert!(!valid_refspec("--upload-pack=evil"));
        assert!(!valid_refspec("+-x"));
        assert!(valid_cache_key("cargo-abc123"));
        assert!(!valid_cache_key("../x"));
        assert!(!valid_cache_key(".."));
        assert!(!valid_cache_key(""));
    }

    #[test]
    fn git_env_scopes_the_token() {
        let u = url::Url::parse("https://bigit.example:8443/team/api.git").unwrap();
        let env = git_env(&u, &Secret::new("bgj_tok"), None, Path::new("/tmp"));
        let get = |k: &str| env.iter().find(|(a, _)| a == k).map(|(_, b)| b.clone());
        let count: usize = get("GIT_CONFIG_COUNT").unwrap().parse().unwrap();
        let keys: Vec<String> = (0..count)
            .map(|i| get(&format!("GIT_CONFIG_KEY_{i}")).unwrap())
            .collect();
        assert!(keys.contains(&"http.https://bigit.example:8443/.extraHeader".to_owned()));
        assert!(keys.contains(&"protocol.allow".to_owned()));
        assert!(!keys.contains(&"protocol.http.allow".to_owned()));
        // The token is only in the header value, base64-encoded, never in argv.
        let header = (0..count)
            .find(|i| {
                get(&format!("GIT_CONFIG_KEY_{i}"))
                    .unwrap()
                    .ends_with("extraHeader")
            })
            .map(|i| get(&format!("GIT_CONFIG_VALUE_{i}")).unwrap())
            .unwrap();
        let b64 = header.strip_prefix("Authorization: Basic ").unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        assert_eq!(decoded, b"gitlab-ci-token:bgj_tok");
        assert_eq!(get("GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
    }

    #[test]
    fn file_names() {
        assert_eq!(archive_file_name(Some("default")), "default.zip");
        assert_eq!(archive_file_name(Some("../../x y")), "_.._x_y.zip");
        assert_eq!(archive_file_name(None), "artifacts.zip");
        assert_eq!(archive_file_name(Some("..")), "artifacts.zip");
    }

    #[test]
    fn request_debug_hides_token() {
        let req = HelperRequest {
            action: HelperAction::Prepare,
            server_url: "https://x".into(),
            ca_pem: None,
            job_id: 1,
            project_id: 2,
            token: Secret::new("bgj_secret"),
            project_dir: "/builds/p".into(),
            tmp_dir: "/builds/p.tmp".into(),
            git: None,
            cache: vec![],
            dependencies: vec![],
            artifacts: vec![],
            job_succeeded: true,
            max_artifact_size: 1,
            max_extract_size: 1,
            wait_for: vec![],
            wait_timeout: 0,
            build_user: Some(BuildUser::Id {
                uid: 1000,
                gid: 1000,
            }),
        };
        assert!(!format!("{req:?}").contains("bgj_secret"));
        let json = serde_json::to_string(&req).unwrap();
        let back: HelperRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.token.expose(), "bgj_secret");
        assert_eq!(back.build_user, req.build_user);
        assert!(
            json.contains(r#""build_user":{"kind":"id","uid":1000,"gid":1000}"#),
            "{json}"
        );
    }
}

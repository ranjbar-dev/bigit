//! The runner protocol (docs/CI_SPEC.md §5).
//!
//! Mounted outside the API's 10 MiB body limit and 30 s timeout: the job request is a
//! long poll (≤50 s) and artifacts and caches are streamed to storage with their own caps.
//! Runner and job tokens are looked up by SHA-256 hash; nothing here accepts a session.
//! The job token stays usable for trace, state and artifact uploads while the job is
//! `running`, including after a cancel or timeout (the runner then runs `after_script`),
//! but its git and API access ends when the cancel or timeout is requested.
use super::*;
use crate::ci::process::{self, Final};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, FromRequestParts, Path, Query},
    http::{HeaderMap, HeaderValue, header, request::Parts},
    response::{IntoResponse, Response},
};
use bigit_ci::{
    FailureReason, PlannedJob,
    config::{CacheKey, Executor},
    payload::{ArtifactFile, DependencyPayload, DispatchInfo, GitInfo, PipelineRef, ProjectRef},
    predefined::{self, JobRuntimeInfo, PipelineInfo, RefKind},
    vars::{JobVariableLayers, VariableSet, assemble_job_variables, expand},
};
use bigit_crypto::digest;
use bigit_db::ci::{files, reports, runners as rdb};
use bigit_storage::{
    ArtifactFile as StoredFile, PutOptions, Storage, StorageError, StorageKey, UploadSecret,
};
use futures_util::StreamExt;
use secrecy::ExposeSecret;
use serde::Deserialize;
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

/// Longest job-request wait.
#[cfg(not(test))]
const LONG_POLL: Duration = Duration::from_secs(50);
#[cfg(test)]
const LONG_POLL: Duration = Duration::from_millis(300);
/// A pick is retried at least this often while waiting (other server processes).
const RECHECK: Duration = Duration::from_secs(5);
/// Trace stored per job (SECURITY.md §7); more is counted but dropped.
pub(crate) const TRACE_CAP: i64 = 16 * 1024 * 1024;
/// Largest trace chunk per request.
const TRACE_CHUNK: usize = 1024 * 1024;
/// Artifacts archive cap (SECURITY.md §4).
const ARTIFACTS_CAP: u64 = 1024 * 1024 * 1024;
/// JUnit report cap.
const JUNIT_CAP: u64 = 10 * 1024 * 1024;
/// Cache archive cap.
const CACHE_CAP: u64 = 2 * 1024 * 1024 * 1024;
/// Default artifact expiry (GitLab: 30 days).
const DEFAULT_EXPIRE_S: i64 = 30 * 24 * 3600;
/// Registration tokens expire after this many days.
pub(crate) const REGISTRATION_TTL_DAYS: i32 = 30;

static QUEUE: Notify = Notify::const_new();
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn epoch() -> &'static str {
    static EPOCH: OnceLock<String> = OnceLock::new();
    EPOCH.get_or_init(|| uuid::Uuid::new_v4().simple().to_string()[..8].to_owned())
}

/// Wakes waiting job requests: jobs became pending.
pub(crate) fn wake() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    QUEUE.notify_waiters();
}

fn cursor() -> String {
    format!("{}-{}", epoch(), GENERATION.load(Ordering::SeqCst))
}

pub(crate) fn register(router: Router) -> Router {
    let r = Router::new();
    let r = api::runner_register(r, register_runner);
    let r = api::runner_verify(r, verify);
    let r = api::runner_unregister(r, unregister);
    let r = api::runner_request_job(r, request_job);
    let r = api::runner_update_job(r, update_job);
    let r = api::runner_upload_artifacts(r, upload_artifacts);
    let r = api::runner_download_artifacts(r, download_artifacts);
    let r = api::runner_get_cache(r, get_cache);
    let r = api::runner_put_cache(r, put_cache);
    let r = r.layer(DefaultBodyLimit::max(64 * 1024));
    let r = api::runner_trace(r, trace).layer(DefaultBodyLimit::max(TRACE_CHUNK));
    router.merge(r.layer(tower::limit::GlobalConcurrencyLimitLayer::new(512)))
}

/// Request facts for the runner endpoints (no session, no CSRF).
pub(crate) struct Runner {
    pool: PgPool,
    ip: String,
}

impl<S: Sync> FromRequestParts<S> for Runner {
    type Rejection = Status;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        Ok(Self {
            pool: parts.extensions.get::<PgPool>().ok_or(ERROR)?.clone(),
            ip: crate::identity::client_ip(parts).to_string(),
        })
    }
}

impl Runner {
    async fn throttle(&self, bucket: &str, id: &str, max: u32, window_seconds: u32) -> Result<()> {
        let key = digest(&format!("{bucket}|{id}"));
        let window = bigit_db::identity::throttle(
            &self.pool,
            &format!("{key:x?}"),
            bigit_db::identity::Limit {
                max,
                window_seconds,
            },
        )
        .await
        .map_err(internal)?;
        if window.allowed {
            Ok(())
        } else {
            Err(Status::TOO_MANY_REQUESTS)
        }
    }

    async fn runner(&self, token: &str) -> Result<rdb::Runner> {
        self.throttle("runner-ip", &self.ip, 1200, 60).await?;
        if !token.starts_with("bgr_") || token.len() != 55 {
            return Err(DENIED);
        }
        rdb::authenticate(&self.pool, &digest(token), Some(&self.ip))
            .await
            .map_err(internal)?
            .ok_or(DENIED)
    }

    /// The running job a job token belongs to. A token of another job, an unknown token
    /// or a finished job is 403; the `Job-Status` header then tells the runner the state.
    /// An AI job token is accepted only where `allow_ai` (trace and job state): agent jobs
    /// have no artifacts, caches or dependencies.
    async fn job(
        &self,
        token: Option<&str>,
        job: Option<i64>,
    ) -> std::result::Result<rdb::TokenJob, Response> {
        self.job_as(token, job, false).await
    }

    async fn job_as(
        &self,
        token: Option<&str>,
        job: Option<i64>,
        allow_ai: bool,
    ) -> std::result::Result<rdb::TokenJob, Response> {
        let refuse = |status: Option<&str>| {
            let mut r = DENIED.into_response();
            if let Some(s) = status.and_then(|s| HeaderValue::from_str(s).ok()) {
                r.headers_mut().insert("job-status", s);
            }
            r
        };
        if let Err(s) = self.throttle("job-ip", &self.ip, 6000, 60).await {
            return Err(s.into_response());
        }
        let token = token
            .filter(|t| t.starts_with("bgj_") && t.len() == 55)
            .ok_or_else(|| refuse(None))?;
        let found = rdb::job_for_token(&self.pool, &digest(token))
            .await
            .map_err(|e| internal(e).into_response())?
            .ok_or_else(|| refuse(None))?;
        if job.is_some_and(|j| j != found.job_id) || (found.ai && !allow_ai) {
            return Err(refuse(None));
        }
        if !found.active {
            return Err(refuse(Some(&found.status)));
        }
        Ok(found)
    }
}

fn job_token(headers: &HeaderMap) -> Option<&str> {
    headers.get("job-token").and_then(|v| v.to_str().ok())
}

fn remote_state(job: &rdb::TokenJob) -> &'static str {
    if job.canceling { "canceled" } else { "running" }
}

// ---------------------------------------------------------------------------------------
// Register, verify, unregister.

fn clean(text: Option<&str>, max: usize) -> Result<Option<String>> {
    match text {
        Some(t) if t.chars().count() > max || t.chars().any(char::is_control) => Err(BAD),
        Some("") => Ok(None),
        Some(t) => Ok(Some(t.to_owned())),
        None => Ok(None),
    }
}

pub(crate) fn valid_tags(tags: &[String]) -> Result<Vec<String>> {
    if tags.len() > 50 {
        return Err(BAD);
    }
    let mut out: Vec<String> = Vec::with_capacity(tags.len());
    for t in tags {
        let t = t.trim();
        if t.is_empty() || t.len() > 255 || t.chars().any(char::is_control) || t.contains(',') {
            return Err(BAD);
        }
        if !out.iter().any(|o| o == t) {
            out.push(t.to_owned());
        }
    }
    out.sort();
    Ok(out)
}

async fn register_runner(r: Runner, Json(input): Json<api::RunnerRegister>) -> Result<Response> {
    r.throttle("runner-register", &r.ip, 10, 900).await?;
    let token = input.registration_token.as_str();
    if !token.starts_with("bgrt_") || token.len() != 56 {
        return Err(DENIED);
    }
    let reg = rdb::registration(&r.pool, &digest(token))
        .await
        .map_err(internal)?
        .ok_or(DENIED)?;
    let tags = valid_tags(&input.tags)?;
    let mut executors: Vec<String> = Vec::new();
    for e in &input.executors {
        if !matches!(e.as_str(), "docker" | "shell" | "agent") {
            return Err(BAD);
        }
        if !executors.contains(e) {
            executors.push(e.clone());
        }
    }
    if executors.is_empty() {
        executors.push("docker".into());
    }
    let max_concurrent = input.max_concurrent.unwrap_or(1);
    if !(1..=1000).contains(&max_concurrent) {
        return Err(BAD);
    }
    let description = clean(Some(&input.description), 255)?.unwrap_or_default();
    let (version, platform, architecture) = (
        clean(input.version.as_deref(), 64)?,
        clean(input.platform.as_deref(), 64)?,
        clean(input.architecture.as_deref(), 64)?,
    );
    let secret = crate::tokens::issue_secret("bgr_")?;
    let raw = secret.expose_secret();
    let id = rdb::register(
        &r.pool,
        &rdb::NewRunner {
            scope_type: &reg.scope_type,
            scope_id: reg.scope_id,
            description: &description,
            hash: &digest(raw),
            prefix: &raw[..8],
            run_untagged: input.run_untagged.unwrap_or(tags.is_empty()),
            tags: &tags,
            executors: &executors,
            max_concurrent,
            version: version.as_deref(),
            platform: platform.as_deref(),
            architecture: architecture.as_deref(),
            ip: Some(&r.ip),
        },
    )
    .await
    .map_err(internal)?;
    tracing::info!(runner_id = id, scope = %reg.scope_type, "runner registered");
    Ok((
        Status::CREATED,
        Json(api::RunnerRegistered {
            id,
            token: raw.to_owned(),
        }),
    )
        .into_response())
}

async fn verify(
    r: Runner,
    Json(input): Json<api::RunnerToken>,
) -> Result<Json<api::RunnerVerified>> {
    let runner = r.runner(&input.token).await?;
    Ok(Json(api::RunnerVerified { id: runner.id }))
}

async fn unregister(r: Runner, Json(input): Json<api::RunnerToken>) -> Result<Status> {
    let runner = r.runner(&input.token).await?;
    rdb::unregister(&r.pool, runner.id)
        .await
        .map_err(internal)?;
    tracing::info!(runner_id = runner.id, "runner unregistered");
    Ok(Status::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------
// Job request.

fn no_job() -> Response {
    let mut resp = Status::NO_CONTENT.into_response();
    if let Ok(v) = HeaderValue::from_str(&cursor()) {
        resp.headers_mut().insert("x-bigit-last-update", v);
    }
    resp
}

async fn request_job(r: Runner, Json(input): Json<api::JobRequest>) -> Result<Response> {
    let runner = r.runner(&input.token).await?;
    if runner.paused || input.capacity == Some(0) {
        return Ok(no_job());
    }
    let offered: Vec<&str> = if input.executors.is_empty() {
        runner.executors.iter().map(String::as_str).collect()
    } else {
        input
            .executors
            .iter()
            .map(String::as_str)
            .filter(|e| runner.executors.iter().any(|x| x == e))
            .collect()
    };
    let mut kinds = Vec::new();
    if offered.iter().any(|e| matches!(*e, "docker" | "shell")) {
        kinds.push("default".to_owned());
    }
    if offered.contains(&"agent") {
        kinds.push("agent".to_owned());
    }
    if kinds.is_empty() {
        return Ok(no_job());
    }
    let executor = ["docker", "shell"]
        .into_iter()
        .find(|e| offered.contains(e))
        .unwrap_or("agent");
    let deadline = tokio::time::Instant::now() + LONG_POLL;
    loop {
        let notified = QUEUE.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if let Some(payload) = dispatch(&r.pool, &runner, &kinds, executor).await? {
            let mut resp = (Status::CREATED, Json(payload)).into_response();
            if let Ok(v) = HeaderValue::from_str(&cursor()) {
                resp.headers_mut().insert("x-bigit-last-update", v);
            }
            return Ok(resp);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Ok(no_job());
        }
        let wait = RECHECK.min(deadline - now);
        tokio::select! {
            () = &mut notified => {}
            () = tokio::time::sleep(wait) => {}
        }
    }
}

/// Claims one job and builds its payload. `None`: nothing to run right now.
async fn dispatch(
    pool: &PgPool,
    runner: &rdb::Runner,
    kinds: &[String],
    executor: &str,
) -> Result<Option<serde_json::Value>> {
    let mut tx = pool.begin().await.map_err(internal)?;
    let Some(picked) = rdb::pick(&mut tx, runner, kinds).await.map_err(internal)? else {
        return Ok(None);
    };
    if let Some(group) = &picked.resource_group
        && !rdb::lock_resource(&mut tx, picked.project_id, group, picked.id)
            .await
            .map_err(internal)?
    {
        return Ok(None);
    }
    if picked.executor_kind == "agent" {
        return crate::ai::dispatch(pool, tx, runner, &picked).await;
    }
    let spec: PlannedJob = serde_json::from_value(picked.spec.clone()).map_err(internal)?;
    let project = db::project(pool, picked.project_id)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    let timeout = spec.effective_timeout(
        u64::try_from(project.timeout_s).ok(),
        runner.maximum_timeout_s.and_then(|t| u64::try_from(t).ok()),
    );
    let timeout_s = i32::try_from(timeout).unwrap_or(i32::MAX);
    let started_at = rdb::start(&mut tx, picked.id, runner.id, timeout_s)
        .await
        .map_err(internal)?;
    let secret = crate::tokens::issue_secret("bgj_")?;
    let token = secret.expose_secret().to_owned();
    // Valid for the job plus the after_script grace and an hour of slack; revoked when
    // the job finishes, is canceled or times out.
    let valid_s = i64::from(timeout_s) + 300 + 3600;
    rdb::issue_job_token(
        &mut tx,
        picked.id,
        picked.project_id,
        picked.user_id,
        &digest(&token),
        &token[..8],
        valid_s,
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let effective_executor = if spec.executor == Executor::Agent {
        "agent"
    } else {
        executor
    };
    match payload(
        pool,
        &project,
        runner,
        &picked,
        &spec,
        token,
        started_at,
        timeout,
        effective_executor,
    )
    .await
    {
        Ok(p) => Ok(Some(p)),
        Err(status) => {
            tracing::error!(
                job_id = picked.id,
                status = status.as_u16(),
                "job payload could not be built"
            );
            process::finish_job(
                pool,
                picked.id,
                Final {
                    state: "failed",
                    failure_reason: Some(FailureReason::DataIntegrityFailure),
                    exit_code: None,
                    checksum: None,
                },
            )
            .await?;
            Ok(None)
        }
    }
}

pub(crate) fn repo_url(server: &str, token: &str, full_path: &str) -> String {
    match server.split_once("://") {
        Some((scheme, host)) => {
            format!("{scheme}://gitlab-ci-token:{token}@{host}/{full_path}.git")
        }
        None => format!("https://gitlab-ci-token:{token}@{server}/{full_path}.git"),
    }
}

/// `key:files` cache keys: a digest of the files' blob ids at the commit (GitLab uses the
/// last commit that changed them; any change still yields a new key).
fn files_key(project: i64, sha: &str, files: &[String], prefix: Option<&str>) -> Result<String> {
    let root = crate::refs::storage::root(project)?;
    let reader = bigit_git::read::Reader::open(&root).map_err(|_| ERROR)?;
    let id = bigit_git::read::oid(sha).map_err(|_| ERROR)?;
    let mut parts = Vec::new();
    for f in files {
        if let Ok(file) = reader.file(id, f, 0) {
            parts.push(format!("{f}:{}", file.id));
        }
    }
    let key = if parts.is_empty() {
        "default".to_owned()
    } else {
        let hex: String = digest(&parts.join("\n"))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        hex[..40].to_owned()
    };
    Ok(match prefix {
        Some(p) if !p.is_empty() => format!("{p}-{key}"),
        _ => key,
    })
}

#[allow(clippy::too_many_arguments)]
async fn payload(
    pool: &PgPool,
    project: &db::ProjectCi,
    runner: &rdb::Runner,
    picked: &rdb::Picked,
    spec: &PlannedJob,
    token: String,
    started_at: String,
    timeout: u64,
    executor: &str,
) -> Result<serde_json::Value> {
    // The claim must release its job lock before processing takes the pipeline lock.
    process::process(pool, picked.pipeline_id).await?;
    let pipeline = db::pipeline(pool, picked.project_id, picked.pipeline_id)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    let info: PipelineInfo = serde_json::from_value(pipeline.info.clone()).map_err(internal)?;
    let key = crate::identity::master().await?;
    let layers = super::create::layers(pool, project, picked.protected).await?;
    let pipeline_vars = super::create::open_pipeline_variables(
        key,
        pipeline.id,
        pipeline.variables_enc.as_deref(),
    )?;
    let runtime = JobRuntimeInfo {
        job_id: picked.id,
        job_token: token.clone(),
        started_at,
        runner_id: runner.id,
        runner_tags: runner.tags.clone(),
    };
    let mut predefined_vars = predefined::pipeline_variables(&info);
    predefined_vars.extend(predefined::job_variables(
        &spec.name,
        &spec.stage,
        spec.node,
        spec.environment.as_deref(),
    ));
    predefined_vars.extend(predefined::runtime_variables(&info, &runtime));
    let variables = assemble_job_variables(&JobVariableLayers {
        predefined: &predefined_vars,
        instance: &layers.instance,
        groups: &layers.groups,
        project: &layers.project,
        yaml: &spec.variables,
        pipeline: &pipeline_vars,
        ref_protected: picked.protected,
        environment: spec.environment.as_deref(),
    });
    let set: VariableSet = variables.iter().cloned().collect();
    let mut cache_keys = Vec::with_capacity(spec.cache.len());
    for c in &spec.cache {
        cache_keys.push(Some(match &c.key {
            CacheKey::Literal(k) => expand(k, &set),
            CacheKey::Files { files, prefix } => {
                let (files, prefix, sha) = (
                    files.clone(),
                    prefix.as_ref().map(|p| expand(p, &set)),
                    pipeline.sha.clone(),
                );
                let id = project.id;
                crate::refs::storage::run(move || files_key(id, &sha, &files, prefix.as_deref()))
                    .await?
            }
        }));
    }
    let deps = rdb::dependencies(pool, pipeline.id, &spec.dependencies)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|d| DependencyPayload {
            job_id: d.job_id,
            name: d.name,
            artifact_file: d
                .size
                .and_then(|s| u64::try_from(s).ok())
                .map(|size| ArtifactFile { size }),
        })
        .collect();
    let refspecs = match info.ref_kind {
        RefKind::Branch => vec![format!(
            "+refs/heads/{0}:refs/remotes/origin/{0}",
            info.ref_name
        )],
        RefKind::Tag => vec![format!("+refs/tags/{0}:refs/tags/{0}", info.ref_name)],
    };
    let git = GitInfo {
        repo_url: repo_url(&info.server_url, &token, &project.full_path),
        git_ref: info.ref_name.clone(),
        sha: pipeline.sha.clone(),
        before_sha: pipeline
            .before_sha
            .clone()
            .unwrap_or_else(|| bigit_core::refs::ZERO.to_owned()),
        refspecs,
        depth: info.git_depth,
        strategy: info.git_strategy,
        submodule_strategy: info.git_submodule_strategy,
    };
    let mut payload = bigit_ci::payload::build_payload(
        spec,
        DispatchInfo {
            job_id: picked.id,
            token,
            pipeline: PipelineRef {
                id: pipeline.id,
                iid: pipeline.iid,
            },
            project: ProjectRef {
                id: project.id,
                full_path: project.full_path.clone(),
            },
            git,
            executor: executor.to_owned(),
            timeout,
            variables,
            dependencies: deps,
            cache_keys,
        },
    )
    .map_err(internal)?;
    // `cache:policy` may be a `$VARIABLE`; the runner only accepts the literal values.
    for c in &mut payload.cache {
        let policy = expand(&c.policy, &set);
        c.policy = if matches!(policy.as_str(), "pull" | "push" | "pull-push") {
            policy
        } else {
            "pull-push".into()
        };
    }
    serde_json::to_value(&payload).map_err(internal)
}

// ---------------------------------------------------------------------------------------
// Trace and state.

fn parse_range(headers: &HeaderMap) -> Result<Option<(i64, i64)>> {
    let Some(v) = headers.get(header::CONTENT_RANGE) else {
        return Ok(None);
    };
    let s = v.to_str().map_err(|_| BAD)?;
    let s = s
        .strip_prefix("bytes ")
        .or_else(|| s.strip_prefix("bytes="))
        .unwrap_or(s);
    let (a, b) = s.split_once('-').ok_or(BAD)?;
    let b = b.split('/').next().unwrap_or(b);
    let (a, b): (i64, i64) = (
        a.trim().parse().map_err(|_| BAD)?,
        b.trim().parse().map_err(|_| BAD)?,
    );
    if a < 0 || b < a - 1 {
        return Err(BAD);
    }
    Ok(Some((a, b)))
}

fn trace_response(status: Status, size: i64, job_status: &str) -> Response {
    let mut r = status.into_response();
    let h = r.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&format!("0-{size}")) {
        h.insert(header::RANGE, v);
    }
    if let Ok(v) = HeaderValue::from_str(job_status) {
        h.insert("job-status", v);
    }
    h.insert(
        "x-bigit-trace-update-interval",
        HeaderValue::from_static("3"),
    );
    r
}

async fn trace(r: Runner, Path(id): Path<i64>, headers: HeaderMap, body: Bytes) -> Response {
    let job = match r.job_as(job_token(&headers), Some(id), true).await {
        Ok(j) => j,
        Err(resp) => return resp,
    };
    let range = match parse_range(&headers) {
        Ok(r) => r,
        Err(s) => return s.into_response(),
    };
    let state = remote_state(&job);
    let Some((start, end)) = range else {
        if !body.is_empty() {
            return BAD.into_response();
        }
        let size = match files_size(&r.pool, id).await {
            Ok(s) => s,
            Err(s) => return s.into_response(),
        };
        return trace_response(Status::ACCEPTED, size, state);
    };
    if usize::try_from(end - start + 1).ok() != Some(body.len()) {
        return BAD.into_response();
    }
    match files::append_trace(&r.pool, id, start, &body, TRACE_CAP).await {
        Ok(files::Append::Accepted(size)) => trace_response(Status::ACCEPTED, size, state),
        Ok(files::Append::Mismatch(size)) => {
            trace_response(Status::RANGE_NOT_SATISFIABLE, size, state)
        }
        Ok(files::Append::Finished) => {
            let mut resp = DENIED.into_response();
            resp.headers_mut()
                .insert("job-status", HeaderValue::from_static("canceled"));
            resp
        }
        Err(e) => internal(e).into_response(),
    }
}

async fn files_size(pool: &PgPool, job: i64) -> Result<i64> {
    let mut conn = pool.acquire().await.map_err(internal)?;
    Ok(db::job_for_update(&mut conn, job)
        .await
        .map_err(internal)?
        .map_or(0, |j| j.trace_size))
}

/// CRC32 of the stored trace, when the whole trace was stored.
async fn stored_crc(pool: &PgPool, job: i64, size: i64) -> Result<Option<String>> {
    if size > TRACE_CAP {
        return Ok(None);
    }
    let data = files::trace(pool, job, 0, size.max(1))
        .await
        .map_err(internal)?;
    Ok(Some(format!("crc32:{:08x}", crc32fast::hash(&data))))
}

async fn update_job(r: Runner, Path(id): Path<i64>, Json(input): Json<api::JobUpdate>) -> Response {
    let job = match r.job_as(Some(&input.token), Some(id), true).await {
        Ok(j) => j,
        Err(resp) => return resp,
    };
    let respond = |state: &str| {
        let mut resp = Json(api::JobUpdated {
            remote_state: state.to_owned(),
        })
        .into_response();
        if let Ok(v) = HeaderValue::from_str(state) {
            resp.headers_mut().insert("job-status", v);
        }
        resp
    };
    match input.state.as_str() {
        "running" => match rdb::seen(&r.pool, id).await {
            Ok(()) => respond(remote_state(&job)),
            Err(e) => internal(e).into_response(),
        },
        state @ ("success" | "failed" | "canceled") => {
            let reason = input
                .failure_reason
                .as_deref()
                .map(|s| FailureReason::parse(s).unwrap_or(FailureReason::UnknownFailure));
            if let Some(c) = &input.checksum {
                let size = files_size(&r.pool, id).await.unwrap_or(0);
                match stored_crc(&r.pool, id, size).await {
                    Ok(Some(ours)) if &ours != c => {
                        tracing::warn!(job_id = id, "trace checksum mismatch");
                    }
                    Ok(_) => {}
                    Err(s) => return s.into_response(),
                }
            }
            let checksum = input.checksum.as_deref().filter(|c| {
                c.len() == 14
                    && c.starts_with("crc32:")
                    && c[6..].bytes().all(|b| b.is_ascii_hexdigit())
            });
            match process::finish_job(
                &r.pool,
                id,
                Final {
                    state,
                    failure_reason: reason,
                    exit_code: input.exit_code,
                    checksum,
                },
            )
            .await
            {
                Ok(status) => respond(&status),
                Err(s) => s.into_response(),
            }
        }
        _ => BAD.into_response(),
    }
}

// ---------------------------------------------------------------------------------------
// Artifacts.

#[derive(Deserialize)]
struct UploadQuery {
    artifact_type: Option<String>,
    artifact_format: Option<String>,
    expire_in: Option<String>,
}

fn boundary(headers: &HeaderMap) -> Option<String> {
    let ct = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
    let (mime, params) = ct.split_once(';')?;
    if !mime.trim().eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    params.split(';').find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        k.trim()
            .eq_ignore_ascii_case("boundary")
            .then(|| v.trim().trim_matches('"').to_owned())
            .filter(|b| (1..=70).contains(&b.len()))
    })
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Streams the body of the single `file` part of a multipart request.
async fn file_part(body: Body, boundary: &str) -> Result<impl tokio::io::AsyncRead + Unpin + Send> {
    let mut stream = body.into_data_stream();
    let mut buf: Vec<u8> = Vec::new();
    let start = format!("--{boundary}\r\n");
    let header_end = loop {
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 16 * 1024 {
            return Err(BAD);
        }
        match stream.next().await {
            Some(Ok(chunk)) => buf.extend_from_slice(&chunk),
            _ => return Err(BAD),
        }
    };
    let Some(head) = buf
        .get(..header_end)
        .and_then(|h| h.strip_prefix(start.as_bytes()))
    else {
        return Err(BAD);
    };
    let headers = String::from_utf8_lossy(head).to_ascii_lowercase();
    if !headers.contains("name=\"file\"") {
        return Err(BAD);
    }
    let rest = buf.split_off(header_end + 4);
    let delim = format!("\r\n--{boundary}").into_bytes();
    struct State<S> {
        stream: S,
        buf: Vec<u8>,
        delim: Vec<u8>,
        done: bool,
    }
    let state = State {
        stream,
        buf: rest,
        delim,
        done: false,
    };
    let s = futures_util::stream::unfold(state, |mut st| async move {
        loop {
            if st.done {
                return None;
            }
            if let Some(pos) = find(&st.buf, &st.delim) {
                st.done = true;
                let out: Vec<u8> = st.buf.drain(..pos).collect();
                if out.is_empty() {
                    return None;
                }
                return Some((Ok::<Bytes, std::io::Error>(Bytes::from(out)), st));
            }
            if st.buf.len() > st.delim.len() + 64 * 1024 {
                let keep = st.buf.len() - st.delim.len();
                let out: Vec<u8> = st.buf.drain(..keep).collect();
                return Some((Ok(Bytes::from(out)), st));
            }
            match st.stream.next().await {
                Some(Ok(chunk)) => st.buf.extend_from_slice(&chunk),
                Some(Err(e)) => {
                    st.done = true;
                    return Some((Err(std::io::Error::other(e)), st));
                }
                None => {
                    st.done = true;
                    return Some((
                        Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "unterminated multipart body",
                        )),
                        st,
                    ));
                }
            }
        }
    });
    Ok(tokio_util::io::StreamReader::new(Box::pin(s)))
}

fn storage_error(e: StorageError) -> Status {
    match e {
        StorageError::TooLarge { .. } => Status::PAYLOAD_TOO_LARGE,
        StorageError::Io(ref io)
            if io.kind() == std::io::ErrorKind::UnexpectedEof
                || io.kind() == std::io::ErrorKind::Other =>
        {
            BAD
        }
        other => internal(other),
    }
}

async fn upload_artifacts(
    r: Runner,
    Path(id): Path<i64>,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let job = match r.job(job_token(&headers), Some(id)).await {
        Ok(j) => j,
        Err(resp) => return resp,
    };
    let run = async {
        let kind = q.artifact_type.as_deref().unwrap_or("archive");
        let format =
            q.artifact_format
                .as_deref()
                .unwrap_or(if kind == "junit" { "gzip" } else { "zip" });
        match (kind, format) {
            ("archive", "zip") | ("junit", "gzip") => {}
            _ => return Err(BAD),
        }
        let expire = match q.expire_in.as_deref() {
            None | Some("") => Some(DEFAULT_EXPIRE_S),
            Some(e) if e.trim().eq_ignore_ascii_case("never") => None,
            Some(e) => Some(
                bigit_ci::duration::parse_duration(e)
                    .ok()
                    .and_then(|s| i64::try_from(s).ok())
                    .ok_or(BAD)?,
            ),
        };
        let boundary = boundary(&headers).ok_or(BAD)?;
        let mut reader = file_part(body, &boundary).await?;
        if kind == "junit" {
            let mut data = Vec::new();
            let mut limited = tokio::io::AsyncReadExt::take(&mut reader, JUNIT_CAP + 1);
            tokio::io::AsyncReadExt::read_to_end(&mut limited, &mut data)
                .await
                .map_err(|_| BAD)?;
            if data.len() as u64 > JUNIT_CAP {
                return Err(Status::PAYLOAD_TOO_LARGE);
            }
            store_junit(&r.pool, job.project_id, id, data, expire).await?;
            return Ok(Status::CREATED);
        }
        let storage = crate::uploads::storage().await?;
        let key =
            StorageKey::artifact(job.project_id, id, StoredFile::Archive).map_err(|_| ERROR)?;
        let stored = storage
            .put(&key, reader, PutOptions::max_bytes(ARTIFACTS_CAP))
            .await
            .map_err(storage_error)?;
        // Reject archives that are not zip files or carry unsafe entry names.
        if let Err(status) = super::zip::validate(storage, &key).await {
            let _ = storage.delete(&key).await;
            return Err(status);
        }
        files::save_artifact(
            &r.pool,
            &files::NewArtifact {
                job_id: id,
                project_id: job.project_id,
                kind: "archive",
                file_format: "zip",
                size: i64::try_from(stored.size).unwrap_or(i64::MAX),
                sha256: &stored.sha256.to_hex(),
                report: None,
                expire_in_s: expire,
            },
        )
        .await
        .map_err(internal)?;
        Ok(Status::CREATED)
    };
    match run.await {
        Ok(s) | Err(s) => s.into_response(),
    }
}

/// Parses a JUnit upload off the runtime and stores its summary and failed cases. An
/// unreadable report is stored as invalid; the upload still succeeds.
async fn store_junit(
    pool: &PgPool,
    project: i64,
    job: i64,
    data: Vec<u8>,
    expire: Option<i64>,
) -> Result<()> {
    let (parsed, size, sha256) = tokio::task::spawn_blocking(move || {
        use sha2::Digest;
        let sha = bigit_storage::Sha256Digest(sha2::Sha256::digest(&data).into()).to_hex();
        (super::junit::parse(&data), data.len(), sha)
    })
    .await
    .map_err(internal)?;
    let size = i64::try_from(size).unwrap_or(i64::MAX);
    let (summary, report) = match parsed {
        Ok(r) => (r.summary(), Some(r)),
        Err(reason) => {
            tracing::info!(job, reason, "unreadable JUnit report");
            (super::junit::invalid(reason), None)
        }
    };
    let cases: Vec<reports::NewCase<'_>> = report
        .iter()
        .flat_map(|r| &r.cases)
        .map(|c| reports::NewCase {
            status: c.status.as_str(),
            suite: &c.suite,
            name: &c.name,
            classname: &c.classname,
            file: c.file.as_deref(),
            execution_time: c.execution_time,
            message: c.message.as_deref(),
            system_output: c.system_output.as_deref(),
        })
        .collect();
    reports::save_junit(
        pool,
        &reports::NewReport {
            job_id: job,
            project_id: project,
            size,
            sha256: &sha256,
            report: &summary,
            expire_in_s: expire,
            cases: &cases,
        },
    )
    .await
    .map_err(internal)
}

/// Streams a stored object as an attachment.
pub(crate) async fn send_file(
    key: &StorageKey,
    content_type: &'static str,
    filename: &str,
) -> Result<Response> {
    let storage = crate::uploads::storage().await?;
    let object = storage.open(key).await.map_err(internal)?.ok_or(HIDDEN)?;
    let mut resp =
        Body::from_stream(tokio_util::io::ReaderStream::new(object.reader)).into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(object.size));
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
            .map_err(|_| ERROR)?,
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    Ok(resp)
}

async fn download_artifacts(r: Runner, Path(id): Path<i64>, headers: HeaderMap) -> Response {
    let caller = match r.job(job_token(&headers), None).await {
        Ok(j) => j,
        Err(resp) => return resp,
    };
    let run = async {
        let mut conn = r.pool.acquire().await.map_err(internal)?;
        let dep = db::job_for_update(&mut conn, id)
            .await
            .map_err(internal)?
            .ok_or(HIDDEN)?;
        drop(conn);
        // Dependencies come from the caller's own pipeline.
        if dep.pipeline_id != caller.pipeline_id || dep.project_id != caller.project_id {
            return Err(HIDDEN);
        }
        files::artifact(&r.pool, id, "archive")
            .await
            .map_err(internal)?
            .ok_or(HIDDEN)?;
        let key =
            StorageKey::artifact(dep.project_id, id, StoredFile::Archive).map_err(|_| ERROR)?;
        send_file(&key, "application/zip", "artifacts.zip").await
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

// ---------------------------------------------------------------------------------------
// Cache.

fn valid_cache_key(key: &str) -> bool {
    (1..=255).contains(&key.len())
        && key != "."
        && key != ".."
        && !key.chars().any(char::is_control)
}

fn cache_dir(project: i64) -> std::path::PathBuf {
    crate::uploads::root()
        .join("ci-cache")
        .join(project.to_string())
}

async fn get_cache(
    r: Runner,
    Path((project, key)): Path<(i64, String)>,
    headers: HeaderMap,
) -> Response {
    let job = match r.job(job_token(&headers), None).await {
        Ok(j) => j,
        Err(resp) => return resp,
    };
    let run = async {
        if job.project_id != project {
            return Err(DENIED);
        }
        if !valid_cache_key(&key) {
            return Err(BAD);
        }
        let entry = files::cache(&r.pool, project, job.protected, &key)
            .await
            .map_err(internal)?
            .ok_or(HIDDEN)?;
        let secret = UploadSecret::parse(&entry.secret).ok_or(ERROR)?;
        let file = match tokio::fs::File::open(cache_dir(project).join(secret.as_str())).await {
            Ok(f) => f,
            Err(_) => return Err(HIDDEN),
        };
        let size = file.metadata().await.map_err(internal)?.len();
        let mut resp = Body::from_stream(tokio_util::io::ReaderStream::new(file)).into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/zstd"),
        );
        resp.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(size));
        Ok(resp)
    };
    run.await.unwrap_or_else(IntoResponse::into_response)
}

async fn put_cache(
    r: Runner,
    Path((project, key)): Path<(i64, String)>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let job = match r.job(job_token(&headers), None).await {
        Ok(j) => j,
        Err(resp) => return resp,
    };
    let run = async {
        if job.project_id != project {
            return Err(DENIED);
        }
        if !valid_cache_key(&key) {
            return Err(BAD);
        }
        let dir = cache_dir(project);
        tokio::fs::create_dir_all(&dir).await.map_err(internal)?;
        let secret = UploadSecret::generate();
        let tmp = dir.join(format!(".tmp-{}", secret.as_str()));
        let written = write_capped(body, &tmp, CACHE_CAP).await;
        let size = match written {
            Ok(n) => n,
            Err(status) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(status);
            }
        };
        tokio::fs::rename(&tmp, dir.join(secret.as_str()))
            .await
            .map_err(internal)?;
        let old = files::save_cache(
            &r.pool,
            project,
            job.protected,
            &key,
            secret.as_str(),
            i64::try_from(size).unwrap_or(i64::MAX),
        )
        .await
        .map_err(internal)?;
        if let Some(old) = old.and_then(|s| UploadSecret::parse(&s)) {
            let _ = tokio::fs::remove_file(dir.join(old.as_str())).await;
        }
        Ok(Status::CREATED)
    };
    match run.await {
        Ok(s) | Err(s) => s.into_response(),
    }
}

async fn write_capped(body: Body, path: &std::path::Path, cap: u64) -> Result<u64> {
    use tokio::io::AsyncWriteExt;
    let mut file = tokio::fs::File::create(path).await.map_err(internal)?;
    let mut stream = body.into_data_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| BAD)?;
        total += chunk.len() as u64;
        if total > cap {
            return Err(Status::PAYLOAD_TOO_LARGE);
        }
        file.write_all(&chunk).await.map_err(internal)?;
    }
    file.sync_all().await.map_err(internal)?;
    Ok(total)
}

/// Deletes a cache object (expiry, "clear caches").
pub(crate) async fn remove_cache_file(project: i64, secret: &str) {
    if let Some(s) = UploadSecret::parse(secret) {
        let _ = tokio::fs::remove_file(cache_dir(project).join(s.as_str())).await;
    }
}

//! Running one job: phases, trace streaming, keep-alive, cancellation,
//! timeouts and the final state update.

use crate::client::{Client, ClientError, TraceResponse};
use crate::executor::{Executor, JobEnv, PhaseError, StepResult};
use crate::mask::MaskSet;
use crate::protocol::{
    FailureReason, JobPayload, JobState, JobUpdate, STEP_AFTER_SCRIPT, STEP_SCRIPT, Step,
    trace_checksum,
};
use crate::trace::{MAX_PATCH_CHUNK, Trace};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Why a job was stopped before it finished on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbortReason {
    /// The server asked to cancel (`Job-Status: canceling|canceled`).
    Canceled,
    /// The job ran past its timeout.
    Timeout,
    /// The runner is shutting down and the grace period is over.
    Shutdown,
    /// The server no longer knows the job or its token (403/404).
    JobGone,
}

/// A one-shot abort signal carrying the first reason given.
#[derive(Clone, Default)]
pub struct Abort {
    token: CancellationToken,
    reason: Arc<Mutex<Option<AbortReason>>>,
}

impl Abort {
    pub fn new() -> Abort {
        Abort::default()
    }

    pub fn trigger(&self, reason: AbortReason) {
        let mut r = self.reason.lock().unwrap_or_else(|e| e.into_inner());
        if r.is_none() {
            *r = Some(reason);
        }
        drop(r);
        self.token.cancel();
    }

    pub fn reason(&self) -> Option<AbortReason> {
        *self.reason.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_aborted(&self) -> bool {
        self.token.is_cancelled()
    }

    pub async fn aborted(&self) {
        self.token.cancelled().await;
    }
}

/// Settings shared by every job of one `[[runners]]` entry.
pub struct RunnerSettings {
    pub name: String,
    pub client: Client,
    /// Server URL as configured (used by in-process helpers).
    pub server_url: String,
    pub ca_pem: Option<String>,
    pub builds_dir: String,
    pub trace_limit: u64,
    pub max_artifact_size: u64,
    pub max_extract_size: u64,
    pub max_job_timeout: Option<u64>,
    pub keepalive_interval: Duration,
    pub trace_interval: Duration,
    /// How long the final trace flush and state update keep retrying.
    pub final_update_budget: Duration,
}

/// Everything an executor needs for one job.
pub struct JobCtx {
    pub job: Arc<JobPayload>,
    pub trace: Trace,
    pub abort: Abort,
    pub settings: Arc<RunnerSettings>,
    /// Slot number among concurrently running jobs (GitLab's concurrent id).
    pub slot: usize,
    /// Fires when the runner is forced to stop (second signal or grace over).
    pub force: CancellationToken,
}

impl JobCtx {
    /// The same job with a fresh abort signal, used to run `after_script`
    /// after the job itself was canceled or timed out.
    fn with_abort(&self, abort: Abort) -> JobCtx {
        JobCtx {
            job: self.job.clone(),
            trace: self.trace.clone(),
            abort,
            settings: self.settings.clone(),
            slot: self.slot,
            force: self.force.clone(),
        }
    }
}

/// Final result of a job as seen by the runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Success,
    ScriptFailure(i32),
    System(String),
    Aborted(AbortReason),
}

impl Outcome {
    pub fn update(&self, token: &crate::secret::Secret, checksum: String) -> JobUpdate {
        let (state, failure_reason, exit_code) = match self {
            Outcome::Success => (JobState::Success, None, Some(0)),
            Outcome::ScriptFailure(c) => (
                JobState::Failed,
                Some(FailureReason::ScriptFailure),
                Some(*c),
            ),
            Outcome::System(_) => (
                JobState::Failed,
                Some(FailureReason::RunnerSystemFailure),
                None,
            ),
            Outcome::Aborted(AbortReason::Timeout) => (
                JobState::Failed,
                Some(FailureReason::StuckOrTimeoutFailure),
                None,
            ),
            Outcome::Aborted(AbortReason::Shutdown) => (
                JobState::Failed,
                Some(FailureReason::RunnerSystemFailure),
                None,
            ),
            Outcome::Aborted(AbortReason::Canceled | AbortReason::JobGone) => {
                (JobState::Canceled, None, None)
            }
        };
        JobUpdate {
            token: token.clone(),
            state,
            failure_reason,
            exit_code,
            checksum: Some(checksum),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Outcome::Success => "success",
            Outcome::ScriptFailure(_) | Outcome::System(_) => "failed",
            Outcome::Aborted(AbortReason::Timeout | AbortReason::Shutdown) => "failed",
            Outcome::Aborted(_) => "canceled",
        }
    }
}

/// Values masked in the trace: masked variables and the job token.
pub fn mask_set(job: &JobPayload) -> MaskSet {
    let mut values: Vec<&str> = job
        .variables
        .iter()
        .filter(|v| v.masked)
        .map(|v| v.value.expose())
        .collect();
    values.push(job.token.expose());
    for v in &job.variables {
        if matches!(
            v.key.as_str(),
            "CI_JOB_TOKEN" | "CI_REGISTRY_PASSWORD" | "CI_BUILD_TOKEN"
        ) {
            values.push(v.value.expose());
        }
    }
    MaskSet::new(values.into_iter().filter(|v| !v.is_empty()))
}

/// Effective timeout: the payload's, capped by the runner's maximum.
pub fn effective_timeout(job: &JobPayload, max: Option<u64>) -> Duration {
    let t = if job.timeout == 0 { 3600 } else { job.timeout };
    Duration::from_secs(max.map_or(t, |m| t.min(m)).max(1))
}

/// Runs a job end to end and reports its final state to the server.
pub async fn run_job<E: Executor>(
    exec: Arc<E>,
    settings: Arc<RunnerSettings>,
    job: JobPayload,
    slot: usize,
    force_stop: CancellationToken,
) -> Outcome {
    let job = Arc::new(job);
    let trace = Trace::new(&mask_set(&job), settings.trace_limit);
    let abort = Abort::new();
    let ctx = JobCtx {
        job: job.clone(),
        trace: trace.clone(),
        abort: abort.clone(),
        settings: settings.clone(),
        slot,
        force: force_stop.clone(),
    };
    let span = tracing::info_span!("job", job_id = job.id, runner = %settings.name);
    let _enter = span.enter();
    tracing::info!(project_id = job.project.id, "job started");
    drop(_enter);

    let stop_uploads = CancellationToken::new();
    let uploader = tokio::spawn(trace_loop(
        settings.clone(),
        job.clone(),
        trace.clone(),
        abort.clone(),
        stop_uploads.clone(),
    ));
    let keepalive = tokio::spawn(keepalive_loop(
        settings.clone(),
        job.clone(),
        abort.clone(),
        stop_uploads.clone(),
    ));
    let timeout = effective_timeout(&job, settings.max_job_timeout);
    let watchdog = {
        let abort = abort.clone();
        let force = force_stop.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep(timeout) => abort.trigger(AbortReason::Timeout),
                _ = force.cancelled() => abort.trigger(AbortReason::Shutdown),
                _ = abort.aborted() => {}
            }
        })
    };

    let outcome = execute(exec.as_ref(), &ctx).await;
    watchdog.abort();

    match &outcome {
        Outcome::Success => trace.info("Job succeeded"),
        Outcome::ScriptFailure(c) => trace.error(&format!("Job failed: exit code {c}")),
        Outcome::System(m) => trace.error(&format!("Job failed (system failure): {m}")),
        Outcome::Aborted(AbortReason::Timeout) => trace.error(&format!(
            "Job failed: execution took longer than {} seconds",
            timeout.as_secs()
        )),
        Outcome::Aborted(AbortReason::Shutdown) => {
            trace.error("Job failed (system failure): the runner is shutting down")
        }
        Outcome::Aborted(AbortReason::Canceled | AbortReason::JobGone) => {
            trace.error("Job canceled")
        }
    }
    trace.finish();
    stop_uploads.cancel();
    let _ = uploader.await;
    let _ = keepalive.await;

    let deadline = tokio::time::Instant::now() + settings.final_update_budget;
    final_flush(&settings, &job, &trace, deadline).await;
    let update = outcome.update(&job.token, trace_checksum(trace.crc32()));
    send_final_state(&settings.client, job.id, &update, deadline).await;
    tracing::info!(job_id = job.id, result = outcome.label(), "job finished");
    outcome
}

/// Runs the executor phases. Cleanup always runs.
pub async fn execute<E: Executor>(exec: &E, ctx: &JobCtx) -> Outcome {
    let trace = &ctx.trace;
    trace.info(&format!(
        "Running with bigit-runner {} on {}",
        env!("CARGO_PKG_VERSION"),
        ctx.settings.name
    ));
    trace.section_start(
        "prepare_executor",
        &format!("Preparing the \"{}\" executor", exec.kind()),
    );
    let created = exec.create(ctx).await;
    trace.section_end("prepare_executor");
    let mut env = match created {
        Ok(env) => env,
        Err(PhaseError::Aborted) => return aborted(ctx),
        Err(PhaseError::Failed(m)) => return Outcome::System(m),
        Err(PhaseError::User(m)) => {
            trace.error(&m);
            return Outcome::ScriptFailure(1);
        }
    };
    let outcome = run_phases(&mut env, ctx).await;
    trace.section_start(
        "cleanup_file_variables",
        "Cleaning up project directory and file based variables",
    );
    env.cleanup(ctx).await;
    trace.section_end("cleanup_file_variables");
    outcome
}

fn aborted(ctx: &JobCtx) -> Outcome {
    Outcome::Aborted(ctx.abort.reason().unwrap_or(AbortReason::Canceled))
}

async fn run_phases<J: JobEnv>(env: &mut J, ctx: &JobCtx) -> Outcome {
    let trace = &ctx.trace;
    match env.prepare(ctx).await {
        Ok(()) => {}
        Err(PhaseError::Aborted) => return aborted(ctx),
        Err(PhaseError::Failed(m)) => return Outcome::System(m),
        Err(PhaseError::User(m)) => {
            trace.error(&m);
            return Outcome::ScriptFailure(1);
        }
    }
    if ctx.abort.is_aborted() {
        return aborted(ctx);
    }
    let mut outcome = Outcome::Success;
    if let Some(step) = ctx.job.step(STEP_SCRIPT) {
        trace.section_start(
            "step_script",
            "Executing \"step_script\" stage of the job script",
        );
        let limit = step_timeout(step.timeout);
        let res = env.run_step(ctx, step, limit).await;
        trace.section_end("step_script");
        outcome = match res {
            StepResult::Exit(0) => Outcome::Success,
            StepResult::Exit(c) => Outcome::ScriptFailure(c),
            StepResult::Aborted => {
                after_script_on_abort(env, ctx).await;
                return aborted(ctx);
            }
            StepResult::TimedOut => {
                ctx.abort.trigger(AbortReason::Timeout);
                after_script_on_abort(env, ctx).await;
                return aborted(ctx);
            }
            StepResult::System(m) => return Outcome::System(m),
        };
    }
    let succeeded = outcome == Outcome::Success;
    if let Some(step) = ctx.job.step(STEP_AFTER_SCRIPT)
        && step.when.applies(succeeded)
        && run_after_script(env, ctx, step, None).await == StepResult::Aborted
    {
        return aborted(ctx);
    }
    match env.finish(ctx, succeeded).await {
        Ok(()) => outcome,
        Err(PhaseError::Aborted) => aborted(ctx),
        Err(PhaseError::Failed(m)) if succeeded => Outcome::System(m),
        Err(PhaseError::User(m)) if succeeded => {
            trace.error(&m);
            Outcome::ScriptFailure(1)
        }
        Err(PhaseError::Failed(m) | PhaseError::User(m)) => {
            trace.warn(&m);
            outcome
        }
    }
}

/// Default (and fallback) `after_script` timeout, as in GitLab and bigit-ci.
pub const AFTER_SCRIPT_TIMEOUT: u64 = 300;

/// Runs `after_script` with its own timeout. Failures are reported, never
/// fatal. Returns the step result (`Exit(0)` when there is nothing to run).
/// `cap` bounds the timeout (used after a cancel or timeout).
async fn run_after_script<J: JobEnv>(
    env: &mut J,
    ctx: &JobCtx,
    step: &Step,
    cap: Option<u64>,
) -> StepResult {
    if step.script.is_empty() {
        return StepResult::Exit(0);
    }
    let trace = &ctx.trace;
    trace.section_start("after_script", "Running after_script");
    let secs = if step.timeout == 0 {
        AFTER_SCRIPT_TIMEOUT
    } else {
        step.timeout
    };
    let limit = Duration::from_secs(cap.map_or(secs, |c| secs.min(c)));
    let res = env.run_step(ctx, step, limit).await;
    trace.section_end("after_script");
    match &res {
        StepResult::Exit(0) | StepResult::Aborted => {}
        StepResult::Exit(c) => {
            trace.warn(&format!("after_script failed with exit code {c}, ignored"))
        }
        StepResult::TimedOut => trace.warn(&format!(
            "after_script timed out after {} seconds",
            limit.as_secs()
        )),
        StepResult::System(m) => trace.warn(&format!("after_script failed: {m}")),
    }
    res
}

/// After a cancel or a timeout during the script, `after_script` still runs
/// (GitLab 17.0+ does this for cancel; BiGit also does it for timeouts), with
/// its own timeout and an abort signal that only a forced runner stop fires.
/// Not run on forced shutdown or when the server no longer knows the job.
async fn after_script_on_abort<J: JobEnv>(env: &mut J, ctx: &JobCtx) {
    let reason = ctx.abort.reason();
    if !matches!(reason, Some(AbortReason::Canceled | AbortReason::Timeout))
        || ctx.force.is_cancelled()
    {
        return;
    }
    let Some(step) = ctx.job.step(STEP_AFTER_SCRIPT) else {
        return;
    };
    let abort = Abort::new();
    let guard = {
        let (abort, force) = (abort.clone(), ctx.force.clone());
        tokio::spawn(async move {
            force.cancelled().await;
            abort.trigger(AbortReason::Shutdown);
        })
    };
    ctx.trace
        .info("Running after_script after the job was stopped");
    run_after_script(
        env,
        &ctx.with_abort(abort),
        step,
        Some(AFTER_SCRIPT_TIMEOUT),
    )
    .await;
    guard.abort();
}

fn step_timeout(secs: u64) -> Duration {
    if secs == 0 {
        Duration::from_secs(u64::from(u32::MAX))
    } else {
        Duration::from_secs(secs)
    }
}

/// Sends pending trace bytes. Returns `false` when uploads must stop.
async fn flush_once(
    settings: &RunnerSettings,
    job: &JobPayload,
    trace: &Trace,
    abort: &Abort,
    mismatches: &mut u32,
    interval: &mut Duration,
) -> bool {
    // A few chunks per tick keeps a burst of output from waiting long.
    for _ in 0..8 {
        let Some((start, chunk)) = trace.pending(MAX_PATCH_CHUNK) else {
            return true;
        };
        let len = chunk.len() as u64;
        match settings
            .client
            .patch_trace(job.id, &job.token, start, chunk)
            .await
        {
            Ok(TraceResponse::Accepted {
                remote,
                interval: next,
                ..
            }) => {
                *mismatches = 0;
                let _ = trace.ack(start + len);
                if let Some(n) = next {
                    *interval = n;
                }
                if remote.should_stop() {
                    abort.trigger(AbortReason::Canceled);
                }
            }
            Ok(TraceResponse::RangeMismatch { server_len }) => {
                *mismatches += 1;
                let Some(offset) = server_len else {
                    tracing::warn!(job_id = job.id, "trace range mismatch without offset");
                    return *mismatches < 3;
                };
                if let Err(gap) = trace.ack(offset) {
                    tracing::error!(job_id = job.id, error = %gap, "trace cannot be resent");
                    return false;
                }
                if *mismatches >= 3 {
                    tracing::error!(
                        job_id = job.id,
                        "trace offsets keep diverging, stopping trace updates"
                    );
                    return false;
                }
            }
            Err(e) if e.is_job_gone() => {
                abort.trigger(AbortReason::JobGone);
                return false;
            }
            Err(e) => {
                tracing::warn!(job_id = job.id, error = %e, "trace update failed, will retry");
                return true;
            }
        }
    }
    true
}

async fn trace_loop(
    settings: Arc<RunnerSettings>,
    job: Arc<JobPayload>,
    trace: Trace,
    abort: Abort,
    stop: CancellationToken,
) {
    let mut interval = settings.trace_interval;
    let mut mismatches = 0;
    loop {
        tokio::select! {
            _ = tokio::time::sleep(interval) => {}
            _ = stop.cancelled() => return,
        }
        if !flush_once(
            &settings,
            &job,
            &trace,
            &abort,
            &mut mismatches,
            &mut interval,
        )
        .await
        {
            // Uploads are broken for good; the final flush will not retry either.
            stop.cancelled().await;
            return;
        }
    }
}

async fn final_flush(
    settings: &RunnerSettings,
    job: &JobPayload,
    trace: &Trace,
    deadline: tokio::time::Instant,
) {
    let abort = Abort::new();
    let mut mismatches = 0;
    let mut interval = Duration::ZERO;
    let mut backoff = Duration::from_millis(250);
    while trace.unacknowledged() > 0 && tokio::time::Instant::now() < deadline {
        if !flush_once(settings, job, trace, &abort, &mut mismatches, &mut interval).await
            || abort.reason() == Some(AbortReason::JobGone)
        {
            return;
        }
        if trace.unacknowledged() > 0 {
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(10));
        }
    }
}

async fn send_final_state(
    client: &Client,
    job_id: i64,
    update: &JobUpdate,
    deadline: tokio::time::Instant,
) {
    let mut backoff = Duration::from_millis(250);
    loop {
        match client.update_job(job_id, update).await {
            Ok(_) => return,
            Err(e) if retryable(&e) && tokio::time::Instant::now() < deadline => {
                tracing::warn!(job_id, error = %e, "state update failed, will retry");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
            Err(e) => {
                tracing::error!(job_id, error = %e, "giving up on the final state update");
                return;
            }
        }
    }
}

fn retryable(e: &ClientError) -> bool {
    match e.status() {
        None => !matches!(e, ClientError::Config(_)),
        Some(s) => s.is_server_error() || s.as_u16() == 429 || s.as_u16() == 408,
    }
}

async fn keepalive_loop(
    settings: Arc<RunnerSettings>,
    job: Arc<JobPayload>,
    abort: Abort,
    stop: CancellationToken,
) {
    let update = JobUpdate {
        token: job.token.clone(),
        state: JobState::Running,
        failure_reason: None,
        exit_code: None,
        checksum: None,
    };
    loop {
        tokio::select! {
            _ = tokio::time::sleep(settings.keepalive_interval) => {}
            _ = stop.cancelled() => return,
        }
        match settings.client.update_job(job.id, &update).await {
            Ok(remote) if remote.should_stop() => abort.trigger(AbortReason::Canceled),
            Ok(_) => {}
            Err(e) if e.is_job_gone() => abort.trigger(AbortReason::JobGone),
            Err(e) => tracing::warn!(job_id = job.id, error = %e, "keep-alive failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::*;
    use crate::secret::Secret;

    fn job() -> JobPayload {
        serde_json::from_value(serde_json::json!({
            "id": 1, "token": "bgj_tokenvalue",
            "pipeline": {"id": 1, "iid": 1},
            "project": {"id": 1, "full_path": "g/p"},
            "git": {"repo_url": "https://x/g/p.git", "ref": "main", "sha": "abcdef12"},
            "executor": "docker",
            "variables": [
                {"key": "SECRET", "value": "s3cr3t-value", "masked": true},
                {"key": "PLAIN", "value": "visible", "masked": false},
                {"key": "CI_JOB_TOKEN", "value": "bgj_tokenvalue"}
            ],
            "timeout": 0
        }))
        .unwrap()
    }

    #[test]
    fn masks_masked_values_and_tokens() {
        let set = mask_set(&job());
        let out = set.redact(b"s3cr3t-value visible bgj_tokenvalue");
        assert_eq!(out, b"[MASKED] visible [MASKED]");
    }

    #[test]
    fn timeouts() {
        let mut j = job();
        assert_eq!(effective_timeout(&j, None), Duration::from_secs(3600));
        j.timeout = 100;
        assert_eq!(effective_timeout(&j, Some(50)), Duration::from_secs(50));
        assert_eq!(effective_timeout(&j, Some(500)), Duration::from_secs(100));
    }

    #[test]
    fn outcomes_map_to_updates() {
        let t = Secret::new("t");
        let u = Outcome::ScriptFailure(3).update(&t, "crc32:00000000".into());
        assert_eq!(u.state, JobState::Failed);
        assert_eq!(u.failure_reason, Some(FailureReason::ScriptFailure));
        assert_eq!(u.exit_code, Some(3));
        let u = Outcome::Aborted(AbortReason::Timeout).update(&t, String::new());
        assert_eq!(u.failure_reason, Some(FailureReason::StuckOrTimeoutFailure));
        let u = Outcome::Aborted(AbortReason::Shutdown).update(&t, String::new());
        assert_eq!(u.failure_reason, Some(FailureReason::RunnerSystemFailure));
        let u = Outcome::Aborted(AbortReason::Canceled).update(&t, String::new());
        assert_eq!(u.state, JobState::Canceled);
        assert_eq!(u.failure_reason, None);
        let u = Outcome::System("x".into()).update(&t, String::new());
        assert_eq!(u.failure_reason, Some(FailureReason::RunnerSystemFailure));
        assert_eq!(
            Outcome::Success.update(&t, String::new()).exit_code,
            Some(0)
        );
    }

    #[test]
    fn abort_keeps_the_first_reason() {
        let a = Abort::new();
        assert!(!a.is_aborted());
        a.trigger(AbortReason::Canceled);
        a.trigger(AbortReason::Timeout);
        assert!(a.is_aborted());
        assert_eq!(a.reason(), Some(AbortReason::Canceled));
    }
}

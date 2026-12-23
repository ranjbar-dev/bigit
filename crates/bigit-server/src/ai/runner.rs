//! The agent job on the runner side of the server: its payload and AI job token, the
//! result submission (`PUT /api/v1/runner/jobs/{id}/ai_result`), and the end of the task
//! when its pipeline finishes.
//!
//! The AI job token (`repository_tokens.kind = 'ai_job'`, owned by `bigit-bot`) clones the
//! task's repository and, for the kinds that change code, pushes the task's `ai/` branch.
//! It is accepted for the trace, the job state and this result submission, and nowhere
//! else: no API, registry, packages, artifacts, caches or pipeline triggers. The payload
//! carries no CI variables at all.
use super::*;
use crate::ci::process::{self, Final};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request},
    http::{HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
};
use bigit_ci::{FailureReason, PlannedJob};
use bigit_core::ai::{AgentTask, MAX_OUTPUT_BYTES};
use bigit_db::ci::runners as rdb;
use bigit_server::ai_api as api;
use secrecy::ExposeSecret;
use serde_json::{Value, json};

/// Clone depth of the agent's checkout.
const DEPTH: u32 = 50;

pub(super) fn register(router: Router) -> Router {
    let r = api::runner_ai_result(Router::new(), submit)
        .layer(DefaultBodyLimit::max(2 * MAX_OUTPUT_BYTES + 64 * 1024));
    let more = api::runner_ai_usage(Router::new(), usage).layer(DefaultBodyLimit::max(16 * 1024));
    router
        .merge(r)
        .merge(api::runner_ai_attachment(more, attachment))
}

/// Starts a claimed agent job: marks it running, issues its AI job token and builds the
/// payload as the task's requester. `None` when the task cannot run (it fails).
pub(crate) async fn dispatch(
    pool: &PgPool,
    mut tx: bigit_db::PgTransaction,
    runner: &rdb::Runner,
    picked: &rdb::Picked,
) -> Result<Option<Value>> {
    let spec: PlannedJob = serde_json::from_value(picked.spec.clone()).map_err(internal)?;
    let task = db::task_for_job(pool, picked.id).await.map_err(internal)?;
    let timeout = spec.effective_timeout(
        None,
        runner.maximum_timeout_s.and_then(|t| u64::try_from(t).ok()),
    );
    let timeout_s = i32::try_from(timeout).unwrap_or(i32::MAX);
    rdb::start(&mut tx, picked.id, runner.id, timeout_s)
        .await
        .map_err(internal)?;
    db::started(&mut tx, picked.id).await.map_err(internal)?;
    let kind = task.as_ref().and_then(|t| Kind::parse(&t.kind));
    let secret = crate::tokens::issue_secret("bgj_")?;
    let token = secret.expose_secret().to_owned();
    db::issue_token(
        &mut tx,
        picked.id,
        picked.project_id,
        &bigit_crypto::digest(&token),
        &token[..8],
        kind.is_some_and(Kind::writes),
        i64::from(timeout_s) + 900,
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let built = match (&task, kind) {
        (Some(task), Some(kind)) => payload(pool, task, kind, picked, token, timeout).await,
        _ => Err(ERROR),
    };
    match built {
        Ok(p) => Ok(Some(p)),
        Err(status) => {
            tracing::warn!(
                job_id = picked.id,
                status = status.as_u16(),
                "ai task could not be prepared"
            );
            if let Some(task) = &task {
                let msg = if status == DENIED {
                    "The requester can no longer access the project or the target."
                } else {
                    "The task could not be prepared (the target changed or is unavailable)."
                };
                fail(pool, task, msg).await;
            }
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

async fn payload(
    pool: &PgPool,
    task: &db::Task,
    kind: Kind,
    picked: &rdb::Picked,
    token: String,
    timeout: u64,
) -> Result<Value> {
    let settings = Settings::load(pool).await?;
    let built = super::context::build(pool, task, kind).await?;
    let pipeline = db::pipeline_ref(pool, picked.pipeline_id)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    let project = db::project(pool, task.requested_by, task.project_id)
        .await
        .map_err(internal)?
        .ok_or(DENIED)?;
    let refspec = if pipeline.tag {
        format!("+refs/tags/{0}:refs/tags/{0}", pipeline.ref_name)
    } else {
        format!("+refs/heads/{0}:refs/remotes/origin/{0}", pipeline.ref_name)
    };
    let agent = AgentTask {
        task_id: task.id,
        kind,
        backend: Backend::parse(&task.backend).ok_or(ERROR)?,
        prompt: built.prompt,
        context: built.context,
        branch: task.branch.clone(),
        write: kind.writes(),
        max_turns: u32::try_from(if kind == Kind::Chat {
            settings.chat_max_turns
        } else {
            settings.max_turns
        })
        .unwrap_or(40),
        model: task.model.clone(),
        effort: task.effort.clone(),
        attachments: super::chat::files(pool, task).await?,
    };
    Ok(json!({
        "id": picked.id,
        "token": token,
        "pipeline": {"id": picked.pipeline_id, "iid": pipeline.iid},
        "project": {"id": project.id, "full_path": project.full_path},
        "git": {
            "repo_url": crate::ci::runner::repo_url(&crate::ci::server_url(), &token, &project.full_path),
            "ref": pipeline.ref_name,
            "sha": pipeline.sha,
            "before_sha": bigit_core::refs::ZERO,
            "refspecs": [refspec],
            "depth": DEPTH,
            "strategy": "clone",
            "submodule_strategy": "none",
        },
        "executor": "agent",
        "image": null,
        "services": [],
        // One step: the runner's agent executor runs the CLI in its sandbox for it.
        "steps": [{"name": "script", "script": [], "when": "on_success", "timeout": timeout}],
        "variables": [],
        "artifacts": [],
        "cache": [],
        "dependencies": [],
        "timeout": timeout,
        "features": {"trace_sections": false, "masking": false},
        "agent": agent,
    }))
}

/// Fails a task that has not finished (fixed message), revoking its token's Git access.
pub(crate) async fn fail(pool: &PgPool, task: &db::Task, message: &str) {
    fail_with(pool, task, message, None).await;
}

/// [`fail`] with a machine-readable failure code in the audit event.
async fn fail_with(pool: &PgPool, task: &db::Task, message: &str, code: Option<&str>) {
    let run = async {
        let mut tx = pool.begin().await?;
        let changed = db::finish(
            &mut tx,
            task.id,
            &db::Finish {
                status: "failed",
                error: Some(message),
                result: None,
                links: json!([]),
                merge_request_id: None,
                cost_usd: None,
                tokens_in: None,
                tokens_out: None,
                duration_ms: None,
            },
        )
        .await?;
        if let Some(job) = task.ci_job_id {
            db::revoke_git(&mut tx, job).await?;
        }
        if changed {
            db::audit(
                &mut tx,
                task.requested_by,
                None,
                "ai.task_failed",
                "project",
                Some(task.project_id),
                match code {
                    Some(code) => json!({"task_id": task.id, "kind": task.kind,
                        "error": message, "code": code}),
                    None => json!({"task_id": task.id, "kind": task.kind, "error": message}),
                },
            )
            .await?;
        }
        tx.commit().await
    };
    if let Err(e) = run.await {
        tracing::warn!(error = %e, task_id = task.id, "ai task not marked failed");
    }
}

/// The end of an AI pipeline: a task that is still open ends `failed` or `canceled`
/// (a successful task finished when its result was applied). Returns `false` when the
/// pipeline is not an AI pipeline.
pub(crate) async fn pipeline_finished(pool: &PgPool, pipeline: i64) -> bool {
    let task = match db::task_for_pipeline(pool, pipeline).await {
        Ok(Some(t)) => t,
        Ok(None) => return false,
        Err(e) => {
            tracing::warn!(error = %e, "ai pipeline lookup failed");
            return false;
        }
    };
    if !matches!(task.status.as_str(), "queued" | "running") {
        return true;
    }
    let outcome = match task.ci_job_id {
        Some(job) => db::job_outcome(pool, job).await.ok().flatten(),
        None => None,
    };
    match outcome {
        Some(o) if o.status == "canceled" => cancel_task(pool, &task).await,
        Some(o) if o.failure_reason.as_deref() == Some("stuck_or_timeout_failure") => {
            fail(pool, &task, "The task timed out.").await;
        }
        Some(o) if o.status == "success" => {
            fail(pool, &task, "The agent finished without a result.").await;
        }
        // The runner found one of its provider credentials in the agent's work tree or
        // output (docs/AI_AGENTS.md section 4.2) and stopped before pushing or sending.
        Some(o)
            if o.status == "failed"
                && o.exit_code == Some(bigit_core::ai::CREDENTIAL_LEAK_EXIT) =>
        {
            fail_with(
                pool,
                &task,
                "The agent's output contained a credential of the AI runner; nothing was \
pushed or applied.",
                Some(bigit_core::ai::CREDENTIAL_LEAK_CODE),
            )
            .await;
        }
        _ => {
            let limit = limit_message(pool, &task).await;
            let message = limit.as_deref().unwrap_or("The agent job failed.");
            fail(pool, &task, message).await;
        }
    }
    true
}

async fn cancel_task(pool: &PgPool, task: &db::Task) {
    let run = async {
        let mut tx = pool.begin().await?;
        db::finish(
            &mut tx,
            task.id,
            &db::Finish {
                status: "canceled",
                error: None,
                result: None,
                links: json!([]),
                merge_request_id: None,
                cost_usd: None,
                tokens_in: None,
                tokens_out: None,
                duration_ms: None,
            },
        )
        .await?;
        tx.commit().await
    };
    if let Err(e) = run.await {
        tracing::warn!(error = %e, task_id = task.id, "ai task not marked canceled");
    }
}

fn refuse(state: Option<&str>) -> Response {
    let mut r = DENIED.into_response();
    if let Some(v) = state.and_then(|s| HeaderValue::from_str(s).ok()) {
        r.headers_mut().insert("job-status", v);
    }
    r
}

async fn throttle(pool: &PgPool, ip: &str) -> Result<()> {
    let key = bigit_crypto::digest(&format!("ai-result|{ip}"));
    let window = bigit_db::identity::throttle(
        pool,
        &format!("{key:x?}"),
        bigit_db::identity::Limit {
            max: 600,
            window_seconds: 60,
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

/// The running agent job `id` whose live AI job token the request carries.
async fn own_job(pool: &PgPool, parts: &axum::http::request::Parts, id: i64) -> Result<db::Task> {
    throttle(pool, &crate::identity::client_ip(parts).to_string()).await?;
    let token = parts
        .headers
        .get("job-token")
        .and_then(|v| v.to_str().ok())
        .filter(|t| t.starts_with("bgj_") && t.len() == 55)
        .ok_or(DENIED)?;
    let found = db::job_for_token(pool, &bigit_crypto::digest(token))
        .await
        .map_err(internal)?
        .filter(|j| j.job_id == id && j.live)
        .ok_or(DENIED)?;
    db::task_for_job(pool, found.job_id)
        .await
        .map_err(internal)?
        .ok_or(DENIED)
}

/// `PUT /api/v1/runner/jobs/{id}/ai_usage`: the model, context and plan limits of the run.
async fn usage(Path(id): Path<i64>, request: Request) -> Result<Status> {
    let (parts, body) = request.into_parts();
    let pool = parts.extensions.get::<PgPool>().cloned().ok_or(ERROR)?;
    own_job(&pool, &parts, id).await?;
    let bytes = axum::body::to_bytes(body, 16 * 1024)
        .await
        .map_err(|_| Status::PAYLOAD_TOO_LARGE)?;
    let report: bigit_core::ai::RunReport = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
    let report = report.sanitized();
    bigit_db::ai_chat::set_run(
        &pool,
        id,
        report.model.as_deref(),
        report.context_tokens,
        report.context_window,
    )
    .await
    .map_err(internal)?;
    if let Some(l) = report.limits {
        let limits = bigit_db::ai_chat::Limits {
            status: l.status,
            five_hour_used: l.five_hour_used,
            five_hour_resets_at: l.five_hour_resets_at,
            seven_day_used: l.seven_day_used,
            seven_day_resets_at: l.seven_day_resets_at,
            updated_at: 0,
        };
        bigit_db::ai_chat::set_limits(&pool, id, &limits)
            .await
            .map_err(internal)?;
    }
    Ok(Status::NO_CONTENT)
}

/// `GET /api/v1/runner/jobs/{id}/ai_attachments/{file_id}`: a file of the job's chat, for
/// the sandbox. Only files listed in the job's payload are served.
async fn attachment(Path((id, file)): Path<(i64, i64)>, request: Request) -> Result<Response> {
    let (parts, _) = request.into_parts();
    let pool = parts.extensions.get::<PgPool>().cloned().ok_or(ERROR)?;
    let task = own_job(&pool, &parts, id).await?;
    let limit = bigit_core::ai::MAX_CHAT_CONTEXT_FILES as i64;
    let found = bigit_db::ai_chat::files(&pool, task.chat_id.ok_or(HIDDEN)?, task.id, limit)
        .await
        .map_err(internal)?
        .into_iter()
        .find(|f| f.upload_id == file)
        .ok_or(HIDDEN)?;
    crate::uploads::content(task.project_id, &found.secret).await
}

/// The plan's limit is why the CLI failed: say so, with the time it resets.
async fn limit_message(pool: &PgPool, task: &db::Task) -> Option<String> {
    if task.backend != "claude" {
        return None;
    }
    let l = bigit_db::ai_chat::limits(pool).await.ok().flatten()?;
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    if l.status != "rejected" || now - l.updated_at > 600 {
        return None;
    }
    let weekly = l.seven_day_used.is_some_and(|u| u >= 1.0);
    let (name, resets) = if weekly {
        ("weekly", l.seven_day_resets_at)
    } else {
        ("5-hour", l.five_hour_resets_at)
    };
    let at = resets
        .and_then(|t| time::OffsetDateTime::from_unix_timestamp(t).ok())
        .map(|t| {
            format!(
                " It resets on {} at {:02}:{:02} UTC.",
                t.date(),
                t.hour(),
                t.minute()
            )
        })
        .unwrap_or_default();
    Some(format!(
        "The {name} usage limit of the Claude plan is reached.{at}"
    ))
}

/// `PUT /api/v1/runner/jobs/{id}/ai_result`.
async fn submit(Path(id): Path<i64>, headers: HeaderMap, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let Some(pool) = parts.extensions.get::<PgPool>().cloned() else {
        return ERROR.into_response();
    };
    let ip = crate::identity::client_ip(&parts).to_string();
    if let Err(s) = throttle(&pool, &ip).await {
        return s.into_response();
    }
    let Some(token) = headers
        .get("job-token")
        .and_then(|v| v.to_str().ok())
        .filter(|t| t.starts_with("bgj_") && t.len() == 55)
    else {
        return refuse(None);
    };
    let found = match db::job_for_token(&pool, &bigit_crypto::digest(token)).await {
        Ok(Some(f)) => f,
        Ok(None) => return refuse(None),
        Err(e) => return internal(e).into_response(),
    };
    if found.job_id != id {
        return refuse(None);
    }
    if !found.live {
        // A repeated submission after the result was applied (its Git access is already
        // revoked) gets the same answer again while the job is still running.
        if found.active
            && !found.canceling
            && let Ok(Some(task)) = db::task_for_job(&pool, id).await
            && task.status == "succeeded"
        {
            return Json(api::AiResultApplied {
                task_id: task.id,
                status: task.status,
            })
            .into_response();
        }
        let state = if found.canceling {
            "canceled"
        } else {
            found.status.as_str()
        };
        return refuse(Some(state));
    }
    let bytes = match axum::body::to_bytes(body, 2 * MAX_OUTPUT_BYTES + 64 * 1024).await {
        Ok(b) => b,
        Err(_) => return Status::PAYLOAD_TOO_LARGE.into_response(),
    };
    let input: api::AiResult = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return BAD.into_response(),
    };
    let task = match db::task_for_job(&pool, id).await {
        Ok(Some(t)) => t,
        Ok(None) => return refuse(None),
        Err(e) => return internal(e).into_response(),
    };
    match super::apply::apply(&pool, &task, input).await {
        Ok(status) => Json(api::AiResultApplied {
            task_id: task.id,
            status,
        })
        .into_response(),
        Err(s) => s.into_response(),
    }
}

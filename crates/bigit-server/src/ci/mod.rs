//! CI/CD (M4): pipeline creation, processing, the runner protocol and the CI API.
//!
//! * `create`: reads `.bigit-ci.yml` at the commit, plans with `bigit_ci` and persists the
//!   pipeline (push, merge request, web/API, trigger and schedule sources).
//! * `process`: advances jobs with `bigit_ci::process` under the pipeline row lock, plus job
//!   actions (retry, play, cancel) and the work done when a pipeline finishes.
//! * `runner`: the runner protocol (CI_SPEC §5), mounted outside the API body-size and
//!   timeout layers with its own limits.
//! * `api`: pipelines, jobs, traces and artifacts for the UI; `manage`: runners, variables,
//!   settings and lint; `schedules`: schedules, triggers, commit statuses and the badge.
//! * `tasks`: periodic work (creation requests, delayed jobs, timeouts, schedules, expiry).
use crate::namespaces::Authorized;
use axum::http::StatusCode as Status;
use bigit_db::{PgPool, ci as db};
use bigit_server::pipelines as api;

pub(crate) mod api_handlers;
pub(crate) mod create;
pub(crate) mod manage;
pub(crate) mod process;
pub(crate) mod runner;
pub(crate) mod schedules;
pub(crate) mod tasks;
#[cfg(test)]
mod tests;
pub(crate) mod zip;

pub(crate) type Result<T> = std::result::Result<T, Status>;
pub(crate) const BAD: Status = Status::BAD_REQUEST;
pub(crate) const DENIED: Status = Status::FORBIDDEN;
pub(crate) const HIDDEN: Status = Status::NOT_FOUND;
pub(crate) const CONFLICT: Status = Status::CONFLICT;
pub(crate) const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

pub(crate) fn internal<E: std::fmt::Display>(e: E) -> Status {
    tracing::error!(error = %e, "ci request failed");
    ERROR
}

pub(crate) const REPORTER: i16 = 20;
pub(crate) const DEVELOPER: i16 = 30;
pub(crate) const MAINTAINER: i16 = 40;
pub(crate) const OWNER: i16 = 50;

/// The API routes (inside the usual API layers).
pub fn register(app: axum::Router) -> axum::Router {
    let app = api_handlers::register(app);
    let app = manage::register(app);
    schedules::register(app)
}

/// A project the viewer may use for CI with at least `minimum` (Reporter, or any signed-in
/// user of an internal project, for reads). Projects with CI disabled are hidden.
pub(crate) struct Ctx {
    pub(crate) project: db::ProjectCi,
    pub(crate) level: i16,
}

pub(crate) async fn project(a: &Authorized, id: &str, minimum: i16) -> Result<Ctx> {
    let row = a.repository(id, minimum).await?;
    let project = db::project(&a.pool, row.id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !project.ci_enabled {
        return Err(HIDDEN);
    }
    Ok(Ctx {
        project,
        level: row.level,
    })
}

/// Protected-ref facts: whether `ref_name` is protected, and whether a user with `level`
/// may run pipelines on it (GitLab: push or merge access to a protected branch, create
/// access to a protected tag; unprotected refs need Developer).
pub(crate) struct RefAccess {
    pub(crate) protected: bool,
    pub(crate) allowed: bool,
}

pub(crate) async fn ref_access(
    pool: &PgPool,
    project: i64,
    ref_name: &str,
    tag: bool,
    level: i16,
) -> Result<RefAccess> {
    let kind = if tag { "tag" } else { "branch" };
    let rules = bigit_db::git::rules(pool, project, 0, None)
        .await
        .map_err(internal)?;
    let matching: Vec<_> = rules
        .iter()
        .filter(|r| r.kind == kind && bigit_core::refs::matches(&r.pattern, ref_name))
        .collect();
    let allowed = if matching.is_empty() {
        level >= DEVELOPER
    } else {
        matching.iter().any(|r| {
            (r.push_access_level > 0 && level >= r.push_access_level)
                || (!tag && r.merge_access_level > 0 && level >= r.merge_access_level)
        })
    };
    Ok(RefAccess {
        protected: !matching.is_empty(),
        allowed,
    })
}

/// Parses a page size (default 20, at most 100).
pub(crate) fn per_page(n: Option<i64>) -> Result<i64> {
    let n = n.unwrap_or(20);
    if (1..=100).contains(&n) {
        Ok(n)
    } else {
        Err(BAD)
    }
}

pub(crate) fn user(
    id: Option<i64>,
    username: Option<String>,
    name: Option<String>,
) -> Option<api::CiUser> {
    Some(api::CiUser {
        id: id?,
        username: username?,
        name: name?,
    })
}

pub(crate) fn pipeline_view(p: db::Pipeline, stages: Option<Vec<api::Stage>>) -> api::Pipeline {
    api::Pipeline {
        id: p.id,
        iid: p.iid,
        project_id: p.project_id,
        ref_name: p.ref_name,
        tag: p.tag,
        sha: p.sha,
        before_sha: p.before_sha,
        source: p.source,
        status: p.status,
        warnings: p.warnings,
        protected: p.protected,
        name: p.name,
        yaml_errors: p.yaml_errors,
        user: user(p.user_id, p.username, p.user_name),
        merge_request_iid: p.mr_iid,
        schedule_id: p.schedule_id,
        created_at: p.created_at,
        updated_at: p.updated_at,
        started_at: p.started_at,
        finished_at: p.finished_at,
        duration: p.duration_s,
        stages,
    }
}

pub(crate) fn job_view(j: db::Job) -> api::Job {
    api::Job {
        id: j.id,
        name: j.name,
        stage: j.stage,
        stage_position: j.stage_position,
        status: j.status,
        when: j.when_,
        allow_failure: j.allow_failure,
        retried: j.retried,
        retried_from_id: j.retried_from_id,
        needs: j.needs,
        tag_list: j.tags,
        ref_name: j.ref_name.clone(),
        protected: j.protected,
        runner: j.runner_id.map(|id| api::JobRunner {
            id,
            description: j.runner_description.unwrap_or_default(),
        }),
        user_id: j.user_id,
        failure_reason: j.failure_reason,
        exit_code: j.exit_code,
        coverage: j.coverage,
        created_at: j.created_at,
        queued_at: j.queued_at,
        started_at: j.started_at.clone(),
        finished_at: j.finished_at,
        scheduled_at: j.run_at,
        duration: j.started_at.and(j.duration_s),
        timeout: j.timeout_s,
        pipeline: api::JobPipeline {
            id: j.pipeline_id,
            iid: j.pipeline_iid,
            ref_name: j.ref_name,
            sha: j.sha,
        },
        artifacts_file: j.artifact_size.map(|size| api::ArtifactsFile {
            size,
            expire_at: j.artifact_expire_at,
        }),
        erased: j.erased,
        trace_size: j.trace_size,
    }
}

/// The instance URL used in job payloads and variables.
pub(crate) fn server_url() -> String {
    bigit_mail::origin()
}

/// The registry host for `CI_REGISTRY`.
pub(crate) fn registry_host() -> String {
    std::env::var("BIGIT__REGISTRY_HOST").unwrap_or_else(|_| "bigit-docker.nshub.net".into())
}

//! HTTP handlers of the AI API (`bigit_server::ai_api` is the contract).
//!
//! | Endpoint | Minimum |
//! |---|---|
//! | project settings (read) | Reporter |
//! | project settings (write) | Maintainer |
//! | create, cancel, retry a task | Developer (cancel: also the requester) |
//! | list, read a task and its log | Reporter (and, for issue tasks, may read the issue) |
//! | admin settings and usage | administrator in admin mode |
use super::service::{self, Origin, Request};
use super::*;
use crate::identity::{AdminSudo, Authorized as Identity};
use crate::namespaces::{Authorized, lookup};
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::header,
    response::{IntoResponse, Response},
};
use bigit_db::namespaces::Lookup;
use bigit_server::ai_api as api;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Largest log served by the task log endpoint (its tail).
const LOG_MAX: i64 = 4 * 1024 * 1024;

pub(super) fn register(app: Router) -> Router {
    let app = api::project_ai_settings(app, project_settings);
    let app = api::update_project_ai_settings(app, update_project_settings);
    let app = api::create_ai_task(app, create);
    let app = api::ai_tasks(app, list);
    let app = api::ai_task(app, show);
    let app = api::ai_task_log(app, log);
    let app = api::cancel_ai_task(app, cancel);
    let app = api::retry_ai_task(app, retry);
    let app = api::admin_ai_settings(app, admin_settings);
    let app = api::update_admin_ai_settings(app, update_admin_settings);
    api::admin_ai_usage(app, admin_usage)
}

/// The project and the viewer's level; 404 when the viewer is below Reporter (AI tasks
/// and settings are not shown to guests or non-members).
pub(super) async fn project(a: &Authorized, id: &str) -> Result<db::Project> {
    let (key, path) = match lookup(id)? {
        Lookup::Id(id) => (Some(id), None),
        Lookup::Path(p) => (None, Some(p)),
        Lookup::Namespace(_) => return Err(HIDDEN),
    };
    let found = db::project_key(&a.pool, key, path)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let p = db::project(&a.pool, a.viewer, found)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if p.level < REPORTER {
        return Err(HIDDEN);
    }
    Ok(p)
}

async fn project_view(
    pool: &PgPool,
    settings: &Settings,
    p: &db::Project,
) -> Result<api::ProjectAiSettings> {
    let can_chat = service::permitted(settings, p, Kind::Chat).is_ok()
        && super::chat::may_push(pool, p, &p.default_branch).await?;
    let effective = p
        .ai_backend
        .clone()
        .filter(|b| settings.backends.contains(b))
        .unwrap_or_else(|| settings.default_backend.clone());
    Ok(api::ProjectAiSettings {
        enabled: p.ai_enabled,
        available: settings.active() && p.ai_enabled,
        backend: p.ai_backend.clone(),
        effective_backend: effective,
        backends: settings.backends.clone(),
        auto_review: p.ai_auto_review,
        kinds: p.ai_kinds.clone(),
        daily_limit: p.ai_daily_limit,
        user_daily_limit: p.ai_user_daily_limit,
        can_chat,
        site_url: p.ai_site_url.clone(),
        deploy_jobs: p.ai_deploy_jobs.clone(),
        deploy_default: p.ai_deploy_default,
        preview_available: crate::preview::config().is_some(),
    })
}

async fn project_settings(
    a: Authorized,
    Path(id): Path<String>,
) -> Result<Json<api::ProjectAiSettings>> {
    let p = project(&a, &id).await?;
    let settings = Settings::load(&a.pool).await?;
    project_view(&a.pool, &settings, &p).await.map(Json)
}

async fn update_project_settings(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::UpdateProjectAiSettings>,
) -> Result<Json<api::ProjectAiSettings>> {
    let p = project(&a, &id).await?;
    if p.level < MAINTAINER {
        return Err(DENIED);
    }
    if p.archived {
        return Err(CONFLICT);
    }
    let settings = Settings::load(&a.pool).await?;
    let backend = match input.backend.as_deref() {
        None => p.ai_backend.clone(),
        Some("") => None,
        Some(b) if Backend::parse(b).is_some() => Some(b.to_owned()),
        Some(_) => return Err(BAD),
    };
    let kinds = match input.kinds {
        None => p.ai_kinds.clone(),
        Some(list) => {
            let mut out: Vec<String> = Vec::new();
            for k in list {
                let kind = Kind::parse(&k).ok_or(BAD)?;
                if !out.iter().any(|o| o == kind.as_str()) {
                    out.push(kind.as_str().to_owned());
                }
            }
            out
        }
    };
    let limit = |new: Option<i32>, old: Option<i32>| match new {
        None => Ok(old),
        Some(0) => Ok(None),
        Some(n) if (1..=10_000).contains(&n) => Ok(Some(n)),
        Some(_) => Err(BAD),
    };
    let daily_limit = limit(input.daily_limit, p.ai_daily_limit)?;
    let user_daily_limit = limit(input.user_daily_limit, p.ai_user_daily_limit)?;
    let enabled = input.enabled.unwrap_or(p.ai_enabled);
    let auto_review = input.auto_review.unwrap_or(p.ai_auto_review);
    let site_url = match input.site_url.as_deref().map(str::trim) {
        None => p.ai_site_url.clone(),
        Some("") => None,
        Some(url) => Some(crate::preview::checked_site(&a.pool, url).await?),
    };
    let deploy_jobs = match input.deploy_jobs {
        None => p.ai_deploy_jobs.clone(),
        Some(list) => {
            let mut out: Vec<String> = Vec::new();
            for name in list {
                let name = name.trim().to_owned();
                if name.is_empty() || !service::text_ok(&name, 255) || name.contains('\n') {
                    return Err(BAD);
                }
                if !out.contains(&name) {
                    out.push(name);
                }
            }
            if out.len() > bigit_core::ai::MAX_DEPLOY_JOBS {
                return Err(BAD);
            }
            out
        }
    };
    let deploy_default = input.deploy_default.unwrap_or(p.ai_deploy_default);
    let details = json!({"site_url": site_url, "deploy_jobs": deploy_jobs,
        "deploy_default": deploy_default, "enabled": enabled, "backend": backend, "auto_review": auto_review,
        "kinds": kinds, "daily_limit": daily_limit, "user_daily_limit": user_daily_limit});
    db::save_project(
        &a.pool,
        a.viewer,
        None,
        p.id,
        &db::ProjectSettings {
            enabled,
            backend: backend.as_deref(),
            auto_review,
            kinds: &kinds,
            daily_limit,
            user_daily_limit,
            site_url: site_url.as_deref(),
            deploy_jobs: &deploy_jobs,
            deploy_default,
        },
        details,
    )
    .await
    .map_err(internal)?;
    let p = db::project(&a.pool, a.viewer, p.id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    project_view(&a.pool, &settings, &p).await.map(Json)
}

fn links(task: &db::Task) -> Vec<api::AiTaskLink> {
    task.links
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|l| {
                    Some(api::AiTaskLink {
                        kind: l.get("type")?.as_str()?.to_owned(),
                        id: l.get("id").and_then(Value::as_i64),
                        iid: l.get("iid").and_then(Value::as_i64),
                        discussion_id: l.get("discussion_id").and_then(Value::as_i64),
                        name: l.get("name").and_then(Value::as_str).map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn view(task: db::Task, users: &HashMap<i64, api::AiUser>) -> api::AiTask {
    let links = links(&task);
    let merge_request_iid = task.merge_request_id.and_then(|mr| {
        links
            .iter()
            .find(|l| l.kind == "merge_request" && l.id == Some(mr))
            .and_then(|l| l.iid)
    });
    // Issue and merge request targets are shown by iid (like the rest of the API).
    let target_id = match task.target_type.as_str() {
        "issue" | "merge_request" => task.input.get("iid").and_then(Value::as_i64),
        "project" => None,
        _ => Some(task.target_id),
    };
    let requested_by = users
        .get(&task.requested_by)
        .cloned()
        .unwrap_or(api::AiUser {
            id: task.requested_by,
            username: String::new(),
            name: String::new(),
            avatar_path: None,
        });
    api::AiTask {
        id: task.id,
        project_id: task.project_id,
        kind: task.kind,
        backend: task.backend,
        status: task.status,
        trigger: task.trigger,
        target_type: task.target_type,
        target_id,
        requested_by,
        instructions: task.prompt_text,
        error: task.error,
        branch: task.branch,
        job_id: task.ci_job_id,
        merge_request_iid,
        links,
        result: task.result,
        cost_usd: task.cost_usd,
        tokens_in: task.tokens_in,
        tokens_out: task.tokens_out,
        duration_ms: task.duration_ms,
        retried_from_id: task.retried_from_id,
        created_at: task.created_at,
        started_at: task.started_at,
        finished_at: task.finished_at,
    }
}

pub(super) async fn views(pool: &PgPool, tasks: Vec<db::Task>) -> Result<Vec<api::AiTask>> {
    let mut ids: Vec<i64> = tasks.iter().map(|t| t.requested_by).collect();
    ids.sort_unstable();
    ids.dedup();
    let users: HashMap<i64, api::AiUser> = db::users(pool, &ids)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|u| {
            (
                u.id,
                api::AiUser {
                    id: u.id,
                    username: u.username,
                    name: u.name,
                    avatar_path: u.avatar_path,
                },
            )
        })
        .collect();
    Ok(tasks.into_iter().map(|t| view(t, &users)).collect())
}

async fn one(pool: &PgPool, task: db::Task) -> Result<api::AiTask> {
    views(pool, vec![task]).await?.pop().ok_or(ERROR)
}

/// A task of the project the viewer may see.
async fn readable(a: &Authorized, p: &db::Project, id: i64) -> Result<db::Task> {
    let task = db::task(&a.pool, p.id, id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !db::visible(&a.pool, a.viewer, task.id)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    Ok(task)
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateAiTask>,
) -> Result<Response> {
    let p = project(&a, &id).await?;
    let r = Request {
        kind: Some(Kind::parse(&input.kind).ok_or(BAD)?),
        target_type: input.target_type,
        target_id: input.target_id,
        backend: input.backend,
        instructions: input.instructions,
        apply: input.apply.unwrap_or(false),
        source_branch: input.source_branch,
        target_branch: input.target_branch,
        from_ref: input.from_ref,
        to_ref: input.to_ref,
        content: input.content,
        from: input.from,
        vulnerability_id: input.vulnerability_id,
        ..Default::default()
    };
    let origin = Origin {
        trigger: "api",
        note: None,
        retried_from: None,
    };
    let task = service::create(&a.pool, a.viewer, p.id, &r, origin).await?;
    let task = db::task(&a.pool, p.id, task)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    Ok((Status::CREATED, Json(one(&a.pool, task).await?)).into_response())
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    status: Option<String>,
    kind: Option<String>,
    target_type: Option<String>,
    target_id: Option<i64>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

async fn list(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<ListQuery>,
    uri: axum::extract::OriginalUri,
) -> Result<Response> {
    let p = project(&a, &id).await?;
    if q.status.as_deref().is_some_and(|s| {
        !matches!(
            s,
            "queued" | "running" | "succeeded" | "failed" | "canceled"
        )
    }) || q.kind.as_deref().is_some_and(|k| Kind::parse(k).is_none())
        || q.per_page.is_some_and(|n| !(1..=100).contains(&n))
        || q.cursor.is_some_and(|c| c <= 0)
    {
        return Err(BAD);
    }
    // Targets are named like the API names them: issues and merge requests by iid.
    let target = match (q.target_type.as_deref(), q.target_id) {
        (None, None) => None,
        (Some(t @ ("issue" | "merge_request")), Some(iid)) => {
            let id = if t == "issue" {
                db::issue(&a.pool, a.viewer, p.id, iid)
                    .await
                    .map_err(internal)?
                    .map(|i| i.id)
            } else {
                bigit_db::merge_requests::get(&a.pool, p.id, iid)
                    .await
                    .map_err(internal)?
                    .map(|m| m.id)
            };
            match id {
                Some(id) => Some((t, id)),
                None => return Ok(Json(Vec::<api::AiTask>::new()).into_response()),
            }
        }
        (Some(t @ ("ci_job" | "image_scan")), Some(id)) => Some((t, id)),
        (Some("project"), None) => Some(("project", p.id)),
        _ => return Err(BAD),
    };
    let size = q.per_page.unwrap_or(20);
    let mut tasks = db::tasks(
        &a.pool,
        a.viewer,
        p.id,
        q.cursor,
        size + 1,
        db::TaskFilter {
            status: q.status.as_deref(),
            target,
            kind: q.kind.as_deref(),
        },
    )
    .await
    .map_err(internal)?;
    let mut headers = axum::http::HeaderMap::new();
    if tasks.len() as i64 > size {
        tasks.truncate(size as usize);
        if let Some(last) = tasks.last() {
            let cursor = last.id;
            headers.insert("x-next-cursor", cursor.into());
            // Keep the caller's filters; only the cursor changes.
            let mut query: Vec<String> = uri
                .0
                .query()
                .unwrap_or("")
                .split('&')
                .filter(|p| !p.is_empty() && !p.starts_with("cursor="))
                .map(str::to_owned)
                .collect();
            query.push(format!("cursor={cursor}"));
            let link = format!("<{}?{}>; rel=\"next\"", uri.0.path(), query.join("&"));
            headers.insert(
                axum::http::header::LINK,
                axum::http::HeaderValue::from_str(&link).map_err(internal)?,
            );
        }
    }
    Ok((headers, Json(views(&a.pool, tasks).await?)).into_response())
}

async fn show(a: Authorized, Path((id, task)): Path<(String, i64)>) -> Result<Json<api::AiTask>> {
    let p = project(&a, &id).await?;
    let task = readable(&a, &p, task).await?;
    Ok(Json(one(&a.pool, task).await?))
}

async fn log(a: Authorized, Path((id, task)): Path<(String, i64)>) -> Result<Response> {
    let p = project(&a, &id).await?;
    let task = readable(&a, &p, task).await?;
    let bytes = match task.ci_job_id {
        Some(job) => {
            let size = db::trace_size(&a.pool, job).await.map_err(internal)?;
            let start = (size - LOG_MAX).max(0);
            bigit_db::ci::files::trace(&a.pool, job, start, LOG_MAX)
                .await
                .map_err(internal)?
        }
        None => Vec::new(),
    };
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

async fn cancel(a: Authorized, Path((id, task)): Path<(String, i64)>) -> Result<Json<api::AiTask>> {
    let p = project(&a, &id).await?;
    let task = readable(&a, &p, task).await?;
    if p.level < DEVELOPER && task.requested_by != a.viewer {
        return Err(DENIED);
    }
    if !matches!(task.status.as_str(), "queued" | "running") {
        return Err(CONFLICT);
    }
    if let Some(pipeline) = task.pipeline_id {
        // A pipeline that already finished has nothing to cancel.
        match crate::ci::process::act(
            &a.pool,
            pipeline,
            a.viewer,
            crate::ci::process::Action::CancelPipeline,
        )
        .await
        {
            Ok(_) | Err(CONFLICT) => {}
            Err(e) => return Err(e),
        }
    }
    let mut tx = a.pool.begin().await.map_err(internal)?;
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
    .await
    .map_err(internal)?;
    if let Some(job) = task.ci_job_id {
        db::revoke_git(&mut tx, job).await.map_err(internal)?;
    }
    db::audit(
        &mut tx,
        a.viewer,
        None,
        "ai.task_cancel",
        "project",
        Some(p.id),
        json!({"task_id": task.id}),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let task = db::task(&a.pool, p.id, task.id)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    Ok(Json(one(&a.pool, task).await?))
}

async fn retry(a: Authorized, Path((id, task)): Path<(String, i64)>) -> Result<Response> {
    let p = project(&a, &id).await?;
    let task = readable(&a, &p, task).await?;
    if p.level < DEVELOPER {
        return Err(DENIED);
    }
    if matches!(task.status.as_str(), "queued" | "running") {
        return Err(CONFLICT);
    }
    let new = service::retry(&a.pool, a.viewer, &task).await?;
    let new = db::task(&a.pool, p.id, new)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    Ok((Status::CREATED, Json(one(&a.pool, new).await?)).into_response())
}

fn admin_view(s: Settings) -> api::AiSettings {
    api::AiSettings {
        enabled: s.enabled,
        paused: s.paused,
        default_backend: s.default_backend,
        backends: s.backends,
        runner_tag: s.runner_tag,
        project_daily_limit: s.project_daily_limit,
        user_daily_limit: s.user_daily_limit,
        instance_daily_limit: s.instance_daily_limit,
        project_concurrency: s.project_concurrency,
        timeout_minutes: s.timeout_minutes,
        max_turns: s.max_turns,
        chat_max_turns: s.chat_max_turns,
    }
}

async fn admin_settings(a: Identity<AdminSudo>) -> Result<Json<api::AiSettings>> {
    a.principal()?;
    Ok(Json(admin_view(Settings::load(&a.pool).await?)))
}

async fn update_admin_settings(
    a: Identity<AdminSudo>,
    Json(input): Json<api::AiSettings>,
) -> Result<Json<api::AiSettings>> {
    let actor = a.principal()?.user_id;
    let mut backends: Vec<String> = Vec::new();
    for b in input.backends {
        if !backends.contains(&b) {
            backends.push(b);
        }
    }
    let settings = Settings {
        enabled: input.enabled,
        paused: input.paused,
        default_backend: input.default_backend,
        backends,
        runner_tag: input.runner_tag.filter(|t| !t.is_empty()),
        project_daily_limit: input.project_daily_limit,
        user_daily_limit: input.user_daily_limit,
        instance_daily_limit: input.instance_daily_limit,
        project_concurrency: input.project_concurrency,
        timeout_minutes: input.timeout_minutes,
        max_turns: input.max_turns,
        chat_max_turns: input.chat_max_turns,
    };
    if !settings.valid() {
        return Err(BAD);
    }
    let value = serde_json::to_value(&settings).map_err(internal)?;
    db::save_instance_settings(&a.pool, actor, Some(a.ip()), value)
        .await
        .map_err(internal)?;
    Ok(Json(admin_view(settings)))
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct UsageQuery {
    days: Option<i32>,
}

async fn admin_usage(
    a: Identity<AdminSudo>,
    Query(q): Query<UsageQuery>,
) -> Result<Json<api::AiUsage>> {
    a.principal()?;
    let days = q.days.unwrap_or(30);
    if !(1..=90).contains(&days) {
        return Err(BAD);
    }
    let rows = db::usage(&a.pool, days)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|u| api::AiUsageRow {
            day: u.day,
            project_id: u.project_id,
            project_path: u.project_path,
            user_id: u.user_id,
            username: u.username,
            kind: u.kind,
            tasks: u.tasks,
            succeeded: u.succeeded,
            failed: u.failed,
            cost_usd: u.cost_usd,
            tokens_in: u.tokens_in,
            tokens_out: u.tokens_out,
        })
        .collect();
    let runners = db::agent_runners(&a.pool)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|r| api::AiRunner {
            id: r.id,
            description: r.description,
            tags: r.tags,
            paused: r.paused,
            online: r.online,
            contacted_at: r.contacted_at,
        })
        .collect();
    Ok(Json(api::AiUsage { rows, runners }))
}

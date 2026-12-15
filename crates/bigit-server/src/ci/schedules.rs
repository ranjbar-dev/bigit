//! Pipeline schedules, trigger tokens, commit statuses and the pipeline badge.
//!
//! Roles (GitLab): schedules are read with Reporter, created and played with Developer
//! (plus access to the protected ref), edited by their owner or a Maintainer; trigger
//! tokens need Maintainer; commit statuses are read with Reporter and written with
//! Developer. A schedule fires once per slot, as its owner; if the owner lost access it is
//! deactivated with the reason recorded.
use super::*;
use crate::namespaces::Bucket;
use axum::{
    Json,
    extract::{Path, Query},
    http::{HeaderMap, HeaderValue, header},
    response::{IntoResponse, Response},
};
use bigit_ci::{Variable, predefined::PipelineSource};
use bigit_crypto::digest;
use bigit_db::ci::settings as sdb;
use secrecy::ExposeSecret;
use serde::Deserialize;

pub(crate) fn register(mut app: axum::Router) -> axum::Router {
    app = api::pipeline_schedules(app, list);
    app = api::create_pipeline_schedule(app, create);
    app = api::pipeline_schedule(app, get);
    app = api::update_pipeline_schedule(app, update);
    app = api::delete_pipeline_schedule(app, remove);
    app = api::take_pipeline_schedule_ownership(app, take_ownership);
    app = api::play_pipeline_schedule(app, play);
    app = api::create_schedule_variable(app, create_variable);
    app = api::delete_schedule_variable(app, delete_variable);
    app = api::triggers(app, triggers);
    app = api::create_trigger(app, create_trigger);
    app = api::delete_trigger(app, delete_trigger);
    app = api::trigger_pipeline(app, trigger_pipeline);
    app = api::commit_statuses(app, statuses);
    app = api::create_commit_status(app, create_status);
    api::pipeline_badge(app, badge)
}

/// The next run of a five-field cron expression in `timezone` after `after` (Unix
/// seconds). `None` when the expression or time zone is invalid.
pub(crate) fn next_run(cron: &str, timezone: &str, after: i64) -> Option<i64> {
    if cron.split_whitespace().count() != 5 {
        return None;
    }
    let cron: croner::Cron = cron.parse().ok()?;
    let tz = jiff::tz::TimeZone::get(timezone).ok()?;
    let now = jiff::Timestamp::from_second(after)
        .ok()?
        .to_zoned_datetime(tz);
    let next = cron.find_next_occurrence(&now, false).ok()?;
    Some(next.timestamp().as_second())
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

async fn schedule_view(pool: &PgPool, s: sdb::Schedule) -> Result<api::PipelineSchedule> {
    let variables = sdb::schedule_variables(pool, s.id)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|v| api::ScheduleVariable {
            key: v.key,
            variable_type: v.var_type,
        })
        .collect();
    Ok(api::PipelineSchedule {
        id: s.id,
        description: s.description,
        ref_name: s.ref_name,
        cron: s.cron,
        cron_timezone: s.cron_timezone,
        active: s.active,
        next_run_at: s.next_run_at,
        owner: s
            .owner_id
            .zip(s.owner_username)
            .map(|(id, username)| api::CiUser {
                id,
                name: s.owner_name.unwrap_or_else(|| username.clone()),
                username,
                avatar_path: s.owner_avatar_path,
            }),
        last_pipeline_id: s.last_pipeline_id,
        last_pipeline_status: s.last_pipeline_status,
        deactivated_reason: s.deactivated_reason,
        created_at: s.created_at,
        updated_at: s.updated_at,
        variables,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct After {
    after: Option<i64>,
}

async fn list(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<After>,
) -> Result<Json<Vec<api::PipelineSchedule>>> {
    let ctx = project(&a, &id, REPORTER).await?;
    let rows = sdb::schedules(&a.pool, ctx.project.id, q.after.unwrap_or(0), 100)
        .await
        .map_err(internal)?;
    let mut out = Vec::with_capacity(rows.len());
    for s in rows {
        out.push(schedule_view(&a.pool, s).await?);
    }
    Ok(Json(out))
}

async fn load(a: &Authorized, ctx: &Ctx, sid: i64) -> Result<sdb::Schedule> {
    sdb::schedule(&a.pool, ctx.project.id, sid)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)
}

async fn get(
    a: Authorized,
    Path((id, sid)): Path<(String, i64)>,
) -> Result<Json<api::PipelineSchedule>> {
    let ctx = project(&a, &id, REPORTER).await?;
    let s = load(&a, &ctx, sid).await?;
    schedule_view(&a.pool, s).await.map(Json)
}

struct Checked {
    description: String,
    ref_name: String,
    cron: String,
    timezone: String,
    active: bool,
    next: i64,
}

async fn check(
    a: &Authorized,
    ctx: &Ctx,
    input: api::PipelineScheduleInput,
    current: Option<&sdb::Schedule>,
) -> Result<Checked> {
    let description = input
        .description
        .or(current.map(|c| c.description.clone()))
        .ok_or(BAD)?;
    let ref_name = input
        .ref_name
        .or(current.map(|c| c.ref_name.clone()))
        .ok_or(BAD)?;
    let cron = input.cron.or(current.map(|c| c.cron.clone())).ok_or(BAD)?;
    let timezone = input
        .cron_timezone
        .or(current.map(|c| c.cron_timezone.clone()))
        .unwrap_or_else(|| "UTC".into());
    if description.trim().is_empty()
        || description.chars().count() > 255
        || description.chars().any(char::is_control)
    {
        return Err(BAD);
    }
    let (_, tag) = super::api_handlers::resolve_ref(ctx.project.id, &ref_name).await?;
    if !ref_access(&a.pool, ctx.project.id, &ref_name, tag, ctx.level)
        .await?
        .allowed
    {
        return Err(DENIED);
    }
    let next = next_run(&cron, &timezone, now()).ok_or(BAD)?;
    Ok(Checked {
        description,
        ref_name,
        cron,
        timezone,
        active: input.active.or(current.map(|c| c.active)).unwrap_or(true),
        next,
    })
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::PipelineScheduleInput>,
) -> Result<Response> {
    let ctx = project(&a, &id, DEVELOPER).await?;
    let c = check(&a, &ctx, input, None).await?;
    let sid = sdb::create_schedule(
        &a.pool,
        ctx.project.id,
        a.viewer,
        &sdb::ScheduleInput {
            description: &c.description,
            ref_name: &c.ref_name,
            cron: &c.cron,
            cron_timezone: &c.timezone,
            active: c.active,
            next_run_at: Some(c.next),
        },
    )
    .await
    .map_err(internal)?;
    let s = load(&a, &ctx, sid).await?;
    Ok((Status::CREATED, Json(schedule_view(&a.pool, s).await?)).into_response())
}

/// The schedule, if the viewer owns it or is a Maintainer.
async fn editable(a: &Authorized, id: &str, sid: i64) -> Result<(Ctx, sdb::Schedule)> {
    let ctx = project(a, id, DEVELOPER).await?;
    let s = load(a, &ctx, sid).await?;
    if s.owner_id != Some(a.viewer) && ctx.level < MAINTAINER {
        return Err(DENIED);
    }
    Ok((ctx, s))
}

async fn update(
    a: Authorized,
    Path((id, sid)): Path<(String, i64)>,
    Json(input): Json<api::PipelineScheduleInput>,
) -> Result<Json<api::PipelineSchedule>> {
    let (ctx, s) = editable(&a, &id, sid).await?;
    let c = check(&a, &ctx, input, Some(&s)).await?;
    sdb::update_schedule(
        &a.pool,
        ctx.project.id,
        sid,
        a.viewer,
        &sdb::ScheduleInput {
            description: &c.description,
            ref_name: &c.ref_name,
            cron: &c.cron,
            cron_timezone: &c.timezone,
            active: c.active,
            next_run_at: Some(c.next),
        },
    )
    .await
    .map_err(internal)?;
    let s = load(&a, &ctx, sid).await?;
    schedule_view(&a.pool, s).await.map(Json)
}

async fn remove(a: Authorized, Path((id, sid)): Path<(String, i64)>) -> Result<Status> {
    let (ctx, _) = editable(&a, &id, sid).await?;
    sdb::delete_schedule(&a.pool, ctx.project.id, sid, a.viewer)
        .await
        .map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

async fn take_ownership(
    a: Authorized,
    Path((id, sid)): Path<(String, i64)>,
) -> Result<Json<api::PipelineSchedule>> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    load(&a, &ctx, sid).await?;
    sdb::take_ownership(&a.pool, ctx.project.id, sid, a.viewer)
        .await
        .map_err(internal)?;
    let s = load(&a, &ctx, sid).await?;
    schedule_view(&a.pool, s).await.map(Json)
}

async fn schedule_variables(pool: &PgPool, schedule: i64) -> Result<Vec<Variable>> {
    let key = crate::identity::master().await?;
    sdb::schedule_variables(pool, schedule)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|v| {
            let plain = key
                .open_column("ci_schedule_variables", "value_enc", v.id, &v.value_enc)
                .map_err(|_| ERROR)?;
            let mut var = Variable::new(v.key, String::from_utf8(plain).map_err(|_| ERROR)?);
            var.file = v.var_type == "file";
            Ok(var)
        })
        .collect()
}

async fn play(a: Authorized, Path((id, sid)): Path<(String, i64)>) -> Result<Response> {
    let ctx = project(&a, &id, DEVELOPER).await?;
    let s = load(&a, &ctx, sid).await?;
    a.limit(Bucket::MergeRequest).await?;
    let vars = schedule_variables(&a.pool, sid).await?;
    let p = super::api_handlers::run_pipeline(
        &a.pool,
        &ctx,
        a.viewer,
        &s.ref_name,
        PipelineSource::Schedule,
        vars,
        Some(sid),
    )
    .await?;
    sdb::schedule_fired(&a.pool, sid, p.id)
        .await
        .map_err(internal)?;
    Ok((Status::CREATED, Json(p)).into_response())
}

async fn create_variable(
    a: Authorized,
    Path((id, sid)): Path<(String, i64)>,
    Json(v): Json<api::PipelineVariableInput>,
) -> Result<Response> {
    let (ctx, _) = editable(&a, &id, sid).await?;
    let checked = super::api_handlers::run_variables(std::slice::from_ref(&v))?;
    let var_type = if checked[0].file { "file" } else { "env_var" };
    let key = crate::identity::master().await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let row = sdb::upsert_schedule_variable(&mut tx, sid, &v.key, var_type)
        .await
        .map_err(internal)?;
    let sealed = key
        .seal_column(
            "ci_schedule_variables",
            "value_enc",
            row,
            v.value.as_bytes(),
        )
        .map_err(|_| ERROR)?;
    sdb::set_schedule_value(&mut tx, row, &sealed)
        .await
        .map_err(internal)?;
    db::audit(
        &mut tx,
        a.viewer,
        "pipeline_schedule.variable_set",
        "project",
        ctx.project.id,
        serde_json::json!({"schedule_id": sid, "key": v.key}),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((
        Status::CREATED,
        Json(api::ScheduleVariable {
            key: v.key,
            variable_type: var_type.into(),
        }),
    )
        .into_response())
}

async fn delete_variable(
    a: Authorized,
    Path((id, sid, key)): Path<(String, i64, String)>,
) -> Result<Status> {
    editable(&a, &id, sid).await?;
    if sdb::delete_schedule_variable(&a.pool, sid, &key)
        .await
        .map_err(internal)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(HIDDEN)
    }
}

/// Fires one due schedule, if any. Returns whether one was handled.
pub(crate) async fn fire_due(pool: &PgPool) -> Result<bool> {
    let mut tx = pool.begin().await.map_err(internal)?;
    let Some(s) = sdb::lock_due_schedule(&mut tx).await.map_err(internal)? else {
        return Ok(false);
    };
    sdb::advance_schedule(&mut tx, s.id, next_run(&s.cron, &s.cron_timezone, now()))
        .await
        .map_err(internal)?;
    let owner = s.owner_id.unwrap_or(0);
    let level =
        bigit_db::namespaces::project(pool, owner, bigit_db::namespaces::Lookup::Id(s.project_id))
            .await
            .map_err(internal)?
            .map_or(0, |p| p.level);
    let tag = super::api_handlers::resolve_ref(s.project_id, &s.ref_name)
        .await
        .map(|(_, t)| t);
    let reason = match &tag {
        Err(_) => Some("The ref no longer exists"),
        Ok(_) if owner == 0 || level < DEVELOPER => {
            Some("The owner no longer has permission to run pipelines")
        }
        Ok(tag)
            if !ref_access(pool, s.project_id, &s.ref_name, *tag, level)
                .await?
                .allowed =>
        {
            Some("The owner cannot run pipelines on this protected ref")
        }
        Ok(_) => None,
    };
    if let Some(reason) = reason {
        sdb::deactivate_schedule(&mut tx, s.id, reason)
            .await
            .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        return Ok(true);
    }
    tx.commit().await.map_err(internal)?;
    let project = db::project(pool, s.project_id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let ctx = Ctx { project, level };
    let vars = schedule_variables(pool, s.id).await?;
    match super::api_handlers::run_pipeline(
        pool,
        &ctx,
        owner,
        &s.ref_name,
        PipelineSource::Schedule,
        vars,
        Some(s.id),
    )
    .await
    {
        Ok(p) => sdb::schedule_fired(pool, s.id, p.id)
            .await
            .map_err(internal)?,
        Err(status) => tracing::info!(
            schedule = s.id,
            status = status.as_u16(),
            "scheduled pipeline not created"
        ),
    }
    Ok(true)
}

// ---------------------------------------------------------------------------------------
// Trigger tokens.

fn trigger_view(t: sdb::Trigger, token: Option<String>) -> api::TriggerToken {
    api::TriggerToken {
        id: t.id,
        description: t.description,
        token_prefix: t.token_prefix,
        owner: api::CiUser {
            id: t.owner_id,
            name: t.owner_name,
            username: t.owner_username,
            avatar_path: t.owner_avatar_path,
        },
        last_used: t.last_used_at,
        created_at: t.created_at,
        token,
    }
}

async fn triggers(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<After>,
) -> Result<Json<Vec<api::TriggerToken>>> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    let rows = sdb::triggers(&a.pool, ctx.project.id, q.after.unwrap_or(0), 100)
        .await
        .map_err(internal)?;
    Ok(Json(
        rows.into_iter().map(|t| trigger_view(t, None)).collect(),
    ))
}

async fn create_trigger(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateTrigger>,
) -> Result<Response> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    let d = input.description.trim();
    if d.is_empty() || d.chars().count() > 255 || d.chars().any(char::is_control) {
        return Err(BAD);
    }
    let secret = crate::tokens::issue_secret("bgtt_")?;
    let raw = secret.expose_secret();
    let tid = sdb::create_trigger(
        &a.pool,
        ctx.project.id,
        a.viewer,
        d,
        &digest(raw),
        &raw[..8],
    )
    .await
    .map_err(internal)?;
    let t = sdb::triggers(&a.pool, ctx.project.id, tid - 1, 1)
        .await
        .map_err(internal)?
        .into_iter()
        .next()
        .ok_or(ERROR)?;
    Ok((Status::CREATED, Json(trigger_view(t, Some(raw.to_owned())))).into_response())
}

async fn delete_trigger(a: Authorized, Path((id, tid)): Path<(String, i64)>) -> Result<Status> {
    let ctx = project(&a, &id, MAINTAINER).await?;
    if sdb::delete_trigger(&a.pool, ctx.project.id, tid, a.viewer)
        .await
        .map_err(internal)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(HIDDEN)
    }
}

/// `POST /projects/:id/trigger/pipeline`: authenticated by the trigger token alone; the
/// pipeline runs as the token's owner with the owner's current permissions.
async fn trigger_pipeline(
    pool: axum::Extension<PgPool>,
    Path(id): Path<i64>,
    Json(input): Json<api::TriggerPipeline>,
) -> Result<Response> {
    let pool = pool.0;
    let throttle = |bucket: &'static str, max: u32| {
        let pool = pool.clone();
        async move {
            let key = digest(&format!("{bucket}|{id}"));
            let w = bigit_db::identity::throttle(
                &pool,
                &format!("{key:x?}"),
                bigit_db::identity::Limit {
                    max,
                    window_seconds: 60,
                },
            )
            .await
            .map_err(internal)?;
            if w.allowed {
                Ok(())
            } else {
                Err(Status::TOO_MANY_REQUESTS)
            }
        }
    };
    throttle("trigger-project", 60).await?;
    if !input.token.starts_with("bgtt_") || input.token.len() != 56 {
        return Err(HIDDEN);
    }
    let (_, owner) = sdb::use_trigger(&pool, id, &digest(&input.token))
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let level = bigit_db::namespaces::project(&pool, owner, bigit_db::namespaces::Lookup::Id(id))
        .await
        .map_err(internal)?
        .map_or(0, |p| p.level);
    if level < DEVELOPER {
        return Err(DENIED);
    }
    let project = db::project(&pool, id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !project.ci_enabled || project.archived {
        return Err(HIDDEN);
    }
    let vars: Vec<api::PipelineVariableInput> = input
        .variables
        .into_iter()
        .map(|(key, value)| api::PipelineVariableInput {
            key,
            value,
            variable_type: None,
        })
        .collect();
    let vars = super::api_handlers::run_variables(&vars)?;
    let ctx = Ctx { project, level };
    let p = super::api_handlers::run_pipeline(
        &pool,
        &ctx,
        owner,
        &input.ref_name,
        PipelineSource::Trigger,
        vars,
        None,
    )
    .await?;
    Ok((Status::CREATED, Json(p)).into_response())
}

// ---------------------------------------------------------------------------------------
// Commit statuses.

fn status_view(s: sdb::CommitStatus) -> api::CommitStatus {
    api::CommitStatus {
        id: s.id,
        sha: s.sha,
        ref_name: (!s.ref_name.is_empty()).then_some(s.ref_name),
        name: s.name,
        status: s.status,
        description: s.description,
        target_url: s.target_url,
        pipeline_id: s.pipeline_id,
        author: s.author_username,
        created_at: s.created_at,
        updated_at: s.updated_at,
    }
}

async fn statuses(
    a: Authorized,
    Path((id, sha)): Path<(String, String)>,
    Query(q): Query<After>,
) -> Result<Json<Vec<api::CommitStatus>>> {
    let ctx = project(&a, &id, REPORTER).await?;
    if !bigit_core::refs::oid(&sha) {
        return Err(HIDDEN);
    }
    let rows = sdb::statuses(&a.pool, ctx.project.id, &sha, q.after.unwrap_or(0), 100)
        .await
        .map_err(internal)?;
    Ok(Json(rows.into_iter().map(status_view).collect()))
}

fn valid_url(url: &str) -> bool {
    url.len() <= 2048
        && (url.starts_with("https://") || url.starts_with("http://"))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

async fn create_status(
    a: Authorized,
    Path((id, sha)): Path<(String, String)>,
    Json(input): Json<api::CreateCommitStatus>,
) -> Result<Response> {
    let ctx = project(&a, &id, DEVELOPER).await?;
    if !bigit_core::refs::oid(&sha) {
        return Err(HIDDEN);
    }
    if !matches!(
        input.state.as_str(),
        "pending" | "running" | "success" | "failed" | "canceled" | "skipped"
    ) {
        return Err(BAD);
    }
    let name = input.name.unwrap_or_else(|| "default".into());
    if name.is_empty()
        || name.chars().count() > 255
        || name.chars().any(char::is_control)
        || name == "bigit-ci"
    {
        return Err(BAD);
    }
    if input
        .description
        .as_deref()
        .is_some_and(|d| d.chars().count() > 255)
        || input.target_url.as_deref().is_some_and(|u| !valid_url(u))
        || input
            .ref_name
            .as_deref()
            .is_some_and(|r| !bigit_core::refs::valid(r, false))
    {
        return Err(BAD);
    }
    // The commit must exist on a branch or tag of the project.
    super::api_handlers::resolve_ref(ctx.project.id, &sha)
        .await
        .map_err(|_| HIDDEN)?;
    let sid = sdb::upsert_status(
        &a.pool,
        ctx.project.id,
        &sdb::NewStatus {
            sha: &sha,
            ref_name: input.ref_name.as_deref().unwrap_or(""),
            name: &name,
            status: &input.state,
            description: input.description.as_deref(),
            target_url: input.target_url.as_deref(),
            pipeline_id: None,
            user_id: Some(a.viewer),
        },
    )
    .await
    .map_err(internal)?;
    let row = sdb::statuses(&a.pool, ctx.project.id, &sha, sid - 1, 1)
        .await
        .map_err(internal)?
        .into_iter()
        .next()
        .ok_or(ERROR)?;
    Ok((Status::CREATED, Json(status_view(row))).into_response())
}

// ---------------------------------------------------------------------------------------
// Badge.

pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn badge_svg(label: &str, status: &str) -> String {
    let color = match status {
        "success" => "#4c1",
        "failed" => "#e05d44",
        "running" | "pending" => "#dfb317",
        "canceled" | "skipped" => "#9f9f9f",
        _ => "#9f9f9f",
    };
    let (l, s) = (escape(label), escape(status));
    let lw = 7 * label.chars().count() as u32 + 10;
    let sw = 7 * status.chars().count() as u32 + 10;
    let w = lw + sw;
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="20" role="img" aria-label="{l}: {s}"><title>{l}: {s}</title><rect width="{lw}" height="20" fill="#555"/><rect x="{lw}" width="{sw}" height="20" fill="{color}"/><g fill="#fff" text-anchor="middle" font-family="Verdana,DejaVu Sans,sans-serif" font-size="11"><text x="{}" y="14">{l}</text><text x="{}" y="14">{s}</text></g></svg>"##,
        lw / 2,
        lw + sw / 2
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BadgeQuery {
    #[serde(rename = "ref")]
    ref_name: Option<String>,
}

async fn badge(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<BadgeQuery>,
) -> Result<Response> {
    let ctx = project(&a, &id, REPORTER).await?;
    let ref_name = q.ref_name.unwrap_or(ctx.project.default_branch.clone());
    if !bigit_core::refs::valid(&ref_name, false) {
        return Err(BAD);
    }
    let status = db::latest_for_ref(&a.pool, ctx.project.id, &ref_name)
        .await
        .map_err(internal)?
        .map_or_else(|| "unknown".to_owned(), |(_, s)| s);
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/svg+xml"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=30"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
    );
    Ok((headers, badge_svg("pipeline", &status)).into_response())
}

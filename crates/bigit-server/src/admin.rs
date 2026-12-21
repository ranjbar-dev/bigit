use crate::identity::{AdminSudo, Authorized};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bigit_db::{admin as db, admin_users as users_db};
use bigit_server::contract::{
    self as api, AdminDeleteUser, AdminDeletionBlocker, AdminHealth, AdminMembership,
    AdminUpdateUser, AdminUser, AdminUserDetail, AuditChainHealth, AuditEvent, Settings,
};
use bigit_server::pipelines as ci;
use secrecy::ExposeSecret;
use serde::Deserialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

type Result<T> = std::result::Result<T, Status>;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
const BAD: Status = Status::BAD_REQUEST;
/// Administrator writes on accounts: per administrator and address, per hour.
const USER_WRITES: bigit_db::identity::Limit = bigit_db::identity::Limit {
    max: 300,
    window_seconds: 3600,
};
/// Memberships listed on the admin user page.
const MEMBERSHIPS: i64 = 100;
type Admin = Authorized<AdminSudo>;
pub fn register(app: Router) -> Router {
    let app = ci::admin_ci_pipelines(app, ci_pipelines);
    let app = ci::admin_ci_jobs(app, ci_jobs);
    let app = api::admin_users(app, users);
    let app = api::admin_user(app, user);
    let app = api::update_admin_user(app, update);
    let app = api::delete_admin_user(app, remove);
    let app = api::resend_invite(app, resend);
    let app = api::block_user(app, block);
    let app = api::unblock_user(app, unblock);
    let app = api::reset_2fa(app, reset);
    let app = api::settings(app, settings);
    let app = api::save_settings(app, save);
    let app = api::audit_events(app, events);
    api::admin_health(app, health)
}
#[derive(Deserialize)]
struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
}
impl Page {
    fn size(&self) -> Result<i64> {
        let n = self.per_page.unwrap_or(20);
        if !(1..=100).contains(&n) || self.cursor.is_some_and(|v| v < 1) {
            return Err(BAD);
        }
        Ok(n)
    }
}
fn paged(mut response: Response, uri: OriginalUri, cursor: Option<i64>) -> Result<Response> {
    if let Some(id) = cursor {
        let mut params: Vec<_> = uri
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|v| !v.is_empty() && !v.starts_with("cursor="))
            .collect();
        let next = format!("cursor={id}");
        params.push(&next);
        let link = format!("<{}?{}>; rel=\"next\"", uri.path(), params.join("&"));
        response
            .headers_mut()
            .insert(header::LINK, HeaderValue::from_str(&link).map_err(|_| BAD)?);
        response
            .headers_mut()
            .insert("x-next-cursor", HeaderValue::from(id));
    }
    Ok(response)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CiQuery {
    cursor: Option<i64>,
    per_page: Option<i64>,
    status: Option<String>,
}

impl CiQuery {
    fn size(&self) -> Result<i64> {
        if self
            .status
            .as_deref()
            .is_some_and(|s| bigit_ci::Status::parse(s).is_none())
        {
            return Err(BAD);
        }
        Page {
            cursor: self.cursor,
            per_page: self.per_page,
        }
        .size()
    }
}

async fn ci_pipelines(auth: Admin, uri: OriginalUri, Query(q): Query<CiQuery>) -> Result<Response> {
    let n = q.size()?;
    let mut rows = bigit_db::ci::admin::pipelines(
        &auth.pool,
        auth.principal()?.user_id,
        q.cursor.unwrap_or(i64::MAX),
        q.status.as_deref(),
        n + 1,
    )
    .await
    .map_err(crate::ci::internal)?;
    let cursor = (rows.len() > n as usize).then(|| rows[n as usize - 1].id);
    rows.truncate(n as usize);
    let out: Vec<_> = rows
        .into_iter()
        .map(|r| ci::AdminCiPipeline {
            id: r.id,
            project_path: r.project_path,
            can_read: r.can_read,
            ref_name: r.ref_name,
            sha: r.sha,
            status: r.status,
            warnings: r.warnings,
            source: r.source,
            created_at: r.created_at,
            duration: r.duration,
        })
        .collect();
    paged(Json(out).into_response(), uri, cursor)
}

async fn ci_jobs(auth: Admin, uri: OriginalUri, Query(q): Query<CiQuery>) -> Result<Response> {
    let n = q.size()?;
    let mut rows = bigit_db::ci::admin::jobs(
        &auth.pool,
        auth.principal()?.user_id,
        q.cursor.unwrap_or(i64::MAX),
        q.status.as_deref(),
        n + 1,
    )
    .await
    .map_err(crate::ci::internal)?;
    let cursor = (rows.len() > n as usize).then(|| rows[n as usize - 1].id);
    rows.truncate(n as usize);
    let out: Vec<_> = rows
        .into_iter()
        .map(|r| ci::AdminCiJob {
            id: r.id,
            pipeline_id: r.pipeline_id,
            project_path: r.project_path,
            can_read: r.can_read,
            ref_name: r.ref_name,
            sha: r.sha,
            status: r.status,
            allow_failure: r.allow_failure,
            name: r.name,
            stage: r.stage,
            runner_id: r.runner_id,
            runner_description: r.runner_description,
            created_at: r.created_at,
            duration: r.duration,
        })
        .collect();
    paged(Json(out).into_response(), uri, cursor)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserQuery {
    search: Option<String>,
    username: Option<String>,
    state: Option<String>,
    admins: Option<bool>,
    two_factor: Option<String>,
    bots: Option<bool>,
    order_by: Option<String>,
    sort: Option<String>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}
async fn users(auth: Admin, uri: OriginalUri, Query(q): Query<UserQuery>) -> Result<Response> {
    let n = Page {
        cursor: q.cursor,
        per_page: q.per_page,
    }
    .size()?;
    let search = q.search.as_deref().map(|s| s.trim().to_lowercase());
    if search
        .as_ref()
        .is_some_and(|s| s.is_empty() || s.chars().count() > 64)
        || q.username
            .as_ref()
            .is_some_and(|u| u.is_empty() || u.len() > 63)
        || q.state
            .as_deref()
            .is_some_and(|s| !matches!(s, "active" | "blocked" | "pending"))
        || q.order_by.as_deref().is_some_and(|o| o != "id")
    {
        return Err(BAD);
    }
    let two_factor = match q.two_factor.as_deref() {
        None => None,
        Some("enabled") => Some(true),
        Some("disabled") => Some(false),
        Some(_) => return Err(BAD),
    };
    let descending = match q.sort.as_deref() {
        None | Some("desc") => true,
        Some("asc") => false,
        Some(_) => return Err(BAD),
    };
    let mut rows = users_db::list(
        &auth.pool,
        &users_db::Filter {
            search: search.as_deref(),
            username: q.username.as_deref(),
            state: q.state.as_deref(),
            admins: q.admins.unwrap_or(false),
            two_factor,
            bots: q.bots.unwrap_or(false),
            cursor: q.cursor,
            descending,
            limit: n + 1,
        },
    )
    .await
    .map_err(|_| ERROR)?;
    let cursor = if rows.len() > n as usize {
        rows.pop();
        rows.last().map(|u| u.id)
    } else {
        None
    };
    let out = rows
        .into_iter()
        .map(|u| AdminUser {
            id: u.id,
            username: u.username,
            email: u.email,
            name: u.name,
            state: u.state,
            is_admin: u.is_admin,
            totp_enabled: u.totp_enabled,
            two_factor_enabled: u.two_factor_enabled,
            is_bot: u.is_bot,
            avatar_path: u.avatar_path,
            created_at: u.created_at,
            last_sign_in_at: u.last_sign_in_at,
        })
        .collect::<Vec<_>>();
    paged(Json(out).into_response(), uri, cursor)
}
async fn detail(pool: &bigit_db::PgPool, id: i64) -> Result<AdminUserDetail> {
    let u = users_db::detail(pool, id)
        .await
        .map_err(|_| ERROR)?
        .ok_or(Status::NOT_FOUND)?;
    let mut memberships = users_db::memberships(pool, id, MEMBERSHIPS + 1)
        .await
        .map_err(|_| ERROR)?;
    let memberships_truncated = memberships.len() > MEMBERSHIPS as usize;
    memberships.truncate(MEMBERSHIPS as usize);
    let deletion_blockers = users_db::blockers(pool, id).await.map_err(|_| ERROR)?;
    Ok(AdminUserDetail {
        id: u.id,
        username: u.username,
        email: u.email,
        name: u.name,
        is_admin: u.is_admin,
        state: u.state,
        is_bot: u.is_bot,
        is_ghost: u.is_ghost,
        avatar_path: u.avatar_path,
        created_at: u.created_at,
        last_sign_in_at: u.last_sign_in_at,
        last_activity_at: u.last_activity_at,
        totp_enabled: u.totp_enabled,
        passkeys: u.passkeys,
        ssh_keys: u.ssh_keys,
        gpg_keys: u.gpg_keys,
        personal_access_tokens: u.personal_access_tokens,
        invitation_expires_at: u.invitation_expires_at,
        memberships: memberships
            .into_iter()
            .map(|m| AdminMembership {
                source_type: m.source_type,
                source_id: m.source_id,
                full_path: m.full_path,
                name: m.name,
                access_level: m.access_level,
                expires_at: m.expires_at,
            })
            .collect(),
        memberships_truncated,
        deletion_blockers: deletion_blockers
            .into_iter()
            .map(|b| AdminDeletionBlocker {
                kind: b.kind,
                id: b.id,
                full_path: b.full_path,
            })
            .collect(),
    })
}
async fn user(auth: Admin, Path(id): Path<i64>) -> Result<Json<AdminUserDetail>> {
    Ok(Json(detail(&auth.pool, id).await?))
}
fn refused(refusal: users_db::Refusal) -> Status {
    match refusal {
        users_db::Refusal::NotFound => Status::NOT_FOUND,
        users_db::Refusal::Confirmation => BAD,
        _ => Status::CONFLICT,
    }
}
async fn write_limit(auth: &Admin) -> Result<i64> {
    let actor = auth.principal()?.user_id;
    auth.limit_with("admin-user-write", &actor.to_string(), USER_WRITES)
        .await?;
    Ok(actor)
}
async fn update(
    auth: Admin,
    Path(id): Path<i64>,
    Json(body): Json<AdminUpdateUser>,
) -> Result<Json<AdminUserDetail>> {
    let name = body.name.as_deref().map(str::trim);
    let email = body.email.as_deref().map(str::trim);
    if (name.is_none() && body.username.is_none() && email.is_none() && body.is_admin.is_none())
        || name.is_some_and(|n| !bigit_mail::valid_name(n))
        || body
            .username
            .as_deref()
            .is_some_and(|u| !bigit_mail::valid_username(u))
        || email.is_some_and(|e| !bigit_mail::valid_email(e))
    {
        return Err(BAD);
    }
    let actor = write_limit(&auth).await?;
    let key = crate::identity::master().await?;
    let outcome = users_db::update(
        &auth.pool,
        actor,
        id,
        &users_db::Changes {
            name,
            username: body.username.as_deref(),
            email,
            is_admin: body.is_admin,
        },
        |job, previous| key.seal_previous_address(job, previous).ok(),
    )
    .await
    .map_err(|e| {
        if e.as_database_error()
            .is_some_and(|d| d.is_unique_violation())
        {
            Status::CONFLICT
        } else {
            ERROR
        }
    })?;
    outcome.map_err(refused)?;
    Ok(Json(detail(&auth.pool, id).await?))
}
async fn remove(
    auth: Admin,
    Path(id): Path<i64>,
    Json(body): Json<AdminDeleteUser>,
) -> Result<Status> {
    if body.confirm.is_empty() || body.confirm.len() > 63 {
        return Err(BAD);
    }
    let actor = write_limit(&auth).await?;
    users_db::delete(&auth.pool, actor, id, &body.confirm)
        .await
        .map_err(|_| ERROR)?
        .map_err(refused)?;
    Ok(Status::NO_CONTENT)
}
async fn resend(auth: Admin, Path(id): Path<i64>) -> Result<Status> {
    let actor = write_limit(&auth).await?;
    let nonce = bigit_crypto::token().map_err(|_| ERROR)?;
    let token = crate::identity::master()
        .await?
        .invite_token(nonce.expose_secret())
        .map_err(|_| ERROR)?;
    if users_db::resend_invite(
        &auth.pool,
        actor,
        id,
        &bigit_crypto::digest(token.expose_secret()),
        nonce.expose_secret(),
    )
    .await
    .map_err(|_| ERROR)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(Status::NOT_FOUND)
    }
}
async fn change(auth: Admin, id: i64, op: db::Change) -> Result<Status> {
    let actor = write_limit(&auth).await?;
    if actor == id {
        return Err(BAD);
    }
    db::change(&auth.pool, actor, id, op)
        .await
        .map_err(|_| ERROR)?
        .map_err(refused)?;
    Ok(Status::NO_CONTENT)
}
async fn block(auth: Admin, Path(id): Path<i64>) -> Result<Status> {
    change(auth, id, db::Change::Block).await
}
async fn unblock(auth: Admin, Path(id): Path<i64>) -> Result<Status> {
    change(auth, id, db::Change::Unblock).await
}
async fn reset(auth: Admin, Path(id): Path<i64>) -> Result<Status> {
    change(auth, id, db::Change::Reset).await
}
/// The admin health page: the last audit hash-chain verification (worker job
/// `audit_chain_verify`, or `bigit-admin audit-verify`).
async fn health(auth: Admin) -> Result<Json<AdminHealth>> {
    let status = bigit_db::audit_chain::status(&auth.pool)
        .await
        .map_err(|_| ERROR)?;
    let audit_chain = match status {
        None => AuditChainHealth {
            status: "unknown".into(),
            checked_at: None,
            events_checked: 0,
            broken_events: 0,
            first_broken_id: None,
        },
        Some(s) => AuditChainHealth {
            status: if s.result.intact() { "ok" } else { "broken" }.into(),
            checked_at: Some(s.checked_at),
            events_checked: s.result.events,
            broken_events: s.result.broken,
            first_broken_id: s.result.first_broken_id,
        },
    };
    Ok(Json(AdminHealth { audit_chain }))
}
async fn settings(auth: Admin) -> Result<Json<Settings>> {
    let mut value=db::settings(&auth.pool).await.map_err(|_|ERROR)?.unwrap_or_else(||serde_json::json!({"require_2fa":false,"grace_days":7,"default_visibility":"private"}));
    value.as_object_mut().ok_or(ERROR)?.remove("started_at");
    Ok(Json(serde_json::from_value(value).map_err(|_| ERROR)?))
}
async fn save(auth: Admin, Json(body): Json<Settings>) -> Result<Json<Settings>> {
    if !(0..=30).contains(&body.grace_days)
        || !matches!(body.default_visibility.as_str(), "private" | "internal")
    {
        return Err(BAD);
    }
    db::save(
        &auth.pool,
        auth.principal()?.user_id,
        serde_json::to_value(&body).map_err(|_| ERROR)?,
    )
    .await
    .map_err(|_| ERROR)?;
    Ok(Json(body))
}
#[derive(Deserialize)]
struct Filters {
    cursor: Option<i64>,
    per_page: Option<i64>,
    actor: Option<i64>,
    action: Option<String>,
    from: Option<String>,
    to: Option<String>,
    format: Option<String>,
}
fn date(value: Option<String>) -> Result<Option<f64>> {
    value
        .map(|s| {
            OffsetDateTime::parse(&s, &Rfc3339)
                .map(|v| v.unix_timestamp_nanos() as f64 / 1e9)
                .map_err(|_| BAD)
        })
        .transpose()
}
fn csv_cell(mut s: String) -> String {
    if s.trim_start().starts_with(['=', '+', '-', '@']) || s.starts_with(['\r', '\n', '\t']) {
        s.insert(0, '\'')
    }
    format!("\"{}\"", s.replace('"', "\"\""))
}
async fn events(auth: Admin, uri: OriginalUri, Query(q): Query<Filters>) -> Result<Response> {
    let n = Page {
        cursor: q.cursor,
        per_page: q.per_page,
    }
    .size()?;
    let from = date(q.from)?;
    let to = date(q.to)?;
    if from.zip(to).is_some_and(|(a, b)| a > b) || q.action.as_ref().is_some_and(|s| s.len() > 128)
    {
        return Err(BAD);
    }
    let mut rows = db::events(
        &auth.pool,
        db::Filter {
            before: q.cursor.unwrap_or(i64::MAX),
            limit: n + 1,
            actor: q.actor,
            action: q.action.as_deref(),
            from,
            to,
        },
    )
    .await
    .map_err(|_| ERROR)?;
    let cursor = if rows.len() > n as usize {
        rows.pop();
        rows.last().map(|r| r.id)
    } else {
        None
    };
    let response = match q.format.as_deref().unwrap_or("json") {
        "csv" => {
            let mut s = String::from(
                "id,occurred_at,actor_id,action,entity_type,entity_id,details,prev_hash,row_hash\r\n",
            );
            for r in rows {
                let line = [
                    r.id.to_string(),
                    r.occurred_at,
                    r.actor_id.map(|v| v.to_string()).unwrap_or_default(),
                    r.action,
                    r.entity_type,
                    r.entity_id.map(|v| v.to_string()).unwrap_or_default(),
                    r.details.to_string(),
                    r.prev_hash,
                    r.row_hash,
                ]
                .map(csv_cell)
                .join(",");
                s.push_str(&line);
                s.push_str("\r\n");
            }
            (
                [
                    (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
                    (
                        header::CONTENT_DISPOSITION,
                        "attachment; filename=audit.csv",
                    ),
                ],
                s,
            )
                .into_response()
        }
        "json" => {
            // One batched lookup for the page's actors (deleted accounts stay `null`).
            let actors = crate::issues::Users::load(
                &auth.pool,
                rows.iter().filter_map(|r| r.actor_id).collect(),
            )
            .await
            .map_err(|_| ERROR)?;
            Json(
                rows.into_iter()
                    .map(|r| AuditEvent {
                        id: r.id,
                        occurred_at: r.occurred_at,
                        actor: r.actor_id.and_then(|id| actors.get(id).ok()),
                        actor_id: r.actor_id,
                        action: r.action,
                        entity_type: r.entity_type,
                        entity_id: r.entity_id,
                        details: r.details,
                        prev_hash: r.prev_hash,
                        row_hash: r.row_hash,
                    })
                    .collect::<Vec<_>>(),
            )
            .into_response()
        }
        _ => return Err(BAD),
    };
    paged(response, uri, cursor)
}

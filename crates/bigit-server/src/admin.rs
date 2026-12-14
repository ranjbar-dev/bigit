use crate::identity::{AdminSudo, Authenticated, Authorized};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bigit_db::{admin as db, namespaces};
use bigit_server::contract::{
    self as api, AdminHealth, AdminUser, AuditChainHealth, AuditEvent, GroupSecurity, Settings,
};
use serde::Deserialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

type Result<T> = std::result::Result<T, Status>;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;
const BAD: Status = Status::BAD_REQUEST;
type Admin = Authorized<AdminSudo>;
pub fn register(app: Router) -> Router {
    let app = api::admin_users(app, users);
    let app = api::block_user(app, block);
    let app = api::unblock_user(app, unblock);
    let app = api::reset_2fa(app, reset);
    let app = api::settings(app, settings);
    let app = api::save_settings(app, save);
    let app = api::audit_events(app, events);
    let app = api::admin_health(app, health);
    api::group_security(app, group)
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
async fn users(auth: Admin, uri: OriginalUri, Query(page): Query<Page>) -> Result<Response> {
    let n = page.size()?;
    let mut rows = db::users(&auth.pool, page.cursor.unwrap_or(0), n + 1)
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
        })
        .collect::<Vec<_>>();
    paged(Json(out).into_response(), uri, cursor)
}
async fn change(auth: Admin, id: i64, op: db::Change) -> Result<Status> {
    let actor = auth.principal()?.user_id;
    if actor == id {
        return Err(BAD);
    }
    if db::change(&auth.pool, actor, id, op)
        .await
        .map_err(|_| ERROR)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(Status::NOT_FOUND)
    }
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
async fn group(
    auth: Authorized<Authenticated>,
    Path(id): Path<i64>,
    Json(body): Json<GroupSecurity>,
) -> Result<Json<GroupSecurity>> {
    let p = auth.principal()?;
    let row = namespaces::group(&auth.pool, p.user_id, namespaces::Lookup::Id(id))
        .await
        .map_err(|_| ERROR)?
        .ok_or(Status::NOT_FOUND)?;
    if row.level < 10 {
        return Err(Status::NOT_FOUND);
    }
    if row.level != 50 || !p.sudo {
        return Err(Status::FORBIDDEN);
    }
    if !(0..=30).contains(&body.grace_days) {
        return Err(BAD);
    }
    if !db::group_policy(&auth.pool, p.user_id, id, body.require_2fa, body.grace_days)
        .await
        .map_err(|_| ERROR)?
    {
        return Err(Status::FORBIDDEN);
    }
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
        "json" => Json(
            rows.into_iter()
                .map(|r| AuditEvent {
                    id: r.id,
                    occurred_at: r.occurred_at,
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
        .into_response(),
        _ => return Err(BAD),
    };
    paged(response, uri, cursor)
}

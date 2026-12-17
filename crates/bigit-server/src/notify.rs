//! Notification endpoints: issue and merge request subscriptions, one-click unsubscribe
//! from emails, the list of group and project level overrides, and the outbox hook that
//! the issue and merge request services call inside their own transactions.
use crate::{
    identity::{self, Session},
    namespaces::{Authorized, Bucket},
};
use axum::{
    Json, Router,
    extract::{FromRequestParts, OriginalUri, Path, Query},
    http::{StatusCode as Status, request::Parts},
    response::Response,
};
use bigit_db::{
    PgConnection, PgPool,
    identity::{Limit, throttle},
    notifications::{self as store, Notice},
};
use bigit_server::notifications::{self as api, NotificationOverride, Subscription};
use serde::Deserialize;
use std::time::{SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, Status>;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

pub fn register(mut app: Router) -> Router {
    app = api::issue_subscription(app, issue_state);
    app = api::subscribe_issue(app, subscribe_issue);
    app = api::unsubscribe_issue(app, unsubscribe_issue);
    app = api::merge_request_subscription(app, mr_state);
    app = api::subscribe_merge_request(app, subscribe_mr);
    app = api::unsubscribe_merge_request(app, unsubscribe_mr);
    app = api::notification_overrides(app, overrides);
    api::email_unsubscribe(app, email_unsubscribe)
}

/// Queue the notification fan-out for a change, in the change's transaction.
pub(crate) async fn queue(db: &mut PgConnection, notice: Notice<'_>) -> Result<()> {
    store::enqueue(db, &notice).await.map_err(|_| ERROR)
}

// ---------------------------------------------------------------------------------------
// Subscriptions. Any reader of the target may subscribe; hidden targets are 404.

/// `(project id, issue id)` of an issue the viewer can read.
pub(crate) async fn issue(a: &Authorized, id: &str, iid: i64) -> Result<(i64, i64)> {
    let scope = crate::issues::project(a, id, false, true).await?;
    let (issue, _) = crate::issues::readable_issue(a, &scope, iid).await?;
    Ok((scope.id, issue.id))
}

/// `(project id, merge request id)` of a merge request the viewer can read.
pub(crate) async fn merge_request(a: &Authorized, id: &str, iid: i64) -> Result<(i64, i64)> {
    let p = crate::merge_requests::project(a, id, false).await?;
    let m = crate::merge_requests::readable(a, &p, iid).await?;
    Ok((p.id, m.id))
}

async fn state(a: &Authorized, kind: &str, target: i64) -> Result<Json<Subscription>> {
    let subscribed = store::subscribed(&a.pool, a.viewer, kind, target)
        .await
        .map_err(|_| ERROR)?;
    Ok(Json(Subscription { subscribed }))
}

async fn set(
    a: &Authorized,
    (project, target): (i64, i64),
    kind: &str,
    on: bool,
) -> Result<Json<Subscription>> {
    a.limit(Bucket::Edit).await?;
    store::set_subscription(&a.pool, a.viewer, project, kind, target, on)
        .await
        .map_err(|_| ERROR)?;
    Ok(Json(Subscription { subscribed: on }))
}

async fn issue_state(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<Subscription>> {
    let (_, target) = issue(&a, &id, iid).await?;
    state(&a, "issue", target).await
}
async fn subscribe_issue(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<Subscription>> {
    let target = issue(&a, &id, iid).await?;
    set(&a, target, "issue", true).await
}
async fn unsubscribe_issue(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<Subscription>> {
    let target = issue(&a, &id, iid).await?;
    set(&a, target, "issue", false).await
}
async fn mr_state(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<Subscription>> {
    let (_, target) = merge_request(&a, &id, iid).await?;
    state(&a, "mr", target).await
}
async fn subscribe_mr(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<Subscription>> {
    let target = merge_request(&a, &id, iid).await?;
    set(&a, target, "mr", true).await
}
async fn unsubscribe_mr(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<Subscription>> {
    let target = merge_request(&a, &id, iid).await?;
    set(&a, target, "mr", false).await
}

// ---------------------------------------------------------------------------------------
// Overrides (signed-in session, like the other notification settings).

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    cursor: Option<String>,
    per_page: Option<i64>,
}

fn cursor(value: &str) -> Option<(&str, i64)> {
    let (kind, id) = value.split_once(':')?;
    let kind = match kind {
        "group" => "group",
        "project" => "project",
        _ => return None,
    };
    let id = id.parse().ok().filter(|id: &i64| *id > 0)?;
    Some((kind, id))
}

async fn overrides(
    auth: identity::Authorized<Session>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let user = auth.principal()?.user_id;
    let size = crate::issues::page_size(page.per_page)?;
    let after = match page.cursor.as_deref() {
        None => None,
        Some(c) => Some(cursor(c).ok_or(Status::BAD_REQUEST)?),
    };
    let rows = store::overrides(&auth.pool, user, after, size + 1)
        .await
        .map_err(|_| ERROR)?;
    let list: Vec<NotificationOverride> = rows
        .into_iter()
        .map(|o| NotificationOverride {
            source_type: o.source_type,
            source_id: o.source_id,
            level: o.level,
            name: o.name,
            full_path: o.full_path,
        })
        .collect();
    crate::issues::paged(
        list,
        size,
        |o| format!("{}:{}", o.source_type, o.source_id),
        &uri,
    )
}

// ---------------------------------------------------------------------------------------
// One-click unsubscribe (RFC 8058).
//
// The one deliberate exception to the policy extractor: mail programs POST the
// `List-Unsubscribe` URL without a session, cookie, Origin or CSRF token. The sealed token
// is the credential (single purpose, bound to one user and one target, expiring); the
// answer is the same for every valid token and says nothing about the target. Requests
// are rate limited per client address.

/// Unsubscribe attempts per client address and hour.
const UNSUBSCRIBE_LIMIT: Limit = Limit {
    max: 60,
    window_seconds: 3600,
};

struct OneClick {
    pool: PgPool,
    ip: String,
    window: identity::RateWindow,
}

impl<S: Sync> FromRequestParts<S> for OneClick {
    type Rejection = Status;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        Ok(Self {
            pool: parts.extensions.get::<PgPool>().ok_or(ERROR)?.clone(),
            ip: identity::client_ip(parts).to_string(),
            window: parts
                .extensions
                .get::<identity::RateWindow>()
                .cloned()
                .unwrap_or_default(),
        })
    }
}

async fn email_unsubscribe(c: OneClick, Path(token): Path<String>) -> Result<Status> {
    let key = bigit_crypto::digest(&format!("unsubscribe|ip|{}", c.ip));
    let window = throttle(&c.pool, &format!("{key:x?}"), UNSUBSCRIBE_LIMIT)
        .await
        .map_err(|_| ERROR)?;
    let allowed = window.allowed;
    let _ = c.window.set(window);
    if !allowed {
        return Err(Status::TOO_MANY_REQUESTS);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ERROR)?
        .as_secs();
    let master = identity::master().await?;
    let opened = master
        .open_unsubscribe(&token, i64::try_from(now).map_err(|_| ERROR)?)
        .ok_or(Status::NOT_FOUND)?;
    store::unsubscribe(
        &c.pool,
        opened.user_id,
        opened.target_type,
        opened.target_id,
    )
    .await
    .map_err(|_| ERROR)?;
    Ok(Status::NO_CONTENT)
}

#[cfg(test)]
mod tests;

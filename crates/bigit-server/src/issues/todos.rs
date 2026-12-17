//! The signed-in user's to-do list. Only to-dos whose target the user can still read are
//! listed, so titles of confidential or no-longer-accessible issues never appear.
use super::*;
use crate::namespaces::Bucket;
use axum::extract::{Path, Query};
use bigit_db::todos as store;
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::todos(app, list);
    app = api::todo_count(app, count);
    app = api::todos_done(app, all_done);
    app = api::todo_done(app, done);
    app = api::todo_restore(app, restore);
    app = api::issue_todo(app, issue_state);
    app = api::mark_issue_todo(app, mark_issue);
    app = api::resolve_issue_todo(app, resolve_issue);
    app = api::merge_request_todo(app, mr_state);
    app = api::mark_merge_request_todo(app, mark_mr);
    api::resolve_merge_request_todo(app, resolve_mr)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    state: Option<String>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

async fn list(a: Authorized, Query(p): Query<Params>, uri: OriginalUri) -> Result<Response> {
    let state = match p.state.as_deref() {
        None | Some("pending") => "pending",
        Some("done") => "done",
        Some(_) => return Err(BAD),
    };
    let size = page_size(p.per_page)?;
    if p.cursor.is_some_and(|c| c <= 0) {
        return Err(BAD);
    }
    let rows = store::list(&a.pool, a.viewer, state, p.cursor, size + 1)
        .await
        .map_err(internal)?;
    let users = Users::load(&a.pool, rows.iter().map(|t| t.author_id).collect()).await?;
    let views = rows
        .into_iter()
        .map(|t| {
            Ok(api::Todo {
                author: users.get(t.author_id)?,
                id: t.id,
                action_name: t.action,
                state: t.state,
                created_at: t.created_at,
                project: api::TodoProject {
                    id: t.project_id,
                    full_path: t.project_path,
                },
                target_type: t.target_type,
                target: api::TodoTarget {
                    id: t.target_id,
                    iid: t.target_iid,
                    title: t.target_title,
                    state: t.target_state,
                },
                note_id: t.note_id,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    paged(views, size, |t| t.id.to_string(), &uri)
}

async fn done(a: Authorized, Path(id): Path<i64>) -> Result<Status> {
    if store::done(&a.pool, a.viewer, id).await.map_err(internal)? {
        Ok(Status::NO_CONTENT)
    } else {
        Err(HIDDEN)
    }
}

async fn restore(a: Authorized, Path(id): Path<i64>) -> Result<Status> {
    if store::restore(&a.pool, a.viewer, id)
        .await
        .map_err(internal)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(HIDDEN)
    }
}

// ---------------------------------------------------------------------------------------
// The sidebar's "Add a to-do item". Any reader of the target; hidden targets are 404.

type Target = Path<(String, i64)>;

async fn state(a: &Authorized, kind: &str, target: i64) -> Result<Json<api::TodoState>> {
    let pending = store::has_pending(&a.pool, a.viewer, kind, target)
        .await
        .map_err(internal)?;
    Ok(Json(api::TodoState { pending }))
}

async fn mark(
    a: &Authorized,
    (project, target): (i64, i64),
    kind: &str,
) -> Result<Json<api::TodoState>> {
    a.limit(Bucket::Edit).await?;
    store::mark(&a.pool, a.viewer, project, kind, target)
        .await
        .map_err(internal)?;
    Ok(Json(api::TodoState { pending: true }))
}

async fn resolve(a: &Authorized, target: i64, kind: &str) -> Result<Json<api::TodoState>> {
    let mut db = a.pool.acquire().await.map_err(internal)?;
    store::resolve_for(&mut db, a.viewer, kind, target)
        .await
        .map_err(internal)?;
    Ok(Json(api::TodoState { pending: false }))
}

async fn issue_state(a: Authorized, Path((id, iid)): Target) -> Result<Json<api::TodoState>> {
    let (_, target) = crate::notify::issue(&a, &id, iid).await?;
    state(&a, "issue", target).await
}
async fn mark_issue(a: Authorized, Path((id, iid)): Target) -> Result<Json<api::TodoState>> {
    let target = crate::notify::issue(&a, &id, iid).await?;
    mark(&a, target, "issue").await
}
async fn resolve_issue(a: Authorized, Path((id, iid)): Target) -> Result<Json<api::TodoState>> {
    let (_, target) = crate::notify::issue(&a, &id, iid).await?;
    resolve(&a, target, "issue").await
}
async fn mr_state(a: Authorized, Path((id, iid)): Target) -> Result<Json<api::TodoState>> {
    let (_, target) = crate::notify::merge_request(&a, &id, iid).await?;
    state(&a, "mr", target).await
}
async fn mark_mr(a: Authorized, Path((id, iid)): Target) -> Result<Json<api::TodoState>> {
    let target = crate::notify::merge_request(&a, &id, iid).await?;
    mark(&a, target, "mr").await
}
async fn resolve_mr(a: Authorized, Path((id, iid)): Target) -> Result<Json<api::TodoState>> {
    let (_, target) = crate::notify::merge_request(&a, &id, iid).await?;
    resolve(&a, target, "mr").await
}

async fn all_done(a: Authorized) -> Result<Status> {
    store::all_done(&a.pool, a.viewer).await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

/// The badge count: pending to-dos the user can still read, capped at 1000.
async fn count(a: Authorized) -> Result<Json<api::TodoCount>> {
    let pending = store::pending_count(&a.pool, a.viewer, 1000)
        .await
        .map_err(internal)?;
    Ok(Json(api::TodoCount { pending }))
}

//! The signed-in user's to-do list. Only to-dos whose target the user can still read are
//! listed, so titles of confidential or no-longer-accessible issues never appear.
use super::*;
use axum::extract::{Path, Query};
use bigit_db::todos as store;
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::todos(app, list);
    app = api::todo_count(app, count);
    app = api::todos_done(app, all_done);
    api::todo_done(app, done)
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

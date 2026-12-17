//! The signed-in user's to-do list. Only to-dos whose target the user can still read are
//! listed, so titles of confidential or no-longer-accessible issues never appear.
use super::*;
use crate::namespaces::Bucket;
use axum::extract::{Path, Query};
use bigit_db::todos as store;
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::todos(app, list);
    app = api::create_todo(app, create);
    app = api::update_todo(app, update);
    app = api::delete_todo(app, delete);
    app = api::bulk_todos(app, bulk);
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
    project_id: Option<i64>,
    author_id: Option<i64>,
    action: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    sort: Option<String>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

const ACTIONS: [&str; 9] = [
    "assigned",
    "mentioned",
    "directly_addressed",
    "review_requested",
    "approval_required",
    "build_failed",
    "marked",
    "unmergeable",
    "personal",
];

async fn list(a: Authorized, Query(p): Query<Params>, uri: OriginalUri) -> Result<Response> {
    let tab = match p.state.as_deref() {
        None | Some("pending") => "pending",
        Some("snoozed") => "snoozed",
        Some("done") => "done",
        Some(_) => return Err(BAD),
    };
    let ascending = match p.sort.as_deref() {
        None | Some("created_desc") => false,
        Some("created_asc") => true,
        Some(_) => return Err(BAD),
    };
    if p.action.as_deref().is_some_and(|x| !ACTIONS.contains(&x))
        || p.kind
            .as_deref()
            .is_some_and(|x| !["issue", "mr", "personal"].contains(&x))
        || p.cursor.is_some_and(|c| c <= 0)
        || p.project_id.is_some_and(|x| x <= 0)
        || p.author_id.is_some_and(|x| x <= 0)
    {
        return Err(BAD);
    }
    let size = page_size(p.per_page)?;
    let filter = store::Filter {
        tab,
        project: p.project_id,
        author: p.author_id,
        action: p.action.as_deref(),
        target_type: p.kind.as_deref(),
        ascending,
        cursor: p.cursor,
        id: None,
    };
    let rows = store::list(&a.pool, a.viewer, &filter, size + 1)
        .await
        .map_err(internal)?;
    let views = views(&a, rows).await?;
    paged(views, size, |t| t.id.to_string(), &uri)
}

async fn views(a: &Authorized, rows: Vec<store::Todo>) -> Result<Vec<api::Todo>> {
    let users = Users::load(&a.pool, rows.iter().map(|t| t.author_id).collect()).await?;
    rows.into_iter()
        .map(|t| {
            let target = match (t.target_id, t.target_iid, t.target_title, t.target_state) {
                (Some(id), Some(iid), Some(title), Some(state)) => Some(api::TodoTarget {
                    id,
                    iid,
                    title,
                    state,
                }),
                _ => None,
            };
            let project = match (t.project_id, t.project_path) {
                (Some(id), Some(full_path)) => Some(api::TodoProject { id, full_path }),
                _ => None,
            };
            Ok(api::Todo {
                author: users.get(t.author_id)?,
                id: t.id,
                action_name: t.action,
                state: t.state,
                created_at: t.created_at,
                updated_at: t.updated_at,
                project,
                target_type: t.target_type,
                target,
                note_id: t.note_id,
                title: t.title,
                description: t.description,
                due_date: t.due_date,
                snoozed_until: t.snoozed_until,
            })
        })
        .collect()
}

/// One of the caller's to-dos, whatever its tab.
async fn one(a: &Authorized, id: i64) -> Result<api::Todo> {
    let filter = store::Filter {
        tab: "pending",
        project: None,
        author: None,
        action: None,
        target_type: None,
        ascending: false,
        cursor: None,
        id: Some(id),
    };
    let rows = store::list(&a.pool, a.viewer, &filter, 1)
        .await
        .map_err(internal)?;
    views(a, rows).await?.pop().ok_or(HIDDEN)
}

fn title(value: &str) -> Result<&str> {
    let value = value.trim();
    (1..=255)
        .contains(&value.chars().count())
        .then_some(value)
        .ok_or(BAD)
}
/// `""` (or only spaces) clears; otherwise at most 10 000 bytes.
fn notes(value: &str) -> Result<Option<&str>> {
    let value = value.trim();
    if value.len() > 10_000 {
        return Err(BAD);
    }
    Ok((!value.is_empty()).then_some(value))
}
fn due(value: &str) -> Result<Option<&str>> {
    match value {
        "" => Ok(None),
        d if rules::date(d) => Ok(Some(d)),
        _ => Err(BAD),
    }
}
/// A linked project must be one the caller can read; anything else is 404.
async fn linkable(a: &Authorized, project: i64) -> Result<Option<i64>> {
    match project {
        0 => Ok(None),
        id if id < 0 => Err(BAD),
        id => {
            crate::namespaces::readable(&a.pool, a.viewer, "project", id).await?;
            Ok(Some(id))
        }
    }
}

async fn create(
    a: Authorized,
    Json(body): Json<api::CreateTodo>,
) -> Result<(Status, Json<api::Todo>)> {
    a.limit(Bucket::Edit).await?;
    let title = title(&body.title)?;
    let description = body.description.as_deref().map(notes).transpose()?;
    let due_date = body.due_date.as_deref().map(due).transpose()?;
    let project = match body.project_id {
        Some(id) if id > 0 => linkable(&a, id).await?,
        Some(_) => return Err(BAD),
        None => None,
    };
    let id = store::create_personal(
        &a.pool,
        a.viewer,
        &store::Personal {
            title: Some(title),
            description,
            due_date,
            project: Some(project),
        },
    )
    .await
    .map_err(internal)?;
    Ok((Status::CREATED, Json(one(&a, id).await?)))
}

async fn update(
    a: Authorized,
    Path(id): Path<i64>,
    Json(body): Json<api::UpdateTodo>,
) -> Result<Json<api::Todo>> {
    personal(&a, id).await?;
    let title = body.title.as_deref().map(title).transpose()?;
    let description = body.description.as_deref().map(notes).transpose()?;
    let due_date = body.due_date.as_deref().map(due).transpose()?;
    let project = match body.project_id {
        Some(id) => Some(linkable(&a, id).await?),
        None => None,
    };
    let changed = store::update_personal(
        &a.pool,
        a.viewer,
        id,
        &store::Personal {
            title,
            description,
            due_date,
            project,
        },
    )
    .await
    .map_err(internal)?;
    if !changed {
        return Err(HIDDEN);
    }
    Ok(Json(one(&a, id).await?))
}

async fn delete(a: Authorized, Path(id): Path<i64>) -> Result<Status> {
    personal(&a, id).await?;
    if store::delete_personal(&a.pool, a.viewer, id)
        .await
        .map_err(internal)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(HIDDEN)
    }
}

/// Someone else's to-do is 404; one of the caller's that is not personal is 400.
async fn personal(a: &Authorized, id: i64) -> Result<()> {
    match store::kind(&a.pool, a.viewer, id).await.map_err(internal)? {
        Some(true) => Ok(()),
        Some(false) => Err(BAD),
        None => Err(HIDDEN),
    }
}

async fn bulk(
    a: Authorized,
    Json(body): Json<api::BulkTodos>,
) -> Result<Json<api::BulkTodosResult>> {
    if body.ids.is_empty() || body.ids.len() > 100 || body.ids.iter().any(|&id| id <= 0) {
        return Err(BAD);
    }
    let ids = &body.ids;
    let updated = match (body.action.as_str(), body.snoozed_until.as_deref()) {
        ("done", None) => store::done(&a.pool, a.viewer, ids).await,
        ("restore", None) => store::restore(&a.pool, a.viewer, ids).await,
        ("unsnooze", None) => store::snooze(&a.pool, a.viewer, ids, None).await,
        ("snooze", Some(until)) => {
            let until = snooze_until(until)?;
            store::snooze(&a.pool, a.viewer, ids, Some(&until)).await
        }
        _ => return Err(BAD),
    }
    .map_err(internal)?;
    Ok(Json(api::BulkTodosResult {
        updated: i64::try_from(updated).unwrap_or(i64::MAX),
    }))
}

/// A future time at most a year ahead, normalized to RFC 3339 UTC.
fn snooze_until(value: &str) -> Result<String> {
    use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
    let at = OffsetDateTime::parse(value, &Rfc3339).map_err(|_| BAD)?;
    let now = OffsetDateTime::now_utc();
    if at <= now || at > now + Duration::days(366) {
        return Err(BAD);
    }
    at.to_offset(time::UtcOffset::UTC)
        .format(&Rfc3339)
        .map_err(|_| BAD)
}

async fn done(a: Authorized, Path(id): Path<i64>) -> Result<Status> {
    if store::done(&a.pool, a.viewer, &[id])
        .await
        .map_err(internal)?
        == 1
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(HIDDEN)
    }
}

async fn restore(a: Authorized, Path(id): Path<i64>) -> Result<Status> {
    if store::restore(&a.pool, a.viewer, &[id])
        .await
        .map_err(internal)?
        == 1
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

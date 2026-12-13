//! Editing helpers for the Markdown editor: preview rendering, the project's assignable
//! members, and task-list toggles on issue descriptions and notes.
//!
//! A toggle names the text the client saw (`expected`); the stored text is replaced only
//! if it is still exactly that (compare-and-set in the database), otherwise 409, so a
//! concurrent edit is never overwritten.
use super::*;
use crate::namespaces::Bucket;
use axum::extract::{Path, Query};
use bigit_db::notes::{self as store, Noteable};
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::preview_markdown(app, preview);
    app = api::project_members_all(app, members);
    app = api::toggle_issue_task(app, toggle_issue);
    api::toggle_issue_note_task(app, toggle_note)
}

async fn preview(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::PreviewMarkdown>,
) -> Result<Json<api::RenderedMarkdown>> {
    let scope = project(&a, &id, false, false).await?;
    if !rules::markdown(&input.text, true) {
        return Err(BAD);
    }
    a.limit(Bucket::Edit).await?;
    let ctx = crate::markdown::Context {
        viewer: a.viewer,
        project: Some((scope.id, &scope.full_path)),
    };
    let html = crate::markdown::render(&a.pool, &ctx, vec![input.text])
        .await?
        .pop()
        .ok_or(ERROR)?;
    Ok(Json(api::RenderedMarkdown { html }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberParams {
    search: Option<String>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

async fn members(
    a: Authorized,
    Path(id): Path<String>,
    Query(q): Query<MemberParams>,
    uri: OriginalUri,
) -> Result<Response> {
    let scope = project(&a, &id, false, false).await?;
    let size = page_size(q.per_page)?;
    if q.cursor.is_some_and(|c| c < 0) {
        return Err(BAD);
    }
    let pattern = q
        .search
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(contains_pattern)
        .transpose()?;
    let rows = db::assignable_members(
        &a.pool,
        scope.id,
        scope.namespace_id,
        pattern.as_deref(),
        q.cursor.unwrap_or(0),
        size + 1,
    )
    .await
    .map_err(internal)?;
    let views = rows
        .into_iter()
        .map(|m| api::ProjectMember {
            id: m.id,
            username: m.username,
            name: m.name,
            avatar_path: m.avatar_path,
            access_level: m.access_level,
        })
        .collect();
    paged(views, size, |m| m.id.to_string(), &uri)
}

/// Toggle task `index` of `text` off the runtime. A missing item is 422.
pub(crate) async fn toggled(text: String, index: usize, checked: bool) -> Result<String> {
    tokio::task::spawn_blocking(move || bigit_markdown::toggle_task(&text, index, checked))
        .await
        .map_err(internal)?
        .map_err(|e| match e {
            bigit_markdown::TaskError::Markdown(_) => BAD,
            _ => Status::UNPROCESSABLE_ENTITY,
        })
}

async fn toggle_issue(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::ToggleTask>,
) -> Result<Json<api::Issue>> {
    let scope = project(&a, &id, true, true).await?;
    let (issue, involved) = readable_issue(&a, &scope, iid).await?;
    if !rules::can_update_issue(scope.level, involved) {
        return Err(DENIED);
    }
    if issue.description != input.expected {
        return Err(Status::CONFLICT);
    }
    let text = toggled(input.expected.clone(), input.index, input.checked).await?;
    a.limit(Bucket::Edit).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !db::set_description_if(&mut tx, issue.id, &input.expected, &text)
        .await
        .map_err(internal)?
    {
        return Err(Status::CONFLICT);
    }
    let target = Noteable {
        project_id: scope.id,
        kind: "issue",
        id: issue.id,
    };
    store::system(
        &mut tx,
        &target,
        a.viewer,
        "task",
        rules::task_note(input.checked),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let (issue, _) = readable_issue(&a, &scope, iid).await?;
    issue_view(&a.pool, a.viewer, &scope, issue).await
}

async fn toggle_note(
    a: Authorized,
    Path((id, iid, note)): Path<(String, i64, i64)>,
    Json(input): Json<api::ToggleTask>,
) -> Result<Json<api::Note>> {
    let (scope, issue, row) = notes::modifiable(&a, &id, iid, note).await?;
    if row.body != input.expected {
        return Err(Status::CONFLICT);
    }
    let text = toggled(input.expected.clone(), input.index, input.checked).await?;
    a.limit(Bucket::Edit).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let current = store::lock(&mut tx, "issue", issue, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if current != input.expected {
        return Err(Status::CONFLICT);
    }
    store::edit(&mut tx, note, &text).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    notes::one_note(&a, &scope, issue, note).await
}

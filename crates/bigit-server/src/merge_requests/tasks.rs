//! Task-list toggles on merge request descriptions and notes, with compare-and-set on
//! the text the client saw (409 when it changed).
use super::*;
use axum::extract::Path;
use bigit_db::notes::{self as store, Noteable};

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::toggle_merge_request_task(app, toggle_description);
    api::toggle_merge_request_note_task(app, toggle_note)
}

async fn toggle_description(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<plan::ToggleTask>,
) -> Result<Json<api::MergeRequest>> {
    let p = project(&a, &id, true).await?;
    let m = readable(&a, &p, iid).await?;
    if !rules::can_update(p.level, m.author_id == a.viewer) {
        return Err(DENIED);
    }
    if m.description != input.expected {
        return Err(CONFLICT);
    }
    let text =
        crate::issues::editing::toggled(input.expected.clone(), input.index, input.checked).await?;
    a.limit(Bucket::Edit).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !db::set_description_if(&mut tx, m.id, &input.expected, &text)
        .await
        .map_err(internal)?
    {
        return Err(CONFLICT);
    }
    let target = Noteable {
        project_id: p.id,
        kind: "mr",
        id: m.id,
    };
    store::system(
        &mut tx,
        &target,
        a.viewer,
        "task",
        issue_rules::task_note(input.checked),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let row = readable(&a, &p, iid).await?;
    mr_view(&a, &p, row).await
}

async fn toggle_note(
    a: Authorized,
    Path((id, iid, note)): Path<(String, i64, i64)>,
    Json(input): Json<plan::ToggleTask>,
) -> Result<Json<plan::Note>> {
    let (p, m, row) = discussions::modifiable(&a, &id, iid, note).await?;
    if row.body != input.expected {
        return Err(CONFLICT);
    }
    let text =
        crate::issues::editing::toggled(input.expected.clone(), input.index, input.checked).await?;
    a.limit(Bucket::Edit).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let current = store::lock(&mut tx, "mr", m.id, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if current != input.expected {
        return Err(CONFLICT);
    }
    store::edit(&mut tx, note, &text).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    discussions::one_note(&a, &p, m.id, note).await
}

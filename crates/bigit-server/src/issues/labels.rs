//! Project and group labels. Reading follows project/group visibility; creating, editing
//! and deleting needs Reporter+ (GitLab's `admin_label`). Inherited group labels are
//! listed for projects but managed only through their group.
use super::*;
use axum::extract::{Path, Query};
use bigit_db::labels::{self as store, Owner};
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::project_labels(app, project_list);
    app = api::create_project_label(app, project_create);
    app = api::update_project_label(app, project_update);
    app = api::delete_project_label(app, project_delete);
    app = api::group_labels(app, group_list);
    app = api::create_group_label(app, group_create);
    app = api::update_group_label(app, group_update);
    api::delete_group_label(app, group_delete)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    search: Option<String>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

fn view(l: store::Label) -> api::Label {
    label_json(db::LabelLink {
        target_id: 0,
        id: l.id,
        title: l.title,
        color: l.color,
        description: l.description,
        project_id: l.project_id,
        group_id: l.group_id,
    })
}

/// (owner, namespace for inheritance) after access checks.
async fn target(a: &Authorized, kind: &str, id: &str, write: bool) -> Result<(Owner, i64)> {
    if kind == "project" {
        let scope = project(a, id, write, false).await?;
        if write && !rules::can_admin_issues(scope.level) {
            return Err(DENIED);
        }
        Ok((Owner::Project(scope.id), scope.namespace_id))
    } else {
        let g = group(a, id).await?;
        if write && !rules::can_admin_issues(g.level) {
            return Err(DENIED);
        }
        Ok((Owner::Group(g.id), g.namespace_id))
    }
}

async fn list(
    a: Authorized,
    kind: &str,
    id: String,
    p: Params,
    uri: OriginalUri,
) -> Result<Response> {
    let (owner, namespace) = target(&a, kind, &id, false).await?;
    let size = page_size(p.per_page)?;
    let after = p.cursor.unwrap_or(0);
    if after < 0 {
        return Err(BAD);
    }
    let search = p.search.as_deref().map(contains_pattern).transpose()?;
    let rows = store::list(
        &a.pool,
        owner,
        namespace,
        search.as_deref(),
        after,
        size + 1,
        a.group_ids(),
    )
    .await
    .map_err(internal)?;
    paged(
        rows.into_iter().map(view).collect(),
        size,
        |l| l.id.to_string(),
        &uri,
    )
}

struct Input {
    name: Option<String>,
    color: Option<String>,
    description: Option<String>,
}
fn validate(i: Input) -> Result<Input> {
    Ok(Input {
        name: i
            .name
            .map(|n| rules::label_name(&n).map(str::to_owned).ok_or(BAD))
            .transpose()?,
        color: i
            .color
            .map(|c| rules::label_color(&c).ok_or(BAD))
            .transpose()?,
        description: i
            .description
            .map(|d| rules::label_description(&d).then_some(d).ok_or(BAD))
            .transpose()?,
    })
}

async fn create(
    a: Authorized,
    kind: &str,
    id: String,
    input: api::CreateLabel,
) -> Result<Json<api::Label>> {
    let (owner, _) = target(&a, kind, &id, true).await?;
    let v = validate(Input {
        name: Some(input.name),
        color: Some(input.color),
        description: input.description,
    })?;
    let (Some(name), Some(color)) = (v.name, v.color) else {
        return Err(BAD);
    };
    store::create(
        &a.pool,
        owner,
        &name,
        &color,
        v.description.as_deref().unwrap_or(""),
    )
    .await
    .map(|l| Json(view(l)))
    .map_err(conflict_or_error)
}

async fn update(
    a: Authorized,
    kind: &str,
    id: String,
    label: i64,
    input: api::UpdateLabel,
) -> Result<Json<api::Label>> {
    let (owner, _) = target(&a, kind, &id, true).await?;
    let v = validate(Input {
        name: input.name,
        color: input.color,
        description: input.description,
    })?;
    store::update(
        &a.pool,
        owner,
        label,
        v.name.as_deref(),
        v.color.as_deref(),
        v.description.as_deref(),
    )
    .await
    .map_err(conflict_or_error)?
    .map(|l| Json(view(l)))
    .ok_or(HIDDEN)
}

async fn remove(a: Authorized, kind: &str, id: String, label: i64) -> Result<Status> {
    let (owner, _) = target(&a, kind, &id, true).await?;
    if store::delete(&a.pool, owner, label)
        .await
        .map_err(internal)?
    {
        Ok(Status::NO_CONTENT)
    } else {
        Err(HIDDEN)
    }
}

async fn project_list(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
    uri: OriginalUri,
) -> Result<Response> {
    list(a, "project", id, p, uri).await
}
async fn group_list(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
    uri: OriginalUri,
) -> Result<Response> {
    list(a, "group", id, p, uri).await
}
async fn project_create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateLabel>,
) -> Result<Json<api::Label>> {
    create(a, "project", id, input).await
}
async fn group_create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateLabel>,
) -> Result<Json<api::Label>> {
    create(a, "group", id, input).await
}
async fn project_update(
    a: Authorized,
    Path((id, label)): Path<(String, i64)>,
    Json(input): Json<api::UpdateLabel>,
) -> Result<Json<api::Label>> {
    update(a, "project", id, label, input).await
}
async fn group_update(
    a: Authorized,
    Path((id, label)): Path<(String, i64)>,
    Json(input): Json<api::UpdateLabel>,
) -> Result<Json<api::Label>> {
    update(a, "group", id, label, input).await
}
async fn project_delete(a: Authorized, Path((id, label)): Path<(String, i64)>) -> Result<Status> {
    remove(a, "project", id, label).await
}
async fn group_delete(a: Authorized, Path((id, label)): Path<(String, i64)>) -> Result<Status> {
    remove(a, "group", id, label).await
}

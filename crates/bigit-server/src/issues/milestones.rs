//! Project and group milestones. Reading follows project/group visibility; managing needs
//! Reporter+. Progress counts include only issues the requester can see.
use super::*;
use axum::extract::{Path, Query};
use bigit_db::{
    labels::Owner,
    milestones::{self as store, Changes},
};
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::project_milestones(app, project_list);
    app = api::project_milestone(app, project_show);
    app = api::create_project_milestone(app, project_create);
    app = api::update_project_milestone(app, project_update);
    app = api::delete_project_milestone(app, project_delete);
    app = api::group_milestones(app, group_list);
    app = api::group_milestone(app, group_show);
    app = api::create_group_milestone(app, group_create);
    app = api::update_group_milestone(app, group_update);
    api::delete_group_milestone(app, group_delete)
}

/// Milestone summaries embedded in issues, keyed by id.
pub(crate) async fn refs(
    pool: &PgPool,
    ids: &[i64],
) -> std::result::Result<HashMap<i64, api::MilestoneRef>, bigit_db::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = store::by_ids(pool, ids).await?;
    Ok(rows
        .into_iter()
        .map(|m| {
            (
                m.id,
                api::MilestoneRef {
                    id: m.id,
                    iid: m.iid,
                    title: m.title,
                    state: m.state,
                    due_date: m.due_date,
                    project_id: m.project_id,
                    group_id: m.group_id,
                },
            )
        })
        .collect())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    state: Option<String>,
    search: Option<String>,
    include_ancestors: Option<bool>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

async fn views(a: &Authorized, rows: Vec<store::Milestone>) -> Result<Vec<api::Milestone>> {
    let ids: Vec<i64> = rows.iter().map(|m| m.id).collect();
    let progress: HashMap<i64, (i64, i64)> = store::progress(&a.pool, a.viewer, &ids)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|p| (p.milestone_id, (p.opened, p.closed)))
        .collect();
    // Project milestones resolve `#1` in their project; group milestones only link fully
    // qualified references. A list holds one project's milestones and group milestones.
    let project_path = match rows.iter().find_map(|m| m.project_id) {
        Some(id) => bigit_db::issues::scope(&a.pool, a.viewer, Some(id), None)
            .await
            .map_err(internal)?
            .map(|s| (id, s.full_path)),
        None => None,
    };
    let project_ctx = crate::markdown::Context {
        viewer: a.viewer,
        project: project_path.as_ref().map(|(id, p)| (*id, p.as_str())),
    };
    let group_ctx = crate::markdown::Context {
        viewer: a.viewer,
        project: None,
    };
    let in_project = |m: &store::Milestone| m.project_id.is_some();
    let mut project_html = crate::markdown::render(
        &a.pool,
        &project_ctx,
        rows.iter()
            .map(|m| {
                if in_project(m) {
                    m.description.clone()
                } else {
                    String::new()
                }
            })
            .collect(),
    )
    .await?
    .into_iter();
    let mut group_html = crate::markdown::render(
        &a.pool,
        &group_ctx,
        rows.iter()
            .map(|m| {
                if in_project(m) {
                    String::new()
                } else {
                    m.description.clone()
                }
            })
            .collect(),
    )
    .await?
    .into_iter();
    let html: Vec<String> = rows
        .iter()
        .map(|m| {
            let (p, g) = (project_html.next(), group_html.next());
            if in_project(m) { p } else { g }.unwrap_or_default()
        })
        .collect();
    Ok(rows
        .into_iter()
        .zip(html)
        .map(|(m, description_html)| {
            let (open, closed) = progress.get(&m.id).copied().unwrap_or((0, 0));
            api::Milestone {
                id: m.id,
                iid: m.iid,
                project_id: m.project_id,
                group_id: m.group_id,
                title: m.title,
                description: m.description,
                description_html,
                state: m.state,
                start_date: m.start_date,
                due_date: m.due_date,
                expired: m.expired,
                created_at: m.created_at,
                updated_at: m.updated_at,
                open_issues_count: open,
                closed_issues_count: closed,
            }
        })
        .collect())
}

/// (owner, namespace) after access checks.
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
    if after < 0 || !matches!(p.state.as_deref(), None | Some("active" | "closed")) {
        return Err(BAD);
    }
    let search = p.search.as_deref().map(contains_pattern).transpose()?;
    let ancestors = p.include_ancestors.unwrap_or(false).then_some(namespace);
    let rows = store::list(
        &a.pool,
        owner,
        ancestors,
        p.state.as_deref(),
        search.as_deref(),
        after,
        size + 1,
    )
    .await
    .map_err(internal)?;
    let views = views(&a, rows).await?;
    paged(views, size, |m| m.id.to_string(), &uri)
}

async fn show(
    a: Authorized,
    kind: &str,
    id: String,
    milestone: i64,
) -> Result<Json<api::Milestone>> {
    let (owner, namespace) = target(&a, kind, &id, false).await?;
    let row = store::get(&a.pool, owner, Some(namespace), milestone)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    views(&a, vec![row]).await?.pop().map(Json).ok_or(ERROR)
}

fn description(value: Option<String>) -> Result<Option<String>> {
    value
        .map(|d| rules::markdown(&d, true).then_some(d).ok_or(BAD))
        .transpose()
}
fn date(value: Option<String>) -> Result<Option<Option<String>>> {
    match value {
        None => Ok(None),
        Some(d) if d.is_empty() => Ok(Some(None)),
        Some(d) if rules::date(&d) => Ok(Some(Some(d))),
        Some(_) => Err(BAD),
    }
}
/// Dates in order; the database re-checks the combination with the stored values.
fn ordered(start: Option<&str>, due: Option<&str>) -> Result<()> {
    match (start, due) {
        (Some(s), Some(d)) if s > d => Err(BAD),
        _ => Ok(()),
    }
}
fn check_violation(e: bigit_db::Error) -> Status {
    if e.as_database_error()
        .is_some_and(|d| d.code().as_deref() == Some("23514"))
    {
        BAD
    } else {
        conflict_or_error(e)
    }
}

async fn create(
    a: Authorized,
    kind: &str,
    id: String,
    input: api::CreateMilestone,
) -> Result<Json<api::Milestone>> {
    let (owner, _) = target(&a, kind, &id, true).await?;
    let title = rules::title(&input.title).ok_or(BAD)?.to_owned();
    let text = description(input.description)?.unwrap_or_default();
    let start = date(input.start_date)?.flatten();
    let due = date(input.due_date)?.flatten();
    ordered(start.as_deref(), due.as_deref())?;
    let row = store::create(
        &a.pool,
        owner,
        &title,
        &text,
        start.as_deref(),
        due.as_deref(),
    )
    .await
    .map_err(check_violation)?;
    views(&a, vec![row]).await?.pop().map(Json).ok_or(ERROR)
}

async fn update(
    a: Authorized,
    kind: &str,
    id: String,
    milestone: i64,
    input: api::UpdateMilestone,
) -> Result<Json<api::Milestone>> {
    let (owner, _) = target(&a, kind, &id, true).await?;
    let title = input
        .title
        .map(|t| rules::title(&t).map(str::to_owned).ok_or(BAD))
        .transpose()?;
    let text = description(input.description)?;
    let start = date(input.start_date)?;
    let due = date(input.due_date)?;
    ordered(
        start.clone().flatten().as_deref(),
        due.clone().flatten().as_deref(),
    )?;
    let state = match input.state_event.as_deref() {
        None => None,
        Some("close") => Some("closed"),
        Some("activate") => Some("active"),
        Some(_) => return Err(BAD),
    };
    let changes = Changes {
        title: title.as_deref(),
        description: text.as_deref(),
        start_date: start.as_ref().map(|d| d.as_deref()),
        due_date: due.as_ref().map(|d| d.as_deref()),
        state,
    };
    let row = store::update(&a.pool, owner, milestone, &changes)
        .await
        .map_err(check_violation)?
        .ok_or(HIDDEN)?;
    views(&a, vec![row]).await?.pop().map(Json).ok_or(ERROR)
}

async fn remove(a: Authorized, kind: &str, id: String, milestone: i64) -> Result<Status> {
    let (owner, _) = target(&a, kind, &id, true).await?;
    if store::delete(&a.pool, owner, milestone)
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
async fn project_show(
    a: Authorized,
    Path((id, milestone)): Path<(String, i64)>,
) -> Result<Json<api::Milestone>> {
    show(a, "project", id, milestone).await
}
async fn group_show(
    a: Authorized,
    Path((id, milestone)): Path<(String, i64)>,
) -> Result<Json<api::Milestone>> {
    show(a, "group", id, milestone).await
}
async fn project_create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateMilestone>,
) -> Result<Json<api::Milestone>> {
    create(a, "project", id, input).await
}
async fn group_create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateMilestone>,
) -> Result<Json<api::Milestone>> {
    create(a, "group", id, input).await
}
async fn project_update(
    a: Authorized,
    Path((id, milestone)): Path<(String, i64)>,
    Json(input): Json<api::UpdateMilestone>,
) -> Result<Json<api::Milestone>> {
    update(a, "project", id, milestone, input).await
}
async fn group_update(
    a: Authorized,
    Path((id, milestone)): Path<(String, i64)>,
    Json(input): Json<api::UpdateMilestone>,
) -> Result<Json<api::Milestone>> {
    update(a, "group", id, milestone, input).await
}
async fn project_delete(
    a: Authorized,
    Path((id, milestone)): Path<(String, i64)>,
) -> Result<Status> {
    remove(a, "project", id, milestone).await
}
async fn group_delete(a: Authorized, Path((id, milestone)): Path<(String, i64)>) -> Result<Status> {
    remove(a, "group", id, milestone).await
}

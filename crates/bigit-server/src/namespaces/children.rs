//! A group's projects and subgroups (GitLab: the group overview's "Subgroups and
//! projects"; `GET /groups/:id/projects` and `GET /groups/:id/subgroups`). The group must
//! be visible (Guest+, or limited visibility through a membership inside it; 404
//! otherwise); the lists hold only what the caller can see, filtered in SQL.
use super::*;
use db::children::{self as list, ProjectFilter, ProjectOrder};

pub(super) fn register(mut app: Router) -> Router {
    app = api::group_projects(app, projects);
    api::group_subgroups(app, subgroups)
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ProjectParams {
    search: Option<String>,
    include_subgroups: Option<bool>,
    order_by: Option<String>,
    sort: Option<String>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SubgroupParams {
    search: Option<String>,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

/// GitLab's default: newest first; name sorts ascending unless asked otherwise.
fn order(order_by: Option<&str>, sort: Option<&str>) -> Result<ProjectOrder> {
    let by_name = match order_by {
        None | Some("created_at") => false,
        Some("name") => true,
        Some(_) => return Err(BAD),
    };
    let ascending = match sort {
        None => by_name,
        Some("asc") => true,
        Some("desc") => false,
        Some(_) => return Err(BAD),
    };
    Ok(match (by_name, ascending) {
        (true, true) => ProjectOrder::NameAsc,
        (true, false) => ProjectOrder::NameDesc,
        (false, true) => ProjectOrder::CreatedAsc,
        (false, false) => ProjectOrder::CreatedDesc,
    })
}

/// `per_page` (1-100, default 20) and a positive cursor.
fn bounds(cursor: Option<i64>, per_page: Option<i64>) -> Result<(Option<i64>, i64)> {
    let size = per_page.unwrap_or(20);
    if cursor.is_some_and(|c| c <= 0) || !(1..=100).contains(&size) {
        return Err(BAD);
    }
    Ok((cursor, size))
}

fn search(text: Option<&str>) -> Result<Option<String>> {
    text.map(crate::issues::contains_pattern).transpose()
}

async fn projects(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<ProjectParams>,
    uri: OriginalUri,
) -> Result<Response> {
    let group = a.visible_group(lookup(&id)?).await?;
    let order = order(p.order_by.as_deref(), p.sort.as_deref())?;
    let (after, size) = bounds(p.cursor, p.per_page)?;
    let pattern = search(p.search.as_deref())?;
    let filter = ProjectFilter {
        namespace_id: group.namespace_id,
        viewer: a.viewer,
        include_subgroups: p.include_subgroups.unwrap_or(false),
        search: pattern.as_deref(),
    };
    let rows = list::projects(&a.pool, &filter, order, after, size + 1)
        .await
        .map_err(|_| DB)?;
    let mut items: Vec<_> = rows.into_iter().map(project_json).collect();
    super::attach_members(&a.pool, "project", &mut items, |p| p.id, |p| &mut p.members).await?;
    crate::issues::paged(items, size, |p| p.id.to_string(), &uri)
}

async fn subgroups(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<SubgroupParams>,
    uri: OriginalUri,
) -> Result<Response> {
    let group = a.visible_group(lookup(&id)?).await?;
    let (after, size) = bounds(p.cursor, p.per_page)?;
    let pattern = search(p.search.as_deref())?;
    let rows = list::subgroups(
        &a.pool,
        &group,
        a.viewer,
        pattern.as_deref(),
        after,
        size + 1,
    )
    .await
    .map_err(|_| DB)?;
    let mut items: Vec<_> = rows.into_iter().map(group_json).collect();
    super::attach_members(&a.pool, "group", &mut items, |g| g.id, |g| &mut g.members).await?;
    crate::issues::paged(items, size, |g| g.id.to_string(), &uri)
}

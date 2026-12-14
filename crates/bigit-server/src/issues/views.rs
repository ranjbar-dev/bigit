//! Issue endpoints: list (filters, sorting, keyset pages), statistics, get, create,
//! update (including close/reopen) and bulk update.
use super::service::{self, Patch};
use super::*;
use axum::extract::{Path, Query};
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::issues(app, list);
    app = api::issue_statistics(app, statistics);
    app = api::group_issues(app, group_list);
    app = api::group_issue_statistics(app, group_statistics);
    app = api::create_issue(app, create);
    app = api::bulk_update_issues(app, bulk);
    app = api::issue(app, show);
    api::update_issue(app, update)
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct Params {
    pub(crate) state: Option<String>,
    pub(crate) labels: Option<String>,
    pub(crate) milestone: Option<String>,
    pub(crate) assignee_id: Option<String>,
    pub(crate) assignee_username: Option<String>,
    pub(crate) author_id: Option<i64>,
    pub(crate) author_username: Option<String>,
    pub(crate) search: Option<String>,
    pub(crate) confidential: Option<bool>,
    pub(crate) order_by: Option<String>,
    pub(crate) sort: Option<String>,
    pub(crate) cursor: Option<String>,
    pub(crate) per_page: Option<i64>,
}

/// Owned filter values; `None` from `build` means a username matched nobody.
pub(crate) struct Filters {
    state: Option<String>,
    pub(crate) confidential: Option<bool>,
    pub(crate) author_id: Option<i64>,
    pub(crate) assignee: db::Presence,
    pub(crate) assignee_id: Option<i64>,
    pub(crate) labels: Vec<String>,
    pub(crate) label_presence: db::Presence,
    pub(crate) milestone: db::Presence,
    pub(crate) milestone_title: Option<String>,
    pub(crate) search: Option<String>,
}

fn presence(value: &str) -> Option<db::Presence> {
    if value.eq_ignore_ascii_case("none") {
        Some(db::Presence::None)
    } else if value.eq_ignore_ascii_case("any") {
        Some(db::Presence::Any)
    } else {
        None
    }
}

pub(crate) async fn build(pool: &PgPool, p: &Params) -> Result<Option<Filters>> {
    let state = match p.state.as_deref() {
        None | Some("all") => None,
        Some(s @ ("opened" | "closed")) => Some(s.to_owned()),
        Some(_) => return Err(BAD),
    };
    let mut author_id = p.author_id;
    if author_id.is_some_and(|id| id <= 0) {
        return Err(BAD);
    }
    if let Some(name) = &p.author_username {
        if name.is_empty() || name.len() > 63 {
            return Err(BAD);
        }
        match db::user_id(pool, name).await.map_err(internal)? {
            Some(id) if author_id.is_none_or(|a| a == id) => author_id = Some(id),
            _ => return Ok(None),
        }
    }
    let (mut assignee, mut assignee_id) = (db::Presence::Ignore, None);
    if let Some(value) = &p.assignee_id {
        match presence(value) {
            Some(mode) => assignee = mode,
            None => assignee_id = Some(value.parse::<i64>().ok().filter(|v| *v > 0).ok_or(BAD)?),
        }
    }
    if let Some(name) = &p.assignee_username {
        if name.is_empty() || name.len() > 63 || assignee != db::Presence::Ignore {
            return Err(BAD);
        }
        match db::user_id(pool, name).await.map_err(internal)? {
            Some(id) if assignee_id.is_none_or(|a| a == id) => assignee_id = Some(id),
            _ => return Ok(None),
        }
    }
    let (mut labels, mut label_presence) = (Vec::new(), db::Presence::Ignore);
    if let Some(value) = &p.labels {
        match presence(value) {
            Some(mode) => label_presence = mode,
            None => {
                labels = service::label_list(Some(value.split(',').map(str::to_owned).collect()))?;
            }
        }
    }
    let (mut milestone, mut milestone_title) = (db::Presence::Ignore, None);
    if let Some(value) = &p.milestone {
        match presence(value) {
            Some(mode) => milestone = mode,
            None => milestone_title = Some(rules::title(value).ok_or(BAD)?.to_owned()),
        }
    }
    let search = p.search.as_deref().map(contains_pattern).transpose()?;
    Ok(Some(Filters {
        state,
        confidential: p.confidential,
        author_id,
        assignee,
        assignee_id,
        labels,
        label_presence,
        milestone,
        milestone_title,
        search,
    }))
}

fn filter<'a>(scope: &Scope, viewer: i64, f: &'a Filters) -> db::Filter<'a> {
    db::Filter {
        project_id: scope.id,
        namespace_id: scope.namespace_id,
        viewer,
        see_confidential: scope.level >= 20,
        state: f.state.as_deref(),
        confidential: f.confidential,
        author_id: f.author_id,
        assignee: f.assignee,
        assignee_id: f.assignee_id,
        labels: &f.labels,
        label_presence: f.label_presence,
        milestone: f.milestone,
        milestone_title: f.milestone_title.as_deref(),
        search: f.search.as_deref(),
    }
}

impl Filters {
    fn group(&self, namespace_id: i64, viewer: i64) -> bigit_db::group_lists::IssueFilter<'_> {
        bigit_db::group_lists::IssueFilter {
            namespace_id,
            viewer,
            state: self.state.as_deref(),
            confidential: self.confidential,
            author_id: self.author_id,
            assignee: self.assignee,
            assignee_id: self.assignee_id,
            labels: &self.labels,
            label_presence: self.label_presence,
            milestone: self.milestone,
            milestone_title: self.milestone_title.as_deref(),
            search: self.search.as_deref(),
        }
    }
}

fn order(p: &Params) -> Result<db::Order> {
    Ok(match (p.order_by.as_deref(), p.sort.as_deref()) {
        (None | Some("created_at"), None | Some("desc")) => db::Order::CreatedDesc,
        (None | Some("created_at"), Some("asc")) => db::Order::CreatedAsc,
        (Some("updated_at"), None | Some("desc")) => db::Order::UpdatedDesc,
        (Some("updated_at"), Some("asc")) => db::Order::UpdatedAsc,
        _ => return Err(BAD),
    })
}

/// Created order pages by iid (by id in group lists); updated order by
/// `(updated_key, id)` as `key-id`.
fn cursor(order: &db::Order, raw: Option<&str>) -> Result<Option<db::After>> {
    let Some(raw) = raw else { return Ok(None) };
    let parse = |s: &str| s.parse::<i64>().ok().filter(|v| *v >= 0).ok_or(BAD);
    Ok(Some(match order {
        db::Order::CreatedAsc | db::Order::CreatedDesc => db::After {
            key: parse(raw)?,
            id: 0,
        },
        _ => {
            let (key, id) = raw.split_once('-').ok_or(BAD)?;
            db::After {
                key: parse(key)?,
                id: parse(id)?,
            }
        }
    }))
}

async fn list(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
    uri: OriginalUri,
) -> Result<Response> {
    let scope = project(&a, &id, false, true).await?;
    let size = page_size(p.per_page)?;
    let order = order(&p)?;
    let after = cursor(&order, p.cursor.as_deref())?;
    let Some(filters) = build(&a.pool, &p).await? else {
        return Ok(Json(Vec::<api::Issue>::new()).into_response());
    };
    let by_update = matches!(order, db::Order::UpdatedAsc | db::Order::UpdatedDesc);
    let rows = db::list(
        &a.pool,
        &filter(&scope, a.viewer, &filters),
        order,
        after,
        size + 1,
    )
    .await
    .map_err(internal)?;
    let keys: HashMap<i64, String> = rows
        .iter()
        .map(|r| {
            let key = if by_update {
                format!("{}-{}", r.updated_key, r.id)
            } else {
                r.iid.to_string()
            };
            (r.id, key)
        })
        .collect();
    let views = issue_views(
        &a.pool,
        a.viewer,
        &Paths::one(scope.id, &scope.full_path),
        rows,
    )
    .await?;
    paged(
        views,
        size,
        |i| keys.get(&i.id).cloned().unwrap_or_default(),
        &uri,
    )
}

/// Issues of every project in the group and its subgroups that the viewer can read
/// (GitLab: `GET /groups/:id/issues`), confidential issues only where the viewer may
/// see them.
async fn group_list(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
    uri: OriginalUri,
) -> Result<Response> {
    let group = group(&a, &id).await?;
    let size = page_size(p.per_page)?;
    let order = order(&p)?;
    let after = cursor(&order, p.cursor.as_deref())?;
    let Some(filters) = build(&a.pool, &p).await? else {
        return Ok(Json(Vec::<api::Issue>::new()).into_response());
    };
    let by_update = matches!(order, db::Order::UpdatedAsc | db::Order::UpdatedDesc);
    let rows = bigit_db::group_lists::issues(
        &a.pool,
        &filters.group(group.namespace_id, a.viewer),
        order,
        after,
        size + 1,
    )
    .await
    .map_err(internal)?;
    let keys: HashMap<i64, String> = rows
        .iter()
        .map(|r| {
            let key = if by_update {
                format!("{}-{}", r.updated_key, r.id)
            } else {
                r.id.to_string()
            };
            (r.id, key)
        })
        .collect();
    let paths = Paths::load(&a.pool, rows.iter().map(|r| r.project_id).collect()).await?;
    let views = issue_views(&a.pool, a.viewer, &paths, rows).await?;
    paged(
        views,
        size,
        |i| keys.get(&i.id).cloned().unwrap_or_default(),
        &uri,
    )
}

/// Tab counts of the group issue list (GitLab: `GET /groups/:id/issues_statistics`), over
/// the same issues the group list shows the viewer.
async fn group_statistics(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
) -> Result<Json<api::IssueStatistics>> {
    if p.state.is_some()
        || p.order_by.is_some()
        || p.sort.is_some()
        || p.cursor.is_some()
        || p.per_page.is_some()
    {
        return Err(BAD);
    }
    let group = group(&a, &id).await?;
    let Some(filters) = build(&a.pool, &p).await? else {
        return Ok(Json(api::IssueStatistics {
            all: 0,
            opened: 0,
            closed: 0,
        }));
    };
    let stats = bigit_db::group_lists::issue_statistics(
        &a.pool,
        &filters.group(group.namespace_id, a.viewer),
    )
    .await
    .map_err(internal)?;
    Ok(Json(api::IssueStatistics {
        all: stats.opened + stats.closed,
        opened: stats.opened,
        closed: stats.closed,
    }))
}

async fn statistics(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
) -> Result<Json<api::IssueStatistics>> {
    if p.state.is_some()
        || p.order_by.is_some()
        || p.sort.is_some()
        || p.cursor.is_some()
        || p.per_page.is_some()
    {
        return Err(BAD);
    }
    let scope = project(&a, &id, false, true).await?;
    let Some(filters) = build(&a.pool, &p).await? else {
        return Ok(Json(api::IssueStatistics {
            all: 0,
            opened: 0,
            closed: 0,
        }));
    };
    let stats = db::statistics(&a.pool, &filter(&scope, a.viewer, &filters))
        .await
        .map_err(internal)?;
    Ok(Json(api::IssueStatistics {
        all: stats.opened + stats.closed,
        opened: stats.opened,
        closed: stats.closed,
    }))
}

async fn show(a: Authorized, Path((id, iid)): Path<(String, i64)>) -> Result<Json<api::Issue>> {
    let scope = project(&a, &id, false, true).await?;
    let (issue, _) = readable_issue(&a, &scope, iid).await?;
    issue_view(&a.pool, a.viewer, &scope, issue).await
}

fn markdown_text(value: Option<String>, allow_empty: bool) -> Result<Option<String>> {
    value
        .map(|d| rules::markdown(&d, allow_empty).then_some(d).ok_or(BAD))
        .transpose()
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateIssue>,
) -> Result<Json<api::Issue>> {
    let scope = project(&a, &id, true, true).await?;
    let title = rules::title(&input.title).ok_or(BAD)?.to_owned();
    a.limit(crate::namespaces::Bucket::Issue).await?;
    let description = markdown_text(input.description, true)?.unwrap_or_default();
    let metadata = input.labels.is_some()
        || input.assignee_ids.is_some()
        || input.milestone_id.is_some()
        || input.due_date.is_some();
    if metadata && !rules::can_admin_issues(scope.level) {
        return Err(DENIED);
    }
    if input.milestone_id.is_some_and(|m| m <= 0) {
        return Err(BAD);
    }
    let new = service::NewIssue {
        title,
        description,
        confidential: input.confidential.unwrap_or(false),
        labels: service::label_list(input.labels)?,
        assignees: service::assignee_list(input.assignee_ids)?.unwrap_or_default(),
        milestone: input.milestone_id,
        due_date: service::due_date(input.due_date)?.flatten(),
    };
    let iid = service::create(&a.pool, &scope, a.viewer, new).await?;
    let (issue, _) = readable_issue(&a, &scope, iid).await?;
    issue_view(&a.pool, a.viewer, &scope, issue).await
}

fn milestone(value: Option<i64>) -> Result<Option<Option<i64>>> {
    match value {
        None => Ok(None),
        Some(0) => Ok(Some(None)),
        Some(id) if id > 0 => Ok(Some(Some(id))),
        Some(_) => Err(BAD),
    }
}

async fn update(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::UpdateIssue>,
) -> Result<Json<api::Issue>> {
    let scope = project(&a, &id, true, true).await?;
    if input.labels.is_some() && (input.add_labels.is_some() || input.remove_labels.is_some()) {
        return Err(BAD);
    }
    let patch = Patch {
        title: input
            .title
            .map(|t| rules::title(&t).map(str::to_owned).ok_or(BAD))
            .transpose()?,
        description: markdown_text(input.description, true)?,
        confidential: input.confidential,
        closed: service::state_event(input.state_event.as_deref())?,
        labels: input
            .labels
            .map(|l| service::label_list(Some(l)))
            .transpose()?,
        add_labels: service::label_list(input.add_labels)?,
        remove_labels: service::label_list(input.remove_labels)?,
        assignees: service::assignee_list(input.assignee_ids)?,
        milestone: milestone(input.milestone_id)?,
        due_date: service::due_date(input.due_date)?,
    };
    let mut tx = a.pool.begin().await.map_err(internal)?;
    service::apply(&mut tx, &scope, a.viewer, iid, &patch)
        .await?
        .ok_or(HIDDEN)?;
    tx.commit().await.map_err(internal)?;
    let (issue, _) = readable_issue(&a, &scope, iid).await?;
    issue_view(&a.pool, a.viewer, &scope, issue).await
}

/// Reporter+ bulk edit of up to 100 issues in one transaction (GitLab's bulk update).
async fn bulk(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::BulkUpdateIssues>,
) -> Result<Json<api::BulkUpdated>> {
    let scope = project(&a, &id, true, true).await?;
    if !rules::can_admin_issues(scope.level) {
        return Err(DENIED);
    }
    let mut iids = input.iids;
    iids.sort_unstable();
    iids.dedup();
    if iids.is_empty() || iids.len() > rules::BULK_MAX || iids.iter().any(|i| *i <= 0) {
        return Err(BAD);
    }
    let patch = Patch {
        confidential: input.confidential,
        closed: service::state_event(input.state_event.as_deref())?,
        add_labels: service::label_list(input.add_labels)?,
        remove_labels: service::label_list(input.remove_labels)?,
        assignees: service::assignee_list(input.assignee_ids)?,
        milestone: milestone(input.milestone_id)?,
        ..Patch::default()
    };
    if !patch.touches_metadata() && patch.closed.is_none() && patch.confidential.is_none() {
        return Err(BAD);
    }
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let mut updated = Vec::with_capacity(iids.len());
    for iid in iids {
        if service::apply(&mut tx, &scope, a.viewer, iid, &patch)
            .await?
            .is_some()
        {
            updated.push(iid);
        }
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(api::BulkUpdated { iids: updated }))
}

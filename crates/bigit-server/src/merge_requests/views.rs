//! Merge request endpoints: list (filters, sorting, keyset pages), get, create and update
//! (including draft status, target branch, close and reopen).
use super::*;
use crate::issues::service::{assignee_list, label_list, state_event};
use axum::extract::{Path, Query};
use bigit_db::{
    PgConnection, issues as issue_db,
    notes::{self as notes_db, Noteable},
    notifications::Notice,
    todos::{self as todo_db, Origin},
};
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::merge_requests(app, list);
    app = api::merge_request_statistics(app, statistics);
    app = api::group_merge_requests(app, group_list);
    app = api::group_merge_request_statistics(app, group_statistics);
    app = api::create_merge_request(app, create);
    app = api::merge_request(app, show);
    api::update_merge_request(app, update)
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct Params {
    state: Option<String>,
    labels: Option<String>,
    milestone: Option<String>,
    author_id: Option<i64>,
    author_username: Option<String>,
    assignee_id: Option<String>,
    assignee_username: Option<String>,
    reviewer_id: Option<String>,
    reviewer_username: Option<String>,
    draft: Option<bool>,
    source_branch: Option<String>,
    target_branch: Option<String>,
    search: Option<String>,
    order_by: Option<String>,
    sort: Option<String>,
    pub(crate) cursor: Option<String>,
    pub(crate) per_page: Option<i64>,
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

fn person(value: Option<&str>) -> Result<(db::Presence, Option<i64>)> {
    match value {
        None => Ok((db::Presence::Ignore, None)),
        Some(v) => match presence(v) {
            Some(mode) => Ok((mode, None)),
            None => Ok((
                db::Presence::Ignore,
                Some(v.parse::<i64>().ok().filter(|id| *id > 0).ok_or(BAD)?),
            )),
        },
    }
}

fn branch_filter(value: &Option<String>) -> Result<Option<&str>> {
    value
        .as_deref()
        .map(|b| bigit_core::refs::valid(b, false).then_some(b).ok_or(BAD))
        .transpose()
}

/// Created order pages by iid; updated order by `(updated_key, id)` as `key-id`.
pub(crate) fn cursor(order: &db::Order, raw: Option<&str>) -> Result<Option<db::After>> {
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

/// Owned filter values shared by the project list, its statistics and the group list.
pub(crate) struct Filters {
    state: Option<&'static str>,
    author_id: Option<i64>,
    assignee: db::Presence,
    assignee_id: Option<i64>,
    reviewer: db::Presence,
    reviewer_id: Option<i64>,
    labels: Vec<String>,
    label_presence: db::Presence,
    milestone: db::Presence,
    milestone_title: Option<String>,
    draft: Option<bool>,
    source_branch: Option<String>,
    target_branch: Option<String>,
    search: Option<String>,
}

/// A username filter resolved to an id that must agree with an id filter; `None` when
/// it names nobody (or someone else than the id), so the result is empty.
async fn username(
    pool: &PgPool,
    name: Option<&str>,
    id: Option<i64>,
) -> Result<Option<Option<i64>>> {
    let Some(name) = name else {
        return Ok(Some(id));
    };
    if name.is_empty() || name.len() > 63 {
        return Err(BAD);
    }
    Ok(
        match issue_db::user_id(pool, name).await.map_err(internal)? {
            Some(found) if id.is_none_or(|x| x == found) => Some(Some(found)),
            _ => None,
        },
    )
}

/// Validate and resolve the filters; `Ok(None)` means a username matched nobody.
pub(crate) async fn build(pool: &PgPool, p: &Params) -> Result<Option<Filters>> {
    let state = match p.state.as_deref() {
        None | Some("all") => None,
        Some("opened") => Some("opened"),
        Some("closed") => Some("closed"),
        Some("merged") => Some("merged"),
        Some("locked") => Some("locked"),
        Some(_) => return Err(BAD),
    };
    if p.author_id.is_some_and(|id| id <= 0) {
        return Err(BAD);
    }
    let Some(author_id) = username(pool, p.author_username.as_deref(), p.author_id).await? else {
        return Ok(None);
    };
    let (assignee, assignee_id) = person(p.assignee_id.as_deref())?;
    if p.assignee_username.is_some() && assignee != db::Presence::Ignore {
        return Err(BAD);
    }
    let Some(assignee_id) = username(pool, p.assignee_username.as_deref(), assignee_id).await?
    else {
        return Ok(None);
    };
    let (reviewer, reviewer_id) = person(p.reviewer_id.as_deref())?;
    if p.reviewer_username.is_some() && reviewer != db::Presence::Ignore {
        return Err(BAD);
    }
    let Some(reviewer_id) = username(pool, p.reviewer_username.as_deref(), reviewer_id).await?
    else {
        return Ok(None);
    };
    let (mut labels, mut label_presence) = (Vec::new(), db::Presence::Ignore);
    if let Some(value) = &p.labels {
        match presence(value) {
            Some(mode) => label_presence = mode,
            None => labels = label_list(Some(value.split(',').map(str::to_owned).collect()))?,
        }
    }
    let (mut milestone, mut milestone_title) = (db::Presence::Ignore, None);
    if let Some(value) = &p.milestone {
        match presence(value) {
            Some(mode) => milestone = mode,
            None => milestone_title = Some(issue_rules::title(value).ok_or(BAD)?.to_owned()),
        }
    }
    let search = p
        .search
        .as_deref()
        .map(crate::issues::contains_pattern)
        .transpose()?;
    Ok(Some(Filters {
        state,
        author_id,
        assignee,
        assignee_id,
        reviewer,
        reviewer_id,
        labels,
        label_presence,
        milestone,
        milestone_title,
        draft: p.draft,
        source_branch: branch_filter(&p.source_branch)?.map(str::to_owned),
        target_branch: branch_filter(&p.target_branch)?.map(str::to_owned),
        search,
    }))
}

impl Filters {
    fn project<'a>(&'a self, project: &Project) -> db::Filter<'a> {
        db::Filter {
            project_id: project.id,
            namespace_id: project.namespace_id,
            state: self.state,
            author_id: self.author_id,
            assignee: self.assignee,
            assignee_id: self.assignee_id,
            reviewer: self.reviewer,
            reviewer_id: self.reviewer_id,
            labels: &self.labels,
            label_presence: self.label_presence,
            milestone: self.milestone,
            milestone_title: self.milestone_title.as_deref(),
            draft: self.draft,
            source_branch: self.source_branch.as_deref(),
            target_branch: self.target_branch.as_deref(),
            search: self.search.as_deref(),
        }
    }

    pub(crate) fn group<'a>(
        &'a self,
        namespace_id: i64,
        viewer: i64,
    ) -> bigit_db::group_lists::MrFilter<'a> {
        bigit_db::group_lists::MrFilter {
            namespace_id,
            viewer,
            state: self.state,
            author_id: self.author_id,
            assignee: self.assignee,
            assignee_id: self.assignee_id,
            reviewer: self.reviewer,
            reviewer_id: self.reviewer_id,
            labels: &self.labels,
            label_presence: self.label_presence,
            milestone: self.milestone,
            milestone_title: self.milestone_title.as_deref(),
            draft: self.draft,
            source_branch: self.source_branch.as_deref(),
            target_branch: self.target_branch.as_deref(),
            search: self.search.as_deref(),
        }
    }
}

/// `order_by` and `sort`, GitLab style.
pub(crate) fn order(p: &Params) -> Result<db::Order> {
    Ok(match (p.order_by.as_deref(), p.sort.as_deref()) {
        (None | Some("created_at"), None | Some("desc")) => db::Order::CreatedDesc,
        (None | Some("created_at"), Some("asc")) => db::Order::CreatedAsc,
        (Some("updated_at"), None | Some("desc")) => db::Order::UpdatedDesc,
        (Some("updated_at"), Some("asc")) => db::Order::UpdatedAsc,
        _ => return Err(BAD),
    })
}

async fn list(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
    uri: OriginalUri,
) -> Result<Response> {
    let project = project(&a, &id, false).await?;
    let size = page_size(p.per_page)?;
    let order = order(&p)?;
    let after = cursor(&order, p.cursor.as_deref())?;
    let Some(filters) = build(&a.pool, &p).await? else {
        return Ok(json_response(Vec::<api::MergeRequest>::new()));
    };
    let by_update = matches!(order, db::Order::UpdatedAsc | db::Order::UpdatedDesc);
    let rows = db::list(&a.pool, &filters.project(&project), order, after, size + 1)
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
    let views = mr_views(&a, &Paths::one(project.id, &project.full_path), rows).await?;
    paged(
        views,
        size,
        |m| keys.get(&m.id).cloned().unwrap_or_default(),
        &uri,
    )
}

/// Merge requests of every project in the group and its subgroups whose merge requests
/// the viewer can read (GitLab: `GET /groups/:id/merge_requests`).
async fn group_list(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
    uri: OriginalUri,
) -> Result<Response> {
    let group = crate::issues::group(&a, &id).await?;
    let size = page_size(p.per_page)?;
    let order = order(&p)?;
    let after = cursor(&order, p.cursor.as_deref())?;
    let Some(filters) = build(&a.pool, &p).await? else {
        return Ok(json_response(Vec::<api::MergeRequest>::new()));
    };
    let by_update = matches!(order, db::Order::UpdatedAsc | db::Order::UpdatedDesc);
    let rows = bigit_db::group_lists::merge_requests(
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
    let views = mr_views(&a, &paths, rows).await?;
    paged(
        views,
        size,
        |m| keys.get(&m.id).cloned().unwrap_or_default(),
        &uri,
    )
}

/// Tab counts of the group merge request list (GitLab:
/// `GET /groups/:id/merge_requests_statistics`), over the merge requests the group list
/// shows the viewer.
async fn group_statistics(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
) -> Result<Json<api::MergeRequestStatistics>> {
    if p.state.is_some()
        || p.order_by.is_some()
        || p.sort.is_some()
        || p.cursor.is_some()
        || p.per_page.is_some()
    {
        return Err(BAD);
    }
    let group = crate::issues::group(&a, &id).await?;
    let Some(filters) = build(&a.pool, &p).await? else {
        return Ok(Json(api::MergeRequestStatistics {
            all: 0,
            opened: 0,
            merged: 0,
            closed: 0,
        }));
    };
    let stats =
        bigit_db::group_lists::mr_statistics(&a.pool, &filters.group(group.namespace_id, a.viewer))
            .await
            .map_err(internal)?;
    Ok(Json(api::MergeRequestStatistics {
        all: stats.opened + stats.merged + stats.closed,
        opened: stats.opened,
        merged: stats.merged,
        closed: stats.closed,
    }))
}

/// Tab counts under the list's filters (GitLab: `merge_requests_statistics`), for the
/// merge requests the viewer can read.
async fn statistics(
    a: Authorized,
    Path(id): Path<String>,
    Query(p): Query<Params>,
) -> Result<Json<api::MergeRequestStatistics>> {
    if p.state.is_some()
        || p.order_by.is_some()
        || p.sort.is_some()
        || p.cursor.is_some()
        || p.per_page.is_some()
    {
        return Err(BAD);
    }
    let project = project(&a, &id, false).await?;
    let Some(filters) = build(&a.pool, &p).await? else {
        return Ok(Json(api::MergeRequestStatistics {
            all: 0,
            opened: 0,
            merged: 0,
            closed: 0,
        }));
    };
    let stats = db::statistics(&a.pool, &filters.project(&project))
        .await
        .map_err(internal)?;
    Ok(Json(api::MergeRequestStatistics {
        all: stats.opened + stats.merged + stats.closed,
        opened: stats.opened,
        merged: stats.merged,
        closed: stats.closed,
    }))
}

async fn show(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<api::MergeRequest>> {
    let p = project(&a, &id, false).await?;
    let row = readable(&a, &p, iid).await?;
    mr_view(&a, &p, row).await
}

fn markdown_text(value: Option<String>) -> Result<Option<String>> {
    value
        .map(|d| issue_rules::markdown(&d, true).then_some(d).ok_or(BAD))
        .transpose()
}

fn reviewer_list(ids: Option<Vec<i64>>) -> Result<Option<Vec<i64>>> {
    let list = assignee_list(ids)?;
    if list
        .as_ref()
        .is_some_and(|l| l.len() > rules::REVIEWERS_MAX)
    {
        return Err(BAD);
    }
    Ok(list)
}

/// Resolve label names to `(id, title)` in the given order. Unknown names are an error.
async fn resolve_labels(
    db: &mut PgConnection,
    p: &Project,
    names: &[String],
) -> Result<Vec<(i64, String)>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let found = issue_db::resolve_labels(db, p.id, p.namespace_id, names)
        .await
        .map_err(internal)?;
    names
        .iter()
        .map(|n| {
            found
                .iter()
                .find(|l| &l.name == n)
                .map(|l| (l.id, l.name.clone()))
                .ok_or(BAD)
        })
        .collect()
}

/// Users who can read the merge request, in the requested order; unknown ids are an error.
async fn eligible(db: &mut PgConnection, p: &Project, ids: &[i64]) -> Result<Vec<db::Named>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let found = db::eligible(db, p.id, p.namespace_id, ids)
        .await
        .map_err(internal)?;
    if found.len() != ids.len() {
        return Err(BAD);
    }
    Ok(ids
        .iter()
        .filter_map(|id| found.iter().find(|u| u.id == *id))
        .map(|u| db::Named {
            id: u.id,
            name: u.name.clone(),
        })
        .collect())
}

/// Source and target heads, the merge base and the commit count of a new version.
struct Heads {
    source: String,
    target: String,
    base: String,
    commits: i32,
}

async fn heads(project_id: i64, source: &str, target: &str) -> Result<Heads> {
    let (source_ref, target_ref) = (branch_ref(source), branch_ref(target));
    storage::run(move || {
        let resolve = |r: &str| match storage::resolve(project_id, r) {
            Err(HIDDEN) => Err(BAD),
            other => other,
        };
        let source = resolve(&source_ref)?;
        let target = resolve(&target_ref)?;
        let root = storage::root(project_id)?;
        let base = bigit_git::compare::merge_base(&root, &target, &source)
            .map_err(git_error)?
            .ok_or(UNPROCESSABLE)?;
        let commits =
            bigit_git::compare::count(&root, &base, &source, bigit_git::compare::MAX_COMMITS)
                .map_err(git_error)?;
        Ok(Heads {
            source,
            target,
            base,
            commits: i32::try_from(commits).unwrap_or(i32::MAX),
        })
    })
    .await
}

async fn create(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateMergeRequest>,
) -> Result<Json<api::MergeRequest>> {
    let p = project(&a, &id, true).await?;
    if !rules::can_create(p.level) {
        return Err(DENIED);
    }
    let raw_title = issue_rules::title(&input.title).ok_or(BAD)?;
    let title = match input.draft {
        Some(true) => rules::draft_title(raw_title),
        Some(false) => rules::ready_title(raw_title),
        None => raw_title.to_owned(),
    };
    issue_rules::title(&title).ok_or(BAD)?;
    let description = markdown_text(input.description)?.unwrap_or_default();
    let (source, target) = (input.source_branch, input.target_branch);
    if !bigit_core::refs::valid(&source, false)
        || !bigit_core::refs::valid(&target, false)
        || source == target
    {
        return Err(BAD);
    }
    if input.milestone_id.is_some_and(|m| m <= 0) {
        return Err(BAD);
    }
    let labels = label_list(input.labels)?;
    let assignees = assignee_list(input.assignee_ids)?.unwrap_or_default();
    let reviewers = reviewer_list(input.reviewer_ids)?.unwrap_or_default();
    let heads = heads(p.id, &source, &target).await?;
    if heads.base == heads.source {
        // Nothing to merge: the source has no commits the target lacks.
        return Err(UNPROCESSABLE);
    }
    let messages = commit_messages(p.id, heads.base.clone(), heads.source.clone()).await?;
    a.limit(Bucket::MergeRequest).await?;
    let squash = match p.squash_option.as_str() {
        "always" => true,
        "never" => false,
        "default_on" => input.squash.unwrap_or(true),
        _ => input.squash.unwrap_or(false),
    };
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let milestone = match input.milestone_id {
        Some(m) => Some(
            issue_db::milestone(&mut tx, p.id, p.namespace_id, m)
                .await
                .map_err(internal)?
                .ok_or(BAD)?
                .id,
        ),
        None => None,
    };
    let (mr, iid) = db::insert(
        &mut tx,
        &db::NewMergeRequest {
            project_id: p.id,
            author_id: a.viewer,
            title: &title,
            description: &description,
            source_branch: &source,
            target_branch: &target,
            draft: rules::is_draft(&title),
            head_sha: &heads.source,
            base_sha: &heads.base,
            squash,
            remove_source_branch: input
                .remove_source_branch
                .unwrap_or(p.remove_source_branch_default),
            milestone_id: milestone,
        },
    )
    .await
    .map_err(internal)?
    .ok_or(CONFLICT)?;
    db::add_version(
        &mut tx,
        mr,
        &heads.source,
        &heads.base,
        &heads.target,
        heads.commits,
    )
    .await
    .map_err(internal)?;
    let label_ids: Vec<i64> = resolve_labels(&mut tx, &p, &labels)
        .await?
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    issue_db::set_labels(&mut tx, "mr", mr, &label_ids)
        .await
        .map_err(internal)?;
    let assignee_ids: Vec<i64> = eligible(&mut tx, &p, &assignees)
        .await?
        .iter()
        .map(|u| u.id)
        .collect();
    db::set_assignees(&mut tx, mr, &assignee_ids)
        .await
        .map_err(internal)?;
    let reviewer_ids: Vec<i64> = eligible(&mut tx, &p, &reviewers)
        .await?
        .iter()
        .map(|u| u.id)
        .collect();
    db::set_reviewers(&mut tx, mr, &reviewer_ids)
        .await
        .map_err(internal)?;
    issue_db::event(
        &mut tx,
        a.viewer,
        p.id,
        "opened",
        "merge_request",
        mr,
        serde_json::json!({"iid":iid}),
    )
    .await
    .map_err(internal)?;
    let origin = Origin {
        author: a.viewer,
        project_id: p.id,
        target_type: "mr",
        target_id: mr,
        note_id: None,
    };
    todo_db::assigned(&mut tx, &origin, &assignee_ids)
        .await
        .map_err(internal)?;
    todo_db::review_requested(&mut tx, &origin, &reviewer_ids)
        .await
        .map_err(internal)?;
    let source_ref = crate::mentions::Source {
        kind: "mr",
        id: mr,
        iid,
        project_id: p.id,
        project_path: &p.full_path,
    };
    let mentioned =
        crate::mentions::record(&mut tx, &source_ref, a.viewer, None, &description, None).await?;
    crate::notify::queue(
        &mut tx,
        Notice {
            mentioned: &mentioned,
            assigned: &assignee_ids,
            reviewers: &reviewer_ids,
            ..super::notice("new_merge_request", a.viewer, p.id, mr)
        },
    )
    .await?;
    bigit_db::webhooks::emit_merge_request(
        &mut tx,
        mr,
        a.viewer,
        "open",
        &serde_json::json!({}),
        None,
    )
    .await
    .map_err(internal)?;
    let mut texts = vec![description.clone()];
    texts.extend(messages);
    let closing = closing_issue_ids(&mut tx, a.viewer, p.id, texts).await?;
    db::set_closing_issues(&mut tx, mr, &closing)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(conflict_or_error)?;
    if !rules::is_draft(&title) {
        crate::ai::auto_review(&a.pool, p.id, iid, a.viewer).await;
    }
    let row = readable(&a, &p, iid).await?;
    mr_view(&a, &p, row).await
}

/// A draft merge request opened by bigit-bot for an AI task.
pub(crate) struct Draft<'a> {
    pub project_id: i64,
    pub author: i64,
    pub title: &'a str,
    pub description: &'a str,
    pub source: &'a str,
    pub target: &'a str,
    pub labels: &'a [i64],
    pub closes: &'a [i64],
}

/// Opens a draft merge request in `db`'s transaction (AI tasks). Its text is never
/// scanned for mentions or closing references and nobody is notified; only the issues in
/// `closes` are linked. `None` when an open merge request for the branches exists.
pub(crate) async fn create_draft(
    db: &mut PgConnection,
    d: &Draft<'_>,
) -> Result<Option<(i64, i64)>> {
    let title = rules::draft_title(d.title);
    issue_rules::title(&title).ok_or(BAD)?;
    let heads = heads(d.project_id, d.source, d.target).await?;
    if heads.base == heads.source {
        return Err(UNPROCESSABLE);
    }
    let Some((mr, iid)) = db::insert(
        db,
        &db::NewMergeRequest {
            project_id: d.project_id,
            author_id: d.author,
            title: &title,
            description: d.description,
            source_branch: d.source,
            target_branch: d.target,
            draft: true,
            head_sha: &heads.source,
            base_sha: &heads.base,
            squash: false,
            remove_source_branch: true,
            milestone_id: None,
        },
    )
    .await
    .map_err(internal)?
    else {
        return Ok(None);
    };
    db::add_version(
        db,
        mr,
        &heads.source,
        &heads.base,
        &heads.target,
        heads.commits,
    )
    .await
    .map_err(internal)?;
    issue_db::set_labels(db, "mr", mr, d.labels)
        .await
        .map_err(internal)?;
    issue_db::event(
        db,
        d.author,
        d.project_id,
        "opened",
        "merge_request",
        mr,
        serde_json::json!({"iid":iid}),
    )
    .await
    .map_err(internal)?;
    bigit_db::webhooks::emit_merge_request(db, mr, d.author, "open", &serde_json::json!({}), None)
        .await
        .map_err(internal)?;
    db::set_closing_issues(db, mr, d.closes)
        .await
        .map_err(internal)?;
    Ok(Some((mr, iid)))
}

fn milestone_patch(value: Option<i64>) -> Result<Option<Option<i64>>> {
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
    Json(input): Json<api::UpdateMergeRequest>,
) -> Result<Json<api::MergeRequest>> {
    let p = project(&a, &id, true).await?;
    let current = readable(&a, &p, iid).await?;
    if input.labels.is_some() && (input.add_labels.is_some() || input.remove_labels.is_some()) {
        return Err(BAD);
    }
    let edits_fields = input.title.is_some()
        || input.description.is_some()
        || input.draft.is_some()
        || input.target_branch.is_some()
        || input.state_event.is_some()
        || input.squash.is_some()
        || input.remove_source_branch.is_some();
    let edits_metadata = input.labels.is_some()
        || input.add_labels.is_some()
        || input.remove_labels.is_some()
        || input.assignee_ids.is_some()
        || input.reviewer_ids.is_some()
        || input.milestone_id.is_some();
    if (edits_fields && !rules::can_update(p.level, current.author_id == a.viewer))
        || (edits_metadata && !rules::can_admin(p.level))
    {
        return Err(DENIED);
    }
    let new_title = input
        .title
        .map(|t: String| issue_rules::title(&t).map(str::to_owned).ok_or(BAD))
        .transpose()?;
    let new_description = markdown_text(input.description)?;
    let closed = state_event(input.state_event.as_deref())?;
    let labels = input.labels.map(|l| label_list(Some(l))).transpose()?;
    let add_labels = label_list(input.add_labels)?;
    let remove_labels = label_list(input.remove_labels)?;
    let assignees = assignee_list(input.assignee_ids)?;
    let reviewers = reviewer_list(input.reviewer_ids)?;
    let milestone = milestone_patch(input.milestone_id)?;
    let mut retarget = None;
    if let Some(t) = &input.target_branch {
        if !bigit_core::refs::valid(t, false) || *t == current.source_branch {
            return Err(BAD);
        }
        if *t != current.target_branch {
            // A new target is a new diff: the next version compares against it.
            retarget = Some(heads(p.id, &current.source_branch, t).await?);
        }
    }
    let description_changed = new_description
        .as_ref()
        .is_some_and(|d| *d != current.description);
    let messages = if description_changed {
        commit_messages(p.id, current.base_sha.clone(), current.head_sha.clone())
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut tx = a.pool.begin().await.map_err(internal)?;
    let m = db::lock(&mut tx, p.id, iid)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let open = m.state == "opened";
    let mut notes: Vec<(&str, String)> = Vec::new();
    let mut title = new_title.unwrap_or_else(|| m.title.clone());
    match input.draft {
        Some(true) => title = rules::draft_title(&title),
        Some(false) => title = rules::ready_title(&title),
        None => {}
    }
    issue_rules::title(&title).ok_or(BAD)?;
    let draft = rules::is_draft(&title);
    if title != m.title {
        if draft != m.draft && rules::ready_title(&title) == rules::ready_title(&m.title) {
            notes.push(("draft", rules::draft_note(draft).into()));
        } else {
            notes.push(("title", issue_rules::title_note(&m.title, &title)));
        }
    }
    let description = new_description.unwrap_or_else(|| m.description.clone());
    if description != m.description {
        notes.push(("description", issue_rules::DESCRIPTION_NOTE.into()));
    }
    let target_branch = input
        .target_branch
        .unwrap_or_else(|| m.target_branch.clone());
    if target_branch != m.target_branch {
        if !open {
            return Err(CONFLICT);
        }
        notes.push((
            "target_branch",
            rules::target_branch_note(&m.target_branch, &target_branch),
        ));
    }
    let milestone_id = match milestone {
        None => m.milestone_id,
        Some(None) => None,
        Some(Some(id)) => {
            let found = issue_db::milestone(&mut tx, p.id, p.namespace_id, id)
                .await
                .map_err(internal)?
                .ok_or(BAD)?;
            if Some(found.id) != m.milestone_id {
                notes.push(("milestone", issue_rules::milestone_note(Some(&found.name))));
            }
            Some(found.id)
        }
    };
    if milestone_id.is_none() && m.milestone_id.is_some() {
        notes.push(("milestone", issue_rules::milestone_note(None)));
    }
    let squash = match p.squash_option.as_str() {
        "always" => true,
        "never" => false,
        _ => input.squash.unwrap_or(m.squash),
    };
    let remove_source_branch = input.remove_source_branch.unwrap_or(m.remove_source_branch);
    db::write(
        &mut tx,
        m.id,
        &db::Fields {
            title: &title,
            description: &description,
            draft,
            target_branch: &target_branch,
            milestone_id,
            squash,
            remove_source_branch,
        },
    )
    .await
    .map_err(conflict_or_error)?;
    if let Some(h) = retarget.filter(|_| target_branch != m.target_branch) {
        db::add_version(&mut tx, m.id, &h.source, &h.base, &h.target, h.commits)
            .await
            .map_err(internal)?;
        db::set_head(&mut tx, m.id, &h.source, &h.base)
            .await
            .map_err(internal)?;
    }

    if labels.is_some() || !add_labels.is_empty() || !remove_labels.is_empty() {
        let current_labels: Vec<(i64, String)> = issue_db::current_labels(&mut tx, "mr", m.id)
            .await
            .map_err(internal)?
            .into_iter()
            .map(|l| (l.id, l.name))
            .collect();
        let resolved = resolve_labels(&mut tx, &p, labels.as_ref().unwrap_or(&add_labels)).await?;
        let finals = if labels.is_some() {
            issue_rules::apply_labels(&[], &resolved, &[])
        } else {
            let remove: Vec<i64> = current_labels
                .iter()
                .filter(|(_, t)| remove_labels.contains(t))
                .map(|(id, _)| *id)
                .collect();
            issue_rules::apply_labels(&current_labels, &resolved, &remove)
        };
        let mut names: HashMap<i64, String> = current_labels.iter().cloned().collect();
        names.extend(resolved);
        let added: Vec<&str> = finals
            .iter()
            .filter(|id| !current_labels.iter().any(|(c, _)| c == *id))
            .filter_map(|id| names.get(id).map(String::as_str))
            .collect();
        let removed: Vec<&str> = current_labels
            .iter()
            .filter(|(id, _)| !finals.contains(id))
            .map(|(_, t)| t.as_str())
            .collect();
        if let Some(text) = issue_rules::labels_note(&added, &removed) {
            issue_db::set_labels(&mut tx, "mr", m.id, &finals)
                .await
                .map_err(internal)?;
            notes.push(("label", text));
        }
    }
    let mut new_assignees = Vec::new();
    // `(now, before)` when the assignees or reviewers changed.
    let mut reassigned: Option<(Vec<i64>, Vec<i64>)> = None;
    let mut rerequested: Option<Vec<i64>> = None;
    if let Some(ids) = &assignees {
        let before = db::current_assignees(&mut tx, m.id)
            .await
            .map_err(internal)?;
        let wanted = eligible(&mut tx, &p, ids).await?;
        let added: Vec<&db::Named> = wanted
            .iter()
            .filter(|w| !before.iter().any(|b| b.id == w.id))
            .collect();
        let removed: Vec<&str> = before
            .iter()
            .filter(|b| !wanted.iter().any(|w| w.id == b.id))
            .map(|b| b.name.as_str())
            .collect();
        let added_names: Vec<&str> = added.iter().map(|u| u.name.as_str()).collect();
        if let Some(text) = issue_rules::assignees_note(&added_names, &removed) {
            let ids: Vec<i64> = wanted.iter().map(|w| w.id).collect();
            db::set_assignees(&mut tx, m.id, &ids)
                .await
                .map_err(internal)?;
            new_assignees = added.iter().map(|u| u.id).collect();
            reassigned = Some((ids, before.iter().map(|b| b.id).collect()));
            notes.push(("assignee", text));
        }
    }
    let mut new_reviewers = Vec::new();
    if let Some(ids) = &reviewers {
        let before = db::current_reviewers(&mut tx, m.id)
            .await
            .map_err(internal)?;
        let wanted = eligible(&mut tx, &p, ids).await?;
        let added: Vec<&db::Named> = wanted
            .iter()
            .filter(|w| !before.iter().any(|b| b.id == w.id))
            .collect();
        let removed: Vec<&str> = before
            .iter()
            .filter(|b| !wanted.iter().any(|w| w.id == b.id))
            .map(|b| b.name.as_str())
            .collect();
        let added_names: Vec<&str> = added.iter().map(|u| u.name.as_str()).collect();
        if let Some(text) = rules::reviewers_note(&added_names, &removed) {
            let ids: Vec<i64> = wanted.iter().map(|w| w.id).collect();
            db::set_reviewers(&mut tx, m.id, &ids)
                .await
                .map_err(internal)?;
            new_reviewers = added.iter().map(|u| u.id).collect();
            rerequested = Some(before.iter().map(|b| b.id).collect());
            notes.push(("reviewer", text));
        }
    }
    let mut state_change = None;
    if let Some(close) = closed {
        if close == (m.state == "closed") {
            // Already in the requested state.
        } else if !db::set_closed(&mut tx, m.id, a.viewer, close)
            .await
            .map_err(conflict_or_error)?
        {
            return Err(CONFLICT);
        } else {
            let action = if close { "closed" } else { "reopened" };
            notes.push((action, action.into()));
            state_change = Some(action);
        }
    }

    let target = Noteable {
        project_id: p.id,
        kind: "mr",
        id: m.id,
    };
    for (action, body) in &notes {
        notes_db::system(&mut tx, &target, a.viewer, action, body)
            .await
            .map_err(internal)?;
    }
    if let Some(action) = state_change {
        issue_db::event(
            &mut tx,
            a.viewer,
            p.id,
            action,
            "merge_request",
            m.id,
            serde_json::json!({"iid":iid}),
        )
        .await
        .map_err(internal)?;
        if action == "closed" {
            todo_db::resolve_all(&mut tx, "mr", m.id)
                .await
                .map_err(internal)?;
        }
    }
    let origin = Origin {
        author: a.viewer,
        project_id: p.id,
        target_type: "mr",
        target_id: m.id,
        note_id: None,
    };
    if !notes.is_empty() {
        todo_db::resolve_for(&mut tx, a.viewer, "mr", m.id)
            .await
            .map_err(internal)?;
    }
    todo_db::assigned(&mut tx, &origin, &new_assignees)
        .await
        .map_err(internal)?;
    todo_db::review_requested(&mut tx, &origin, &new_reviewers)
        .await
        .map_err(internal)?;
    let base = super::notice("", a.viewer, p.id, m.id);
    if let Some(action) = state_change {
        let action = if action == "closed" {
            "close"
        } else {
            "reopen"
        };
        crate::notify::queue(&mut tx, Notice { action, ..base }).await?;
    }
    if let Some((now, before)) = &reassigned {
        let n = Notice {
            action: "reassign",
            assigned: now,
            previous: before,
            ..base
        };
        crate::notify::queue(&mut tx, n).await?;
    }
    if let Some(before) = &rerequested
        && !new_reviewers.is_empty()
    {
        let n = Notice {
            action: "review_requested",
            reviewers: &new_reviewers,
            previous: before,
            ..base
        };
        crate::notify::queue(&mut tx, n).await?;
    }
    if description_changed {
        let source = crate::mentions::Source {
            kind: "mr",
            id: m.id,
            iid,
            project_id: p.id,
            project_path: &p.full_path,
        };
        let mentioned = crate::mentions::record(
            &mut tx,
            &source,
            a.viewer,
            None,
            &description,
            Some(&m.description),
        )
        .await?;
        if !mentioned.is_empty() {
            let n = Notice {
                action: "new_mentions",
                mentioned: &mentioned,
                ..base
            };
            crate::notify::queue(&mut tx, n).await?;
        }
        let mut texts = vec![description.clone()];
        texts.extend(messages);
        let closing = closing_issue_ids(&mut tx, a.viewer, p.id, texts).await?;
        db::set_closing_issues(&mut tx, m.id, &closing)
            .await
            .map_err(internal)?;
    }
    if !notes.is_empty() {
        let mut changes = serde_json::Map::new();
        let mut change = |key: &str, previous: serde_json::Value, current: serde_json::Value| {
            if previous != current {
                changes.insert(
                    key.into(),
                    serde_json::json!({"previous": previous, "current": current}),
                );
            }
        };
        change("title", m.title.as_str().into(), title.as_str().into());
        change(
            "description",
            m.description.as_str().into(),
            description.as_str().into(),
        );
        change(
            "target_branch",
            m.target_branch.as_str().into(),
            target_branch.as_str().into(),
        );
        change("milestone_id", m.milestone_id.into(), milestone_id.into());
        change("draft", m.draft.into(), draft.into());
        let action = match state_change {
            Some("closed") => "close",
            Some(_) => "reopen",
            None => "update",
        };
        bigit_db::webhooks::emit_merge_request(
            &mut tx,
            m.id,
            a.viewer,
            action,
            &changes.into(),
            None,
        )
        .await
        .map_err(internal)?;
    }
    tx.commit().await.map_err(conflict_or_error)?;
    if m.draft && !draft && open {
        crate::ai::auto_review(&a.pool, p.id, iid, a.viewer).await;
    }
    let row = readable(&a, &p, iid).await?;
    mr_view(&a, &p, row).await
}

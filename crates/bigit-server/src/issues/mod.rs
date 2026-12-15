//! Issues, labels, milestones, discussions and notes, reactions and to-dos (M3).
//! Every handler takes the `Authorized` policy extractor (session with CSRF, or a PAT with
//! `read_api`/`api`), then resolves the project or group through `bigit_core::issues`
//! rules. Anything the viewer may not see is 404; visible but not permitted is 403.
use crate::namespaces::{Authorized, lookup};
use axum::{
    Json,
    extract::OriginalUri,
    http::{HeaderMap, HeaderValue, StatusCode as Status},
    response::{IntoResponse, Response},
};
use bigit_core::issues as rules;
use bigit_core::policy::GroupView;
use bigit_db::{
    PgPool,
    issues::{self as db, Scope},
    namespaces::{self as ns, Lookup},
};
use bigit_server::planning::{self as api, UserRef};
use std::collections::HashMap;

pub(crate) mod editing;
mod labels;
pub(crate) mod milestones;
pub(crate) mod notes;
pub(crate) mod service;
#[cfg(test)]
pub(crate) mod tests;
mod todos;
mod users;
pub(crate) mod views;

pub fn register(mut app: axum::Router) -> axum::Router {
    app = views::register(app);
    app = notes::register(app);
    app = labels::register(app);
    app = milestones::register(app);
    app = editing::register(app);
    app = users::register(app);
    todos::register(app)
}

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const DENIED: Status = Status::FORBIDDEN;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

pub(crate) fn internal<E>(_: E) -> Status {
    ERROR
}
fn conflict_or_error(e: bigit_db::Error) -> Status {
    if ns::is_conflict(&e) {
        Status::CONFLICT
    } else {
        ERROR
    }
}

/// Resolve a project the viewer can read. `write` refuses archived projects with 409.
/// `need_issues` also hides projects whose issue tracker is disabled.
pub(crate) async fn project(
    a: &Authorized,
    id: &str,
    write: bool,
    need_issues: bool,
) -> Result<Scope> {
    let (key_id, key_path) = match lookup(id)? {
        Lookup::Id(id) => (Some(id), None),
        Lookup::Path(path) => (None, Some(path)),
        Lookup::Namespace(_) => return Err(HIDDEN),
    };
    let scope = db::scope(&a.pool, a.viewer, key_id, key_path)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !rules::can_read_issues(scope.level, scope.visibility == "internal")
        || (need_issues && !scope.issues_enabled)
    {
        return Err(HIDDEN);
    }
    if write && scope.archived {
        return Err(Status::CONFLICT);
    }
    Ok(scope)
}

/// Resolve a group the viewer can see: Guest+, or limited visibility through a direct
/// membership inside it (GitLab `read_group`, which brings `read_label`,
/// `read_milestone`, `read_issue_board` and `read_group_member`). Callers that change
/// anything check `group.level` (0 for limited viewers, so 403); the issue, merge request,
/// board and milestone progress queries filter every row by the viewer's project access.
pub(crate) async fn group(a: &Authorized, id: &str) -> Result<ns::Group> {
    let group = ns::group(&a.pool, a.viewer, lookup(id)?)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !GroupView::of(group.level, group.limited).can_read() {
        return Err(HIDDEN);
    }
    Ok(group)
}

/// An issue the viewer can read, and whether the viewer is its author or an assignee.
pub(crate) async fn readable_issue(
    a: &Authorized,
    scope: &Scope,
    iid: i64,
) -> Result<(db::Issue, bool)> {
    let (issue, involved) = db::get(&a.pool, scope.id, iid, a.viewer)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !rules::can_read_issue(
        scope.level,
        scope.visibility == "internal",
        issue.confidential,
        involved,
    ) {
        return Err(HIDDEN);
    }
    Ok((issue, involved))
}

// ---------------------------------------------------------------------------------------
// Keyset pagination with Link and X-Next-Cursor headers that keep the other filters.

pub(crate) fn page_size(per_page: Option<i64>) -> Result<i64> {
    let size = per_page.unwrap_or(20);
    (1..=100).contains(&size).then_some(size).ok_or(BAD)
}

pub(crate) fn paged<T: serde::Serialize>(
    mut rows: Vec<T>,
    size: i64,
    cursor: impl FnOnce(&T) -> String,
    uri: &OriginalUri,
) -> Result<Response> {
    let mut headers = HeaderMap::new();
    if rows.len() > size as usize {
        rows.truncate(size as usize);
        let next = cursor(rows.last().ok_or(ERROR)?);
        let mut query: Vec<&str> = uri
            .0
            .query()
            .unwrap_or("")
            .split('&')
            .filter(|p| !p.is_empty() && !p.starts_with("cursor=") && !p.starts_with("per_page="))
            .collect();
        let tail = format!("per_page={size}&cursor={next}");
        query.push(&tail);
        let link = format!("<{}?{}>; rel=\"next\"", uri.0.path(), query.join("&"));
        headers.insert(
            "x-next-cursor",
            HeaderValue::from_str(&next).map_err(internal)?,
        );
        headers.insert("link", HeaderValue::from_str(&link).map_err(|_| BAD)?);
    }
    Ok((headers, Json(rows)).into_response())
}

/// An ILIKE pattern matching `text` anywhere, with wildcards escaped.
pub(crate) fn contains_pattern(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 255 || text.contains('\0') {
        return Err(BAD);
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('%');
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Response assembly. Related rows are fetched once per response, never per item.

pub(crate) struct Users(HashMap<i64, UserRef>);
impl Users {
    pub(crate) async fn load(pool: &PgPool, mut ids: Vec<i64>) -> Result<Self> {
        ids.sort_unstable();
        ids.dedup();
        let rows = db::users(pool, &ids).await.map_err(internal)?;
        Ok(Self(
            rows.into_iter()
                .map(|u| {
                    (
                        u.id,
                        UserRef {
                            id: u.id,
                            username: u.username,
                            name: u.name,
                            avatar_path: u.avatar_path,
                            is_bot: u.is_bot,
                        },
                    )
                })
                .collect(),
        ))
    }
    pub(crate) fn get(&self, id: i64) -> Result<UserRef> {
        self.0.get(&id).cloned().ok_or(ERROR)
    }
}

pub(crate) fn label_json(l: db::LabelLink) -> api::Label {
    api::Label {
        text_color: rules::label_text_color(&l.color).into(),
        id: l.id,
        name: l.title,
        color: l.color,
        description: l.description,
        project_id: l.project_id,
        group_id: l.group_id,
    }
}

/// Reaction summaries for a page of targets of one kind, in one query.
pub(crate) async fn awards(
    pool: &PgPool,
    kind: &str,
    ids: &[i64],
    viewer: i64,
) -> Result<HashMap<i64, Vec<api::AwardEmoji>>> {
    let rows = bigit_db::notes::award_summaries(pool, kind, ids, viewer)
        .await
        .map_err(internal)?;
    let mut map: HashMap<i64, Vec<api::AwardEmoji>> = HashMap::new();
    for r in rows {
        map.entry(r.target_id).or_default().push(api::AwardEmoji {
            name: r.emoji,
            count: r.count,
            user_reacted: r.user_reacted,
        });
    }
    Ok(map)
}

/// Full paths of the projects a page of issues or merge requests belongs to.
pub(crate) struct Paths(HashMap<i64, String>);
impl Paths {
    pub(crate) fn one(id: i64, full_path: &str) -> Self {
        Self(HashMap::from([(id, full_path.to_owned())]))
    }
    /// The projects of a group list page, in one query.
    pub(crate) async fn load(pool: &PgPool, mut ids: Vec<i64>) -> Result<Self> {
        ids.sort_unstable();
        ids.dedup();
        Ok(Self(
            bigit_db::group_lists::project_paths(pool, &ids)
                .await
                .map_err(internal)?
                .into_iter()
                .map(|p| (p.id, p.full_path))
                .collect(),
        ))
    }
    pub(crate) fn get(&self, id: i64) -> Result<&str> {
        self.0.get(&id).map(String::as_str).ok_or(ERROR)
    }
}

/// Render Markdown documents that belong to (possibly) different projects, in order:
/// one batch per project, so relative references resolve against their own project.
/// A project page is one batch; a group page has at most one batch per project on it.
pub(crate) async fn render_in_projects(
    pool: &PgPool,
    viewer: i64,
    paths: &Paths,
    documents: Vec<(i64, String)>,
) -> Result<Vec<String>> {
    let mut batches: Vec<(i64, Vec<usize>, Vec<String>)> = Vec::new();
    for (index, (project, text)) in documents.into_iter().enumerate() {
        match batches.iter_mut().find(|b| b.0 == project) {
            Some(batch) => {
                batch.1.push(index);
                batch.2.push(text);
            }
            None => batches.push((project, vec![index], vec![text])),
        }
    }
    let total = batches.iter().map(|b| b.1.len()).sum();
    let rendered = futures_util::future::try_join_all(batches.into_iter().map(
        |(project, indices, texts)| async move {
            let ctx = crate::markdown::Context {
                viewer,
                project: Some((project, paths.get(project)?)),
            };
            let html = crate::markdown::render(pool, &ctx, texts).await?;
            Ok::<_, Status>((indices, html))
        },
    ))
    .await?;
    let mut out = vec![String::new(); total];
    for (indices, html) in rendered {
        for (index, text) in indices.into_iter().zip(html) {
            out[index] = text;
        }
    }
    Ok(out)
}

/// Build full issue payloads for a page with a constant number of queries (and one
/// Markdown batch per project on the page).
pub(crate) async fn issue_views(
    pool: &PgPool,
    viewer: i64,
    paths: &Paths,
    rows: Vec<db::Issue>,
) -> Result<Vec<api::Issue>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = rows.iter().map(|i| i.id).collect();
    let milestone_ids: Vec<i64> = rows.iter().filter_map(|i| i.milestone_id).collect();
    let (assignees, labels, notes, votes, milestones) = tokio::try_join!(
        db::assignees(pool, &ids),
        db::labels(pool, "issue", &ids),
        db::note_counts(pool, "issue", &ids),
        db::votes(pool, "issue", &ids),
        milestones::refs(pool, &milestone_ids),
    )
    .map_err(internal)?;
    let mut award_map = awards(pool, "issue", &ids, viewer).await?;
    let mut people: Vec<i64> = assignees.iter().map(|a| a.user_id).collect();
    people.extend(rows.iter().map(|i| i.author_id));
    people.extend(rows.iter().filter_map(|i| i.closed_by_id));
    let users = Users::load(pool, people).await?;
    let mut by_issue: HashMap<i64, Vec<UserRef>> = HashMap::new();
    for a in assignees {
        by_issue
            .entry(a.issue_id)
            .or_default()
            .push(users.get(a.user_id)?);
    }
    let mut label_map: HashMap<i64, Vec<api::Label>> = HashMap::new();
    for l in labels {
        label_map
            .entry(l.target_id)
            .or_default()
            .push(label_json(l));
    }
    let notes: HashMap<i64, i64> = notes.into_iter().map(|c| (c.id, c.count)).collect();
    let votes: HashMap<i64, (i64, i64)> = votes
        .into_iter()
        .map(|v| (v.id, (v.upvotes, v.downvotes)))
        .collect();
    let html = render_in_projects(
        pool,
        viewer,
        paths,
        rows.iter()
            .map(|i| (i.project_id, i.description.clone()))
            .collect(),
    )
    .await?;
    rows.into_iter()
        .zip(html)
        .map(|(i, description_html)| {
            let (upvotes, downvotes) = votes.get(&i.id).copied().unwrap_or((0, 0));
            Ok(api::Issue {
                author: users.get(i.author_id)?,
                closed_by: i.closed_by_id.map(|id| users.get(id)).transpose()?,
                assignees: by_issue.remove(&i.id).unwrap_or_default(),
                labels: label_map.remove(&i.id).unwrap_or_default(),
                milestone: i.milestone_id.and_then(|m| milestones.get(&m).cloned()),
                user_notes_count: notes.get(&i.id).copied().unwrap_or(0),
                upvotes,
                downvotes,
                award_emoji: award_map.remove(&i.id).unwrap_or_default(),
                references: api::IssueReferences {
                    short: format!("#{}", i.iid),
                    full: format!("{}#{}", paths.get(i.project_id)?, i.iid),
                },
                id: i.id,
                iid: i.iid,
                project_id: i.project_id,
                title: i.title,
                description: i.description,
                description_html,
                state: i.state,
                confidential: i.confidential,
                due_date: i.due_date,
                created_at: i.created_at,
                updated_at: i.updated_at,
                closed_at: i.closed_at,
            })
        })
        .collect()
}

pub(crate) async fn issue_view(
    pool: &PgPool,
    viewer: i64,
    scope: &Scope,
    row: db::Issue,
) -> Result<Json<api::Issue>> {
    issue_views(
        pool,
        viewer,
        &Paths::one(scope.id, &scope.full_path),
        vec![row],
    )
    .await?
    .pop()
    .map(Json)
    .ok_or(ERROR)
}

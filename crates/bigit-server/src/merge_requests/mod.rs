//! Merge requests (M3). Every handler takes the `Authorized` policy extractor (session
//! with CSRF, or a PAT with `read_api`/`api`) and then resolves the project through
//! `bigit_core::merge_requests` rules: merge requests are readable by Reporter+ members
//! (or any signed-in user of an internal project) while merge requests are enabled.
//! Anything the viewer may not see is 404; visible but not permitted is 403.
//!
//! Git work (diffs, conflict checks, merges, rebases, suggestions, position tracing) runs
//! on the repository pool (`refs::storage::run`), never on the async runtime. Every ref
//! BiGit moves goes through `refs::apply`: protected-ref policy for that single update,
//! compare-and-swap update, then post-receive bookkeeping.
use crate::issues::{Paths, Users, label_json, page_size, paged};
use crate::namespaces::{Authorized, Bucket, lookup};
use crate::refs::storage;
use axum::{
    Json,
    extract::OriginalUri,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use bigit_core::{issues as issue_rules, merge_requests as rules};
use bigit_db::{
    PgPool,
    merge_requests::{self as db, MergeRequest as Row, Project},
    namespaces::Lookup,
};
use bigit_server::{
    code_review as api,
    planning::{self as plan, UserRef},
};
use std::collections::HashMap;

mod diffs;
mod discussions;
pub(crate) mod merge;
pub(crate) mod refresh;
mod suggestions;
mod tasks;
#[cfg(test)]
mod tests;
mod views;

pub(crate) use discussions::place_at;
pub(crate) use views::{Draft, create_draft};

pub fn register(mut app: axum::Router) -> axum::Router {
    app = views::register(app);
    app = diffs::register(app);
    app = discussions::register(app);
    app = merge::register(app);
    app = tasks::register(app);
    suggestions::register(app)
}

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const HIDDEN: Status = Status::NOT_FOUND;
const DENIED: Status = Status::FORBIDDEN;
const CONFLICT: Status = Status::CONFLICT;
const UNPROCESSABLE: Status = Status::UNPROCESSABLE_ENTITY;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

fn internal<E>(_: E) -> Status {
    ERROR
}

fn conflict_or_error(e: bigit_db::Error) -> Status {
    if bigit_db::namespaces::is_conflict(&e) {
        CONFLICT
    } else {
        ERROR
    }
}

/// One HTTP outcome per Git error (see `bigit_git::Error`).
fn git_error(e: bigit_git::Error) -> Status {
    use bigit_git::Error as E;
    match e {
        E::NotFound => HIDDEN,
        E::Invalid | E::Exists | E::Unchanged => BAD,
        E::Limit | E::AlreadyMerged | E::NotFastForward | E::Unrelated => UNPROCESSABLE,
        E::Stale | E::Outdated | E::Conflict { .. } => CONFLICT,
        E::Timeout => Status::SERVICE_UNAVAILABLE,
        E::Storage | E::Io(_) => ERROR,
    }
}

/// Resolve a project whose merge requests the viewer can read. `write` refuses archived
/// projects with 409.
pub(crate) async fn project(a: &Authorized, id: &str, write: bool) -> Result<Project> {
    let (key_id, key_path) = match lookup(id)? {
        Lookup::Id(id) => (Some(id), None),
        Lookup::Path(path) => (None, Some(path)),
        Lookup::Namespace(_) => return Err(HIDDEN),
    };
    let p = db::scope(&a.pool, a.viewer, key_id, key_path)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !rules::can_read(p.level, p.visibility == "internal") || !p.mrs_enabled {
        return Err(HIDDEN);
    }
    if write && p.archived {
        return Err(CONFLICT);
    }
    Ok(p)
}

/// A notification about merge request `id`, written by `actor`, with no users named.
pub(crate) fn notice<'a>(
    action: &'a str,
    actor: i64,
    project_id: i64,
    id: i64,
) -> bigit_db::notifications::Notice<'a> {
    bigit_db::notifications::Notice {
        action,
        actor,
        project_id,
        target_type: "mr",
        target_id: id,
        note_id: None,
        mentioned: &[],
        assigned: &[],
        reviewers: &[],
        previous: &[],
    }
}

pub(crate) async fn readable(a: &Authorized, p: &Project, iid: i64) -> Result<Row> {
    db::get(&a.pool, p.id, iid)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)
}

fn is_open(row: &Row) -> bool {
    matches!(row.state.as_str(), "opened" | "locked")
}

fn branch_ref(name: &str) -> String {
    format!("refs/heads/{name}")
}

/// Current head of a branch, or `None` when it does not exist.
async fn branch_head(project_id: i64, branch: &str) -> Result<Option<String>> {
    if !bigit_core::refs::valid(branch, false) {
        return Ok(None);
    }
    let reference = branch_ref(branch);
    match storage::run(move || storage::resolve(project_id, &reference)).await {
        Ok(sha) => Ok(Some(sha)),
        Err(HIDDEN) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Commit identities (name, primary email) of users.
async fn identities(
    pool: &PgPool,
    ids: &[i64],
) -> Result<HashMap<i64, bigit_git::merge::Identity>> {
    Ok(db::identities(pool, ids)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|u| (u.id, bigit_git::merge::Identity::now(u.name, u.email)))
        .collect())
}

/// The highest approval requirement and whether code-owner approval is required, over
/// the rules protecting `branch`, with their merge access levels.
struct Protection {
    approvals_required: i64,
    code_owner: bool,
    merge_levels: Vec<i16>,
}

async fn protection(pool: &PgPool, project_id: i64, branch: &str) -> Result<Protection> {
    let rules = bigit_db::git::rules(pool, project_id, 0, None)
        .await
        .map_err(internal)?;
    let matching: Vec<_> = rules
        .iter()
        .filter(|r| r.kind == "branch" && bigit_core::refs::matches(&r.pattern, branch))
        .collect();
    Ok(Protection {
        approvals_required: matching
            .iter()
            .map(|r| i64::from(r.required_approvals))
            .max()
            .unwrap_or(0),
        code_owner: matching.iter().any(|r| r.code_owner_approval),
        merge_levels: matching.iter().map(|r| r.merge_access_level).collect(),
    })
}

fn references(full_path: &str, iid: i64) -> plan::IssueReferences {
    plan::IssueReferences {
        short: format!("!{iid}"),
        full: format!("{full_path}!{iid}"),
    }
}

/// Build full merge request payloads for a page with a constant number of queries (and
/// one Markdown batch per project on the page).
pub(crate) async fn mr_views(
    a: &Authorized,
    paths: &Paths,
    rows: Vec<Row>,
) -> Result<Vec<api::MergeRequest>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let pool = &a.pool;
    let ids: Vec<i64> = rows.iter().map(|m| m.id).collect();
    let milestone_ids: Vec<i64> = rows.iter().filter_map(|m| m.milestone_id).collect();
    let (assignees, reviewers, labels, notes, votes, threads, versions) = tokio::try_join!(
        db::assignees(pool, &ids),
        db::reviewers(pool, &ids),
        bigit_db::issues::labels(pool, "mr", &ids),
        bigit_db::issues::note_counts(pool, "mr", &ids),
        bigit_db::issues::votes(pool, "mr", &ids),
        db::thread_counts(pool, &ids),
        db::latest_versions(pool, &ids),
    )
    .map_err(internal)?;
    let (auto, heads) =
        tokio::try_join!(db::auto_merge(pool, &ids), db::head_pipelines(pool, &ids))
            .map_err(internal)?;
    let auto: std::collections::HashSet<i64> = auto
        .into_iter()
        .filter(|a| a.enabled)
        .map(|a| a.mr_id)
        .collect();
    let mut heads: HashMap<i64, api::HeadPipeline> = heads
        .into_iter()
        .map(|h| {
            (
                h.mr_id,
                api::HeadPipeline {
                    id: h.id,
                    iid: h.iid,
                    status: h.status,
                    ref_name: h.ref_name,
                    sha: h.sha,
                },
            )
        })
        .collect();
    let (milestones, mut award_map) = tokio::try_join!(
        async {
            crate::issues::milestones::refs(pool, &milestone_ids)
                .await
                .map_err(internal)
        },
        crate::issues::awards(pool, "mr", &ids, a.viewer),
    )?;
    let mut people: Vec<i64> = assignees.iter().map(|m| m.user_id).collect();
    people.extend(reviewers.iter().map(|r| r.user_id));
    people.extend(rows.iter().map(|m| m.author_id));
    people.extend(rows.iter().filter_map(|m| m.merge_user_id));
    people.extend(rows.iter().filter_map(|m| m.closed_by_id));
    let users = Users::load(pool, people).await?;
    let mut by_mr: HashMap<i64, Vec<UserRef>> = HashMap::new();
    for m in assignees {
        by_mr
            .entry(m.mr_id)
            .or_default()
            .push(users.get(m.user_id)?);
    }
    let mut reviewing: HashMap<i64, Vec<api::Reviewer>> = HashMap::new();
    for r in reviewers {
        reviewing.entry(r.mr_id).or_default().push(api::Reviewer {
            user: users.get(r.user_id)?,
            state: r.state,
        });
    }
    let mut label_map: HashMap<i64, Vec<plan::Label>> = HashMap::new();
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
    let threads: HashMap<i64, (i64, i64)> = threads
        .into_iter()
        .map(|t| (t.mr_id, (t.resolvable, t.resolved)))
        .collect();
    let starts: HashMap<i64, String> = versions
        .into_iter()
        .map(|v| (v.mr_id, v.start_sha))
        .collect();
    let html = crate::issues::render_in_projects(
        pool,
        a.viewer,
        paths,
        rows.iter()
            .map(|m| (m.project_id, m.description.clone()))
            .collect(),
    )
    .await?;
    rows.into_iter()
        .zip(html)
        .map(|(m, description_html)| {
            let (upvotes, downvotes) = votes.get(&m.id).copied().unwrap_or((0, 0));
            let (resolvable, resolved) = threads.get(&m.id).copied().unwrap_or((0, 0));
            let auto_merge = auto.contains(&m.id);
            Ok(api::MergeRequest {
                merge_when_pipeline_succeeds: auto_merge,
                merge_user: m.merge_user_id.map(|id| users.get(id)).transpose()?,
                head_pipeline: heads.remove(&m.id),
                author: users.get(m.author_id)?,
                assignees: by_mr.remove(&m.id).unwrap_or_default(),
                reviewers: reviewing.remove(&m.id).unwrap_or_default(),
                labels: label_map.remove(&m.id).unwrap_or_default(),
                milestone: m.milestone_id.and_then(|id| milestones.get(&id).cloned()),
                // While "merge when pipeline succeeds" is pending, merge_user_id is the user
                // who set it: nobody has merged yet.
                merged_by: m
                    .merge_user_id
                    .filter(|_| m.state == "merged")
                    .map(|id| users.get(id))
                    .transpose()?,
                closed_by: m.closed_by_id.map(|id| users.get(id)).transpose()?,
                user_notes_count: notes.get(&m.id).copied().unwrap_or(0),
                upvotes,
                downvotes,
                award_emoji: award_map.remove(&m.id).unwrap_or_default(),
                blocking_discussions_resolved: resolvable == resolved,
                references: references(paths.get(m.project_id)?, m.iid),
                diff_refs: api::DiffRefs {
                    base_sha: m.base_sha.clone(),
                    head_sha: m.head_sha.clone(),
                    start_sha: starts
                        .get(&m.id)
                        .cloned()
                        .unwrap_or_else(|| m.base_sha.clone()),
                },
                has_conflicts: m.merge_status == "cannot_be_merged" && !m.conflict_paths.is_empty(),
                id: m.id,
                iid: m.iid,
                project_id: m.project_id,
                title: m.title,
                description: m.description,
                description_html,
                state: m.state,
                draft: m.draft,
                source_project_id: m.source_project_id,
                source_branch: m.source_branch,
                target_project_id: m.project_id,
                target_branch: m.target_branch,
                sha: m.head_sha,
                merge_status: m.merge_status,
                merge_commit_sha: m.merge_commit_sha,
                squash: m.squash,
                should_remove_source_branch: m.remove_source_branch,
                merged_at: m.merged_at,
                closed_at: m.closed_at,
                created_at: m.created_at,
                updated_at: m.updated_at,
            })
        })
        .collect()
}

async fn mr_view(a: &Authorized, p: &Project, row: Row) -> Result<Json<api::MergeRequest>> {
    mr_views(a, &Paths::one(p.id, &p.full_path), vec![row])
        .await?
        .pop()
        .map(Json)
        .ok_or(ERROR)
}

/// Issues named by closing keywords in `texts` that `actor` can read.
async fn closing_issue_ids(
    db: &mut bigit_db::PgConnection,
    actor: i64,
    project_id: i64,
    texts: Vec<String>,
) -> Result<Vec<i64>> {
    let scanned = crate::markdown::mentions(texts).await?;
    let mut pairs: Vec<(String, i64)> = Vec::new();
    for m in scanned {
        for c in m.closes {
            if !pairs.contains(&c) && pairs.len() < 100 {
                pairs.push(c);
            }
        }
    }
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let (paths, iids): (Vec<String>, Vec<i64>) = pairs.into_iter().unzip();
    Ok(
        bigit_db::issues::referenced(db, actor, project_id, &paths, &iids, 0)
            .await
            .map_err(internal)?
            .into_iter()
            .map(|t| t.id)
            .collect(),
    )
}

/// Commit messages of `base..head` (newest first, at most one page), for closing keywords.
async fn commit_messages(project_id: i64, base: String, head: String) -> Result<Vec<String>> {
    storage::run(move || {
        let root = storage::root(project_id)?;
        let page =
            bigit_git::compare::commits(&root, Some(&base), &head, 0, 100).map_err(git_error)?;
        Ok(page.commits.into_iter().map(|c| c.message).collect())
    })
    .await
}

fn json_response<T: serde::Serialize>(value: T) -> Response {
    Json(value).into_response()
}

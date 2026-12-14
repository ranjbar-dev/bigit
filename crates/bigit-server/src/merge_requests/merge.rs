//! Approvals, mergeability checks, merging (merge commit, squash or fast-forward),
//! rebasing and the closing-issues list.
//!
//! A merge takes the row's merge lock (`opened` → `locked` while the head is unchanged),
//! so of two simultaneous merges one wins and the other gets 409; the ref update itself
//! is a compare-and-swap, so a concurrent push also makes the merge fail with 409.
use super::*;
use axum::extract::{Path, Query};
use bigit_core::merge_requests::{Facts, Method};
use bigit_db::{
    notes::{self as notes_db, Noteable},
    todos as todo_db,
};
use bigit_git::merge::Mergeability as GitMergeability;
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::merge_request_approvals(app, approvals);
    app = api::approve_merge_request(app, approve);
    app = api::unapprove_merge_request(app, unapprove);
    app = api::merge_request_mergeability(app, mergeability);
    app = api::merge_merge_request(app, merge);
    app = api::rebase_merge_request(app, rebase);
    api::merge_request_closes_issues(app, closes_issues)
}

/// Commit messages BiGit writes are capped well below Git's own limit.
const MAX_MESSAGE: usize = 64 * 1024;

fn target(p: &Project, m: &Row) -> Noteable<'static> {
    Noteable {
        project_id: p.id,
        kind: "mr",
        id: m.id,
    }
}

// ---------------------------------------------------------------------------------------
// Approvals.

async fn approvals_view(a: &Authorized, p: &Project, m: &Row) -> Result<api::Approvals> {
    let prot = protection(&a.pool, p.id, &m.target_branch).await?;
    let ids = [m.id];
    let (rows, valid) = tokio::try_join!(
        db::approvals(&a.pool, &ids),
        db::valid_approvals(&a.pool, m.id, p.id, p.namespace_id),
    )
    .map_err(internal)?;
    let users = Users::load(&a.pool, rows.iter().map(|r| r.user_id).collect()).await?;
    let user_has_approved = rows.iter().any(|r| r.user_id == a.viewer);
    let approved_by = rows
        .into_iter()
        .map(|r| {
            Ok(api::Approver {
                user: users.get(r.user_id)?,
                created_at: r.created_at,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(api::Approvals {
        approved: valid >= prot.approvals_required,
        approvals_required: prot.approvals_required,
        approvals_left: (prot.approvals_required - valid).max(0),
        approved_by,
        user_can_approve: m.state == "opened"
            && !user_has_approved
            && rules::can_approve(p.level, m.author_id == a.viewer),
        user_has_approved,
    })
}

async fn approvals(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<api::Approvals>> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    approvals_view(&a, &p, &m).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveQuery {
    sha: Option<String>,
}

async fn approve(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(q): Query<ApproveQuery>,
) -> Result<Json<api::Approvals>> {
    let p = project(&a, &id, true).await?;
    let m = readable(&a, &p, iid).await?;
    if !rules::can_approve(p.level, m.author_id == a.viewer) {
        return Err(DENIED);
    }
    if m.state != "opened" || q.sha.as_ref().is_some_and(|s| *s != m.head_sha) {
        return Err(CONFLICT);
    }
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !db::approve(&mut tx, m.id, a.viewer, &m.head_sha)
        .await
        .map_err(internal)?
    {
        return Err(CONFLICT);
    }
    notes_db::system(
        &mut tx,
        &target(&p, &m),
        a.viewer,
        "approved",
        rules::APPROVED_NOTE,
    )
    .await
    .map_err(internal)?;
    db::reviewed(&mut tx, m.id, a.viewer)
        .await
        .map_err(internal)?;
    todo_db::resolve_for(&mut tx, a.viewer, "mr", m.id)
        .await
        .map_err(internal)?;
    bigit_db::issues::event(
        &mut tx,
        a.viewer,
        p.id,
        "approved",
        "merge_request",
        m.id,
        serde_json::json!({"iid":iid}),
    )
    .await
    .map_err(internal)?;
    let notice = super::notice("approve", a.viewer, p.id, m.id);
    crate::notify::queue(&mut tx, notice).await?;
    bigit_db::webhooks::emit_merge_request(
        &mut tx,
        m.id,
        a.viewer,
        "approved",
        &serde_json::json!({}),
        None,
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    approvals_view(&a, &p, &m).await.map(Json)
}

async fn unapprove(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<api::Approvals>> {
    let p = project(&a, &id, true).await?;
    let m = readable(&a, &p, iid).await?;
    if m.state != "opened" {
        return Err(CONFLICT);
    }
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !db::unapprove(&mut tx, m.id, a.viewer)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    notes_db::system(
        &mut tx,
        &target(&p, &m),
        a.viewer,
        "unapproved",
        rules::UNAPPROVED_NOTE,
    )
    .await
    .map_err(internal)?;
    let notice = super::notice("unapprove", a.viewer, p.id, m.id);
    crate::notify::queue(&mut tx, notice).await?;
    bigit_db::webhooks::emit_merge_request(
        &mut tx,
        m.id,
        a.viewer,
        "unapproved",
        &serde_json::json!({}),
        None,
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    approvals_view(&a, &p, &m).await.map(Json)
}

// ---------------------------------------------------------------------------------------
// Mergeability.

/// The conflict check of the current heads, from the cache when it matches.
struct Conflicts {
    can_be_merged: bool,
    paths: Vec<String>,
    fast_forward: bool,
    /// Nothing to merge, or unrelated histories.
    nothing: bool,
}

async fn conflicts(
    pool: &PgPool,
    p: &Project,
    m: &Row,
    target: &str,
    source: &str,
) -> Result<Conflicts> {
    let cached = m.merge_status_target_sha.as_deref() == Some(target)
        && m.merge_status_head_sha.as_deref() == Some(source)
        && matches!(
            m.merge_status.as_str(),
            "can_be_merged" | "cannot_be_merged"
        );
    if cached {
        let can = m.merge_status == "can_be_merged";
        return Ok(Conflicts {
            can_be_merged: can,
            nothing: !can && m.conflict_paths.is_empty(),
            paths: m.conflict_paths.clone(),
            fast_forward: m.fast_forward,
        });
    }
    let (project_id, t, s) = (p.id, target.to_owned(), source.to_owned());
    let state = storage::run(move || {
        let root = storage::root(project_id)?;
        match bigit_git::merge::mergeability(&root, &t, &s) {
            Ok(state) => Ok(Some(state)),
            Err(bigit_git::Error::Unrelated) => Ok(None),
            Err(e) => Err(git_error(e)),
        }
    })
    .await?;
    let result = match state {
        Some(GitMergeability::Clean { fast_forward, .. }) => Conflicts {
            can_be_merged: true,
            paths: Vec::new(),
            fast_forward,
            nothing: false,
        },
        Some(GitMergeability::Conflicted { paths, .. }) => Conflicts {
            can_be_merged: false,
            nothing: paths.is_empty(),
            paths,
            fast_forward: false,
        },
        Some(GitMergeability::AlreadyMerged) | None => Conflicts {
            can_be_merged: false,
            paths: Vec::new(),
            fast_forward: false,
            nothing: true,
        },
    };
    db::cache_status(
        pool,
        m.id,
        &db::Status {
            target_sha: target,
            head_sha: source,
            can_be_merged: result.can_be_merged,
            conflicts: &result.paths,
            fast_forward: result.fast_forward,
        },
    )
    .await
    .map_err(internal)?;
    Ok(result)
}

struct Evaluation {
    checks: Vec<rules::Check>,
    mergeable: bool,
    conflicts: Vec<String>,
    target_sha: Option<String>,
    source_sha: Option<String>,
    approvals: i64,
    user_can_merge: bool,
}

async fn evaluate(a: &Authorized, p: &Project, m: &Row) -> Result<Evaluation> {
    let prot = protection(&a.pool, p.id, &m.target_branch).await?;
    let (target_sha, source_sha) = tokio::try_join!(
        branch_head(p.id, &m.target_branch),
        branch_head(p.id, &m.source_branch)
    )?;
    let found = match (&target_sha, &source_sha) {
        (Some(t), Some(s)) => Some(conflicts(&a.pool, p, m, t, s).await?),
        _ => None,
    };
    let (unresolved, approvals) = tokio::try_join!(
        db::unresolved_threads(&a.pool, m.id),
        db::valid_approvals(&a.pool, m.id, p.id, p.namespace_id),
    )
    .map_err(internal)?;
    let (pipeline_required, pipeline_succeeded) =
        crate::ci::process::merge_facts(&a.pool, p.id, m.id, &m.source_branch, &m.head_sha).await?;
    let facts = Facts {
        open: is_open(m),
        draft: m.draft,
        branch_missing: found.is_none(),
        already_merged: found.as_ref().is_some_and(|c| c.nothing),
        conflicts: found
            .as_ref()
            .is_some_and(|c| !c.can_be_merged && !c.nothing),
        fast_forward: found.as_ref().is_some_and(|c| c.fast_forward),
        ff_only: rules::ff_only(&p.merge_method),
        require_resolved: p.only_merge_if_threads_resolved,
        unresolved_threads: unresolved,
        approvals_required: prot.approvals_required,
        approvals_given: approvals,
        code_owner_required: prot.code_owner,
        pipeline_required,
        pipeline_succeeded,
    };
    let checks = rules::checks(&facts);
    Ok(Evaluation {
        mergeable: rules::mergeable(&checks),
        checks,
        conflicts: found.map(|c| c.paths).unwrap_or_default(),
        target_sha,
        source_sha,
        approvals,
        user_can_merge: rules::can_merge(p.level, &prot.merge_levels) && !p.archived,
    })
}

async fn closing_references(a: &Authorized, m: &Row) -> Result<Vec<String>> {
    Ok(db::closing_issues(&a.pool, a.viewer, &[m.id])
        .await
        .map_err(internal)?
        .into_iter()
        .map(|i| {
            if i.project_id == m.project_id {
                format!("#{}", i.iid)
            } else {
                format!("{}#{}", i.project_path, i.iid)
            }
        })
        .collect())
}

fn default_merge_message(p: &Project, m: &Row, closes: &[String]) -> String {
    rules::merge_commit_message(
        &m.source_branch,
        &m.target_branch,
        &m.title,
        closes,
        &format!("{}!{}", p.full_path, m.iid),
    )
}

async fn mergeability(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<api::Mergeability>> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    let e = evaluate(&a, &p, &m).await?;
    let closes = closing_references(&a, &m).await?;
    Ok(Json(api::Mergeability {
        detailed_merge_status: e
            .checks
            .iter()
            .find(|c| c.status == "failed")
            .map_or("mergeable", |c| c.name)
            .to_owned(),
        checks: e
            .checks
            .into_iter()
            .map(|c| api::MergeCheck {
                name: c.name.into(),
                status: c.status.into(),
                message: c.message.into(),
            })
            .collect(),
        mergeable: e.mergeable,
        user_can_merge: e.user_can_merge,
        merge_method: p.merge_method.clone(),
        squash_option: p.squash_option.clone(),
        sha: e.source_sha.unwrap_or_else(|| m.head_sha.clone()),
        conflicts: e.conflicts,
        default_merge_commit_message: default_merge_message(&p, &m, &closes),
        default_squash_commit_message: m.title.clone(),
    }))
}

// ---------------------------------------------------------------------------------------
// Merge.

/// `(user may merge, every check but the pipeline passes)`, for "merge when pipeline
/// succeeds".
pub(crate) async fn mergeable_except_pipeline(
    a: &Authorized,
    p: &Project,
    m: &Row,
) -> Result<(bool, bool)> {
    let e = evaluate(a, p, m).await?;
    Ok((
        e.user_can_merge,
        e.checks
            .iter()
            .all(|c| c.status != "failed" || c.name == "ci_must_pass"),
    ))
}

/// Merges as `user` at `sha` ("merge when pipeline succeeds"): the user's access and every
/// merge check are evaluated now, exactly as for a merge request from that user.
pub(crate) async fn merge_as(
    pool: &PgPool,
    user: i64,
    project: i64,
    iid: i64,
    sha: &str,
) -> Result<()> {
    let a = Authorized::for_user(pool.clone(), user);
    let input: api::MergeInput =
        serde_json::from_value(serde_json::json!({ "sha": sha })).map_err(|_| ERROR)?;
    merge(a, Path((project.to_string(), iid)), Json(input))
        .await
        .map(|_| ())
}

fn message(text: Option<String>, default: String) -> Result<String> {
    let text = text.unwrap_or(default);
    if text.trim().is_empty() || text.len() > MAX_MESSAGE || text.contains('\0') {
        return Err(BAD);
    }
    Ok(text)
}

async fn merge(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::MergeInput>,
) -> Result<Json<api::MergeRequest>> {
    let p = project(&a, &id, true).await?;
    let m = readable(&a, &p, iid).await?;
    let e = evaluate(&a, &p, &m).await?;
    if !e.user_can_merge {
        return Err(DENIED);
    }
    // A merge in progress or done: the other caller of two simultaneous merges.
    if matches!(m.state.as_str(), "locked" | "merged")
        || input.sha.as_ref().is_some_and(|s| *s != m.head_sha)
        || e.source_sha.as_ref().is_some_and(|s| *s != m.head_sha)
    {
        return Err(CONFLICT);
    }
    if !e.mergeable {
        return Err(UNPROCESSABLE);
    }
    let target_sha = e.target_sha.clone().ok_or(UNPROCESSABLE)?;
    let source_sha = m.head_sha.clone();
    let requested = match p.squash_option.as_str() {
        "always" => true,
        "never" => false,
        _ => input.squash.unwrap_or(m.squash),
    };
    if input.squash == Some(true) && p.squash_option == "never"
        || input.squash == Some(false) && p.squash_option == "always"
    {
        return Err(BAD);
    }
    let (method, _) = rules::method(&p.merge_method, &p.squash_option, requested);
    let closes = closing_references(&a, &m).await?;
    let merge_message = message(
        input.merge_commit_message,
        default_merge_message(&p, &m, &closes),
    )?;
    let squash_message = message(input.squash_commit_message, m.title.clone())?;
    let remove_source = input
        .should_remove_source_branch
        .unwrap_or(m.remove_source_branch);
    let people = identities(&a.pool, &[a.viewer, m.author_id]).await?;
    let merger = people.get(&a.viewer).cloned().ok_or(ERROR)?;
    let author = people.get(&m.author_id).cloned().ok_or(ERROR)?;

    if !db::lock_for_merge(&a.pool, m.id, &m.head_sha)
        .await
        .map_err(internal)?
    {
        return Err(CONFLICT);
    }
    let merged = perform(
        &a,
        &p,
        &m,
        method,
        target_sha,
        source_sha,
        (merge_message, squash_message),
        (merger, author),
        e.approvals,
    )
    .await;
    let merge_commit = match merged {
        Ok(sha) => sha,
        Err(status) => {
            db::unlock(&a.pool, m.id).await.map_err(internal)?;
            return Err(status);
        }
    };
    finish(&a, &p, &m, &merge_commit, method).await?;
    if remove_source {
        // The merge stands even if the branch cannot be removed (e.g. it is protected).
        if let Err(status) =
            crate::refs::delete_branch(&a.pool, a.viewer, p.id, &m.source_branch).await
        {
            tracing::info!(
                project_id = p.id,
                status = status.as_u16(),
                "source branch kept after merge"
            );
        }
    }
    let row = readable(&a, &p, iid).await?;
    mr_view(&a, &p, row).await
}

/// Prepare the merge, squash or fast-forward commit and move the target branch through
/// the merge policy. Returns the target's new head.
#[allow(clippy::too_many_arguments)]
async fn perform(
    a: &Authorized,
    p: &Project,
    m: &Row,
    method: Method,
    target_sha: String,
    source_sha: String,
    (merge_message, squash_message): (String, String),
    (merger, author): (bigit_git::merge::Identity, bigit_git::merge::Identity),
    approvals: i64,
) -> Result<String> {
    let (project_id, branch) = (p.id, m.target_branch.clone());
    let source = source_sha.clone();
    let update = storage::run(move || {
        let root = storage::root(project_id)?;
        let update = match method {
            Method::MergeCommit => bigit_git::merge::prepare_merge(
                &root,
                &branch,
                &target_sha,
                &source,
                &merge_message,
                &merger,
                &merger,
            ),
            Method::Squash => bigit_git::merge::prepare_squash(
                &root,
                &branch,
                &target_sha,
                &source,
                &squash_message,
                &author,
                &merger,
            ),
            Method::FastForward => {
                bigit_git::merge::prepare_fast_forward(&root, &branch, &target_sha, &source)
            }
        };
        update.map_err(git_error)
    })
    .await?;
    let new_head = update.new_sha.clone();
    crate::refs::apply(
        &a.pool,
        a.viewer,
        p.id,
        update,
        crate::refs::Policy::Merge {
            source_sha,
            approvals,
        },
    )
    .await?;
    Ok(new_head)
}

/// Record the merge, close the issues it closes (into the default branch only, and only
/// those the merger may close), and resolve everyone's to-dos.
async fn finish(
    a: &Authorized,
    p: &Project,
    m: &Row,
    merge_commit: &str,
    method: Method,
) -> Result<()> {
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !db::mark_merged(&mut tx, m.id, Some(a.viewer), Some(merge_commit))
        .await
        .map_err(internal)?
    {
        return Err(CONFLICT);
    }
    notes_db::system(
        &mut tx,
        &target(p, m),
        a.viewer,
        "merged",
        rules::MERGED_NOTE,
    )
    .await
    .map_err(internal)?;
    bigit_db::issues::event(
        &mut tx,
        a.viewer,
        p.id,
        "merged",
        "merge_request",
        m.id,
        serde_json::json!({"iid":m.iid,"merge_commit_sha":merge_commit}),
    )
    .await
    .map_err(internal)?;
    let method_name = match method {
        Method::MergeCommit => "merge",
        Method::Squash => "squash",
        Method::FastForward => "ff",
    };
    db::audit_merge(
        &mut tx,
        a.viewer,
        p.id,
        &serde_json::json!({
            "merge_request_id": m.id,
            "iid": m.iid,
            "target_branch": m.target_branch,
            "source_sha": m.head_sha,
            "merge_commit_sha": merge_commit,
            "method": method_name,
        }),
    )
    .await
    .map_err(internal)?;
    todo_db::resolve_all(&mut tx, "mr", m.id)
        .await
        .map_err(internal)?;
    let notice = super::notice("merge", a.viewer, p.id, m.id);
    crate::notify::queue(&mut tx, notice).await?;
    bigit_db::webhooks::emit_merge_request(
        &mut tx,
        m.id,
        a.viewer,
        "merge",
        &serde_json::json!({}),
        None,
    )
    .await
    .map_err(internal)?;
    if m.target_branch == p.default_branch {
        let issues = db::closable(&mut tx, m.id, a.viewer)
            .await
            .map_err(internal)?;
        if !issues.is_empty() {
            let ids: Vec<i64> = issues.iter().map(|i| i.id).collect();
            db::close_issues(&mut tx, &ids, a.viewer)
                .await
                .map_err(internal)?;
            for issue in &issues {
                let local = issue.project_id == p.id;
                let body = rules::closed_via_note((!local).then_some(p.full_path.as_str()), m.iid);
                let on_issue = Noteable {
                    project_id: issue.project_id,
                    kind: "issue",
                    id: issue.id,
                };
                notes_db::system(&mut tx, &on_issue, a.viewer, "closed", &body)
                    .await
                    .map_err(internal)?;
                bigit_db::issues::event(
                    &mut tx,
                    a.viewer,
                    issue.project_id,
                    "closed",
                    "issue",
                    issue.id,
                    serde_json::json!({"iid":issue.iid,"merge_request_id":m.id}),
                )
                .await
                .map_err(internal)?;
                let notice =
                    crate::issues::service::notice("close", a.viewer, issue.project_id, issue.id);
                crate::notify::queue(&mut tx, notice).await?;
                bigit_db::webhooks::emit_issue(
                    &mut tx,
                    issue.id,
                    a.viewer,
                    "close",
                    &serde_json::json!({"state_id": {"previous": 1, "current": 2}}),
                )
                .await
                .map_err(internal)?;
            }
        }
    }
    tx.commit().await.map_err(internal)
}

// ---------------------------------------------------------------------------------------
// Rebase.

async fn rebase(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<api::RebaseResult>> {
    let p = project(&a, &id, true).await?;
    let m = readable(&a, &p, iid).await?;
    if !rules::can_create(p.level) {
        return Err(DENIED);
    }
    if m.state != "opened" {
        return Err(CONFLICT);
    }
    let (target_sha, source_sha) = tokio::try_join!(
        branch_head(p.id, &m.target_branch),
        branch_head(p.id, &m.source_branch)
    )?;
    let (target_sha, source_sha) = match (target_sha, source_sha) {
        (Some(t), Some(s)) if s == m.head_sha => (t, s),
        (Some(_), Some(_)) => return Err(CONFLICT),
        _ => return Err(UNPROCESSABLE),
    };
    let committer = identities(&a.pool, &[a.viewer])
        .await?
        .remove(&a.viewer)
        .ok_or(ERROR)?;
    let (project_id, branch, head) = (p.id, m.source_branch.clone(), source_sha.clone());
    let update = storage::run(move || {
        let root = storage::root(project_id)?;
        bigit_git::merge::rebase(&root, &branch, &head, &target_sha, &committer).map_err(git_error)
    })
    .await?;
    let Some(update) = update else {
        return Ok(Json(api::RebaseResult {
            sha: source_sha,
            rebased: false,
        }));
    };
    let sha = update.new_sha.clone();
    crate::refs::apply(&a.pool, a.viewer, p.id, update, crate::refs::Policy::Push).await?;
    Ok(Json(api::RebaseResult { sha, rebased: true }))
}

// ---------------------------------------------------------------------------------------
// Closing issues.

async fn closes_issues(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<Vec<api::ClosingIssue>>> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    let rows = db::closing_issues(&a.pool, a.viewer, &[m.id])
        .await
        .map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|i| api::ClosingIssue {
                references: plan::IssueReferences {
                    short: format!("#{}", i.iid),
                    full: format!("{}#{}", i.project_path, i.iid),
                },
                id: i.id,
                iid: i.iid,
                project_id: i.project_id,
                title: i.title,
                state: i.state,
            })
            .collect(),
    ))
}

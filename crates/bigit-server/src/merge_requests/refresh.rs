//! Merge request bookkeeping after refs move (GitLab's `MergeRequests::RefreshService`),
//! run inline by post-receive for pushes and for every ref BiGit moves itself:
//!
//! - a push to a source branch records a new version (head, merge base, target head),
//!   adds an "added N commits" (or force-push) system note, resets approvals when the
//!   project says so, re-traces diff thread positions onto the new version (marking the
//!   ones whose line left the diff outdated), refreshes the closing issues from commit
//!   messages, and invalidates the cached conflict check;
//! - a push to a target branch invalidates the conflict check, and marks open merge
//!   requests whose head is now contained in the target as merged ("merged manually").
//!
//! The refs already moved, so failures are logged and never fail the push. Work is
//! bounded: at most `MAX_MRS` merge requests per push and `MAX_TRACED` threads each.
use super::*;
use bigit_core::refs::{self as names, ZERO};
use bigit_db::notes::{self as notes_db, Noteable};
use bigit_git::position::{DiffRefs, LinePosition, Traced, Tracer};
use bigit_server::repository::HookInput;
use serde_json::Value;

const MAX_MRS: i64 = 100;
const MAX_TRACED: i64 = 1000;

pub(crate) async fn pushed(pool: &PgPool, input: &HookInput) {
    if let Err(status) = run(pool, input).await {
        tracing::warn!(
            project_id = input.project_id,
            status = status.as_u16(),
            "merge request refresh failed"
        );
    }
}

async fn run(pool: &PgPool, input: &HookInput) -> Result<()> {
    let updated: Vec<(String, String)> = input
        .updates
        .iter()
        .filter(|u| u.new_sha != ZERO)
        .filter_map(|u| match names::parse(&u.ref_name) {
            Some(("branch", name)) => Some((name.to_owned(), u.new_sha.clone())),
            _ => None,
        })
        .collect();
    if updated.is_empty() {
        return Ok(());
    }
    let Some(p) = db::settings(pool, input.project_id)
        .await
        .map_err(internal)?
    else {
        return Ok(());
    };
    let branches: Vec<String> = updated.iter().map(|(b, _)| b.clone()).collect();
    let head_of = |branch: &str| {
        updated
            .iter()
            .find(|(b, _)| b == branch)
            .map(|(_, sha)| sha.clone())
    };
    let sources = db::open_by_source(pool, p.id, &branches, MAX_MRS)
        .await
        .map_err(internal)?;
    for m in sources {
        let Some(head) = head_of(&m.source_branch) else {
            continue;
        };
        if head == m.head_sha {
            continue;
        }
        if let Err(status) = new_version(pool, &p, &m, head, input.user_id).await {
            tracing::warn!(
                merge_request_id = m.id,
                status = status.as_u16(),
                "merge request version not recorded"
            );
        }
    }
    let targets = db::open_by_target(pool, p.id, &branches, MAX_MRS)
        .await
        .map_err(internal)?;
    if targets.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = targets.iter().map(|m| m.id).collect();
    db::invalidate(pool, &ids).await.map_err(internal)?;
    // A merge in progress holds `locked` and records its own result.
    let candidates: Vec<(i64, i64, String, String)> = targets
        .iter()
        .filter(|m| m.state == "opened")
        .filter_map(|m| Some((m.id, m.iid, m.head_sha.clone(), head_of(&m.target_branch)?)))
        .collect();
    let project_id = p.id;
    let merged = storage::run(move || {
        let root = storage::root(project_id)?;
        let mut merged = Vec::new();
        for (id, iid, head, target) in candidates {
            if bigit_git::compare::is_ancestor(&root, &head, &target).unwrap_or(false) {
                merged.push((id, iid));
            }
        }
        Ok(merged)
    })
    .await?;
    for (id, iid) in merged {
        let mut tx = pool.begin().await.map_err(internal)?;
        if db::mark_merged(&mut tx, id, Some(input.user_id), None)
            .await
            .map_err(internal)?
        {
            let target = Noteable {
                project_id: p.id,
                kind: "mr",
                id,
            };
            notes_db::system(
                &mut tx,
                &target,
                input.user_id,
                "merged",
                rules::MERGED_MANUALLY_NOTE,
            )
            .await
            .map_err(internal)?;
            bigit_db::issues::event(
                &mut tx,
                input.user_id,
                p.id,
                "merged",
                "merge_request",
                id,
                serde_json::json!({"iid":iid,"manually":true}),
            )
            .await
            .map_err(internal)?;
            bigit_db::todos::resolve_all(&mut tx, "mr", id)
                .await
                .map_err(internal)?;
            let notice = super::notice("merge", input.user_id, p.id, id);
            crate::notify::queue(&mut tx, notice).await?;
            bigit_db::webhooks::emit_merge_request(
                &mut tx,
                id,
                input.user_id,
                "merge",
                &serde_json::json!({}),
                None,
            )
            .await
            .map_err(internal)?;
        }
        tx.commit().await.map_err(internal)?;
    }
    Ok(())
}

/// What a push to the source changed, computed off the runtime.
struct Pushed {
    base: String,
    target: String,
    commits: i32,
    /// `Some((total, newest commits))` for a fast-forward push, `None` for a force push.
    added: Option<(u64, Vec<(String, String)>)>,
    messages: Vec<String>,
    /// `(note id, traced position)` and outdated discussion ids.
    moved: Vec<(i64, Value)>,
    outdated: Vec<i64>,
}

async fn new_version(pool: &PgPool, p: &Project, m: &Row, head: String, actor: i64) -> Result<()> {
    let Some(target) = branch_head(p.id, &m.target_branch).await? else {
        return Ok(());
    };
    let positioned = db::positioned(pool, m.id, MAX_TRACED)
        .await
        .map_err(internal)?;
    let (project_id, old_base, old_head) = (p.id, m.base_sha.clone(), m.head_sha.clone());
    let new_head = head.clone();
    let pushed = storage::run(move || {
        let root = storage::root(project_id)?;
        let Some(base) =
            bigit_git::compare::merge_base(&root, &target, &new_head).map_err(git_error)?
        else {
            return Ok(None);
        };
        let commits =
            bigit_git::compare::count(&root, &base, &new_head, bigit_git::compare::MAX_COMMITS)
                .map_err(git_error)?;
        let added = if bigit_git::compare::is_ancestor(&root, &old_head, &new_head).unwrap_or(false)
        {
            let total = bigit_git::compare::count(
                &root,
                &old_head,
                &new_head,
                bigit_git::compare::MAX_COMMITS,
            )
            .map_err(git_error)?;
            let page = bigit_git::compare::commits(
                &root,
                Some(&old_head),
                &new_head,
                0,
                rules::NOTE_COMMITS_MAX,
            )
            .map_err(git_error)?;
            Some((
                total,
                page.commits.into_iter().map(|c| (c.id, c.title)).collect(),
            ))
        } else {
            None
        };
        let messages = bigit_git::compare::commits(
            &root,
            Some(&base),
            &new_head,
            0,
            rules::CLOSING_COMMITS_MAX,
        )
        .map(|page| page.commits.into_iter().map(|c| c.message).collect())
        .unwrap_or_default();
        let (mut moved, mut outdated) = (Vec::new(), Vec::new());
        if !positioned.is_empty() {
            let mut tracer = Tracer::new(
                &root,
                DiffRefs {
                    base_sha: old_base,
                    head_sha: old_head,
                },
                DiffRefs {
                    base_sha: base.clone(),
                    head_sha: new_head.clone(),
                },
            )
            .map_err(git_error)?;
            for t in positioned {
                let Ok(pos) = serde_json::from_value::<plan::DiffPosition>(t.position) else {
                    outdated.push(t.discussion_id);
                    continue;
                };
                let start = pos.line_range.as_ref().map(|r| LinePosition {
                    old_path: pos.old_path.clone(),
                    new_path: pos.new_path.clone(),
                    old_line: r.start.old_line,
                    new_line: r.start.new_line,
                });
                let line = LinePosition {
                    old_path: pos.old_path,
                    new_path: pos.new_path,
                    old_line: pos.old_line,
                    new_line: pos.new_line,
                };
                match tracer.trace(&line) {
                    Ok(Traced::Current(l)) => {
                        // A range keeps its start only while that line can be traced too.
                        let line_range = match start.map(|s| tracer.trace(&s)) {
                            Some(Ok(Traced::Current(s))) if s.new_path == l.new_path => {
                                Some(super::discussions::range(&s, &l))
                            }
                            _ => None,
                        };
                        let value = serde_json::to_value(plan::DiffPosition {
                            base_sha: base.clone(),
                            start_sha: target.clone(),
                            head_sha: new_head.clone(),
                            old_path: l.old_path,
                            new_path: l.new_path,
                            old_line: l.old_line,
                            new_line: l.new_line,
                            position_type: Some("text".into()),
                            line_code: None,
                            line_range,
                        })
                        .map_err(internal)?;
                        moved.push((t.note_id, value));
                    }
                    Ok(Traced::Outdated) | Err(_) => outdated.push(t.discussion_id),
                }
            }
        }
        Ok(Some(Pushed {
            base,
            target,
            commits: i32::try_from(commits).unwrap_or(i32::MAX),
            added,
            messages,
            moved,
            outdated,
        }))
    })
    .await?;
    let Some(pushed) = pushed else {
        return Ok(());
    };
    let mut tx = pool.begin().await.map_err(internal)?;
    let Some(current) = db::lock(&mut tx, p.id, m.iid).await.map_err(internal)? else {
        return Ok(());
    };
    if current.head_sha != m.head_sha || !is_open(&current) {
        // Another refresh recorded this push, or the merge request changed state.
        return Ok(());
    }
    db::add_version(
        &mut tx,
        m.id,
        &head,
        &pushed.base,
        &pushed.target,
        pushed.commits,
    )
    .await
    .map_err(internal)?;
    db::set_head(&mut tx, m.id, &head, &pushed.base)
        .await
        .map_err(internal)?;
    if p.reset_approvals_on_push {
        db::reset_approvals(&mut tx, m.id).await.map_err(internal)?;
    }
    let body = match &pushed.added {
        Some((total, listed)) => rules::commits_note(*total, listed),
        None => rules::FORCE_PUSH_NOTE.to_owned(),
    };
    let target = Noteable {
        project_id: p.id,
        kind: "mr",
        id: m.id,
    };
    notes_db::system(&mut tx, &target, actor, "commit", &body)
        .await
        .map_err(internal)?;
    let (notes, positions): (Vec<i64>, Vec<Value>) = pushed.moved.into_iter().unzip();
    db::retrace(&mut tx, &notes, &positions, &pushed.outdated)
        .await
        .map_err(internal)?;
    let mut texts = vec![current.description.clone()];
    texts.extend(pushed.messages);
    let closing = closing_issue_ids(&mut tx, m.author_id, p.id, texts).await?;
    db::set_closing_issues(&mut tx, m.id, &closing)
        .await
        .map_err(internal)?;
    let notice = super::notice("push", actor, p.id, m.id);
    crate::notify::queue(&mut tx, notice).await?;
    bigit_db::webhooks::emit_merge_request(
        &mut tx,
        m.id,
        actor,
        "update",
        &serde_json::json!({}),
        Some(&m.head_sha),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)
}

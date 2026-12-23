//! Applying an agent's result. The output is untrusted: it is validated again (schema,
//! sizes, paths), review comments must point at lines the merge request diff shows, and
//! everything is written as `bigit-bot` through the normal note and merge request code,
//! without mention scanning or notifications (a mention in bot output reaches nobody and
//! starts nothing). The whole result lands in one transaction with the task row locked,
//! so a retried submission is applied once.
use super::*;
use crate::merge_requests::{Draft, create_draft, place_at};
use crate::refs::storage;
use bigit_core::ai::{self as rules, Output, Side};
use bigit_db::{
    PgConnection,
    notes::{self as notes_db, Noteable, Thread},
};
use bigit_git::diff::{DiffLimits, LineKind};
use bigit_server::ai_api as api;
use bigit_server::planning::DiffPosition;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Appended to a review summary when some comments could not be placed.
const DROPPED: &str = "\n\n_Some review comments were left out because they did not point at a line of this merge request's diff._";

struct Applied {
    links: Vec<Value>,
    merge_request: Option<i64>,
    result: Value,
}

/// Validates and applies a submission. Returns the task's final status; a result that
/// fails validation fails the task (422).
pub(crate) async fn apply(pool: &PgPool, task: &db::Task, input: api::AiResult) -> Result<String> {
    let Some(kind) = Kind::parse(&task.kind) else {
        return Err(ERROR);
    };
    if task.status == "succeeded" {
        return Ok(task.status.clone());
    }
    if task.status != "running" {
        return Err(CONFLICT);
    }
    let raw = serde_json::to_vec(&input.output).map_err(internal)?;
    let output = match rules::validate(kind, &raw) {
        Ok(o) => o,
        Err(e) => {
            let msg = format!("The agent's result was rejected: {e}");
            super::runner::fail(pool, task, &msg).await;
            return Err(UNPROCESSABLE);
        }
    };
    let pushed = match (&input.pushed, kind.writes()) {
        (Some(p), true) => {
            if Some(p.branch.as_str()) != task.branch.as_deref() || !valid_sha(&p.sha) {
                super::runner::fail(pool, task, "The agent pushed to an unexpected branch.").await;
                return Err(UNPROCESSABLE);
            }
            Some(p.sha.clone())
        }
        (Some(_), false) => {
            super::runner::fail(
                pool,
                task,
                "The agent reported a push for a read-only task.",
            )
            .await;
            return Err(UNPROCESSABLE);
        }
        (None, _) => None,
    };
    let usage = rules::Usage {
        cost_usd: input.usage.cost_usd,
        tokens_in: input.usage.tokens_in,
        tokens_out: input.usage.tokens_out,
        duration_ms: input.usage.duration_ms,
    }
    .sanitized();
    let bot = db::bot(pool).await.map_err(internal)?;
    let mut tx = pool.begin().await.map_err(internal)?;
    let locked = db::lock(&mut tx, task.id)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    if locked.status == "succeeded" {
        return Ok(locked.status);
    }
    if locked.status != "running" {
        return Err(CONFLICT);
    }
    // Set when a chat turn put a commit on the default branch.
    let mut committed = None;
    let written = write(
        &mut tx,
        pool,
        &locked,
        kind,
        bot,
        output,
        pushed,
        &mut committed,
    )
    .await;
    let applied = match written {
        Ok(a) => a,
        Err(Rejected(msg)) => {
            drop(tx);
            super::runner::fail(pool, &locked, msg).await;
            return Err(UNPROCESSABLE);
        }
    };
    db::finish(
        &mut tx,
        locked.id,
        &db::Finish {
            status: "succeeded",
            error: None,
            result: Some(applied.result),
            links: Value::Array(applied.links),
            merge_request_id: applied.merge_request,
            cost_usd: usage.cost_usd,
            tokens_in: usage.tokens_in,
            tokens_out: usage.tokens_out,
            duration_ms: usage.duration_ms,
        },
    )
    .await
    .map_err(internal)?;
    if let Some(sha) = &committed {
        bigit_db::ai_chat::set_pushed(&mut tx, locked.id, sha)
            .await
            .map_err(internal)?;
    }
    if let Some(job) = locked.ci_job_id {
        db::revoke_git(&mut tx, job).await.map_err(internal)?;
    }
    db::audit(
        &mut tx,
        locked.requested_by,
        None,
        "ai.task_succeeded",
        "project",
        Some(locked.project_id),
        json!({"task_id": locked.id, "kind": locked.kind, "merge_request_id": applied.merge_request,
            "commit_sha": committed}),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(
        task_id = locked.id,
        kind = kind.as_str(),
        "ai result applied"
    );
    if let Some(sha) = &committed {
        chat::published(pool, &locked, sha).await;
    }
    Ok("succeeded".into())
}

/// A result that cannot be applied (fixed message, stored on the task).
struct Rejected(&'static str);

impl From<Status> for Rejected {
    fn from(_: Status) -> Self {
        Rejected("The agent's result could not be applied.")
    }
}

fn valid_sha(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn link(kind: &str, id: i64, iid: Option<i64>, discussion: Option<i64>) -> Value {
    json!({"type": kind, "id": id, "iid": iid, "discussion_id": discussion, "name": null})
}

#[allow(clippy::too_many_arguments)]
async fn write(
    tx: &mut PgConnection,
    pool: &PgPool,
    task: &db::Task,
    kind: Kind,
    bot: i64,
    output: Output,
    pushed: Option<String>,
    committed: &mut Option<String>,
) -> std::result::Result<Applied, Rejected> {
    let p = db::project(pool, task.requested_by, task.project_id)
        .await
        .map_err(|_| Rejected("The project is unavailable."))?
        .ok_or(Rejected("The project is unavailable."))?;
    if p.level < DEVELOPER {
        return Err(Rejected("The requester can no longer access the project."));
    }
    match output {
        Output::Review(review) => review_notes(tx, pool, task, &p, bot, review).await,
        Output::Answer(answer) => {
            let body = rules::redact(&answer.answer);
            let (noteable, link_kind) = noteable(pool, task, &p).await?;
            let (discussion, note) = post(tx, &noteable, bot, &body, task.discussion_id).await?;
            touch(tx, &noteable).await?;
            Ok(Applied {
                links: vec![link("note", note, None, Some(discussion)), link_kind],
                merge_request: None,
                result: json!({"answer": body}),
            })
        }
        Output::Change(change) => {
            let Some(sha) = pushed else {
                return Err(Rejected("The agent made no changes."));
            };
            draft_mr(tx, pool, task, &p, bot, kind, change, sha).await
        }
        Output::Chat(reply) => {
            let done = chat::publish(pool, task, &p, reply, pushed)
                .await
                .map_err(Rejected)?;
            *committed = done.sha;
            Ok(Applied {
                links: Vec::new(),
                merge_request: None,
                result: done.result,
            })
        }
        Output::Description(d) => description(tx, pool, task, &p, bot, d).await,
        Output::ReleaseNotes(n) => Ok(Applied {
            links: Vec::new(),
            merge_request: None,
            result: json!({"notes": rules::redact(&n.notes)}),
        }),
        Output::Triage(t) => {
            let known = db::label_titles(pool, p.id, 1000)
                .await
                .map_err(|_| Rejected("Labels are unavailable."))?;
            let labels: Vec<String> = t
                .labels
                .into_iter()
                .filter(|l| known.iter().any(|k| k == l))
                .collect();
            let iids: Vec<i64> = t.duplicates.iter().map(|d| d.iid).collect();
            let existing = db::existing_issues(pool, p.id, &iids)
                .await
                .map_err(|_| Rejected("Issues are unavailable."))?;
            let issue_iid = task.input.get("iid").and_then(Value::as_i64);
            let duplicates: Vec<Value> = t
                .duplicates
                .into_iter()
                .filter(|d| existing.contains(&d.iid) && Some(d.iid) != issue_iid)
                .map(|d| json!({"iid": d.iid, "reason": rules::redact(&d.reason)}))
                .collect();
            Ok(Applied {
                links: vec![link("issue", task.target_id, issue_iid, None)],
                merge_request: None,
                result: json!({"labels": labels, "duplicates": duplicates,
                    "summary": rules::redact(&t.summary)}),
            })
        }
        Output::CiConversion(c) => {
            let yaml = c.yaml.clone();
            let lint = tokio::task::spawn_blocking(move || {
                bigit_ci::lint(
                    &yaml,
                    &bigit_ci::NoIncludes,
                    &bigit_ci::ParseOptions::default(),
                )
            })
            .await
            .map_err(|_| Rejected("The configuration could not be checked."))?;
            let errors: Vec<String> = lint.errors.iter().map(|d| d.message.clone()).collect();
            Ok(Applied {
                links: Vec::new(),
                merge_request: None,
                result: json!({"yaml": c.yaml, "notes": rules::redact(&c.notes),
                    "lint": {"valid": lint.valid, "errors": errors}}),
            })
        }
    }
}

/// The issue or merge request a task is about, if the requester can still see it.
async fn noteable(
    pool: &PgPool,
    task: &db::Task,
    p: &db::Project,
) -> std::result::Result<(Noteable<'static>, Value), Rejected> {
    let gone = Rejected("The issue or merge request is no longer available.");
    let iid = task.input.get("iid").and_then(Value::as_i64);
    match task.target_type.as_str() {
        "issue" => {
            let i = db::issue(pool, task.requested_by, p.id, iid.ok_or(ERROR)?)
                .await
                .map_err(|_| Rejected("The issue is unavailable."))?;
            match i {
                Some(i) if i.id == task.target_id => Ok((
                    Noteable {
                        project_id: p.id,
                        kind: "issue",
                        id: i.id,
                    },
                    link("issue", i.id, Some(i.iid), None),
                )),
                _ => Err(gone),
            }
        }
        "merge_request" => {
            if !db::mr_visible(pool, task.requested_by, task.target_id)
                .await
                .map_err(|_| Rejected("The merge request is unavailable."))?
            {
                return Err(gone);
            }
            Ok((
                Noteable {
                    project_id: p.id,
                    kind: "mr",
                    id: task.target_id,
                },
                link("merge_request", task.target_id, iid, None),
            ))
        }
        _ => Err(gone),
    }
}

/// Adds a note as the bot: a reply in `discussion` when it still belongs to the target,
/// otherwise a new comment.
async fn post(
    tx: &mut PgConnection,
    target: &Noteable<'_>,
    bot: i64,
    body: &str,
    discussion: Option<i64>,
) -> std::result::Result<(i64, i64), Rejected> {
    if let Some(d) = discussion
        && let Some(added) = notes_db::add(tx, target, bot, body, Thread::Reply(d))
            .await
            .map_err(|_| Rejected("The reply could not be stored."))?
    {
        return Ok(added);
    }
    notes_db::add(tx, target, bot, body, Thread::Individual)
        .await
        .map_err(|_| Rejected("The comment could not be stored."))?
        .ok_or(Rejected("The comment could not be stored."))
}

async fn touch(tx: &mut PgConnection, target: &Noteable<'_>) -> std::result::Result<(), Rejected> {
    if target.kind == "mr" {
        bigit_db::merge_requests::touch(tx, target.id)
            .await
            .map_err(|_| Rejected("The merge request could not be updated."))?;
    }
    Ok(())
}

/// Where each new-side and old-side line of the version diff is: `path -> old_path` and
/// `(path, side, line) -> (old_line, new_line)`.
struct DiffMap {
    paths: HashMap<String, String>,
    lines: HashMap<LineKey, LineAt>,
}

/// `(path, new side, line)`.
type LineKey = (String, bool, u32);
/// `(old_line, new_line)`.
type LineAt = (Option<u32>, Option<u32>);

async fn diff_map(project: i64, base: String, head: String) -> Result<DiffMap> {
    storage::run(move || {
        let root = storage::root(project)?;
        let d = bigit_git::diff::diff(&root, &base, &head, &DiffLimits::default())
            .map_err(|_| ERROR)?;
        let mut paths = HashMap::new();
        let mut lines = HashMap::new();
        for f in d.files {
            let path = f.stat.new_path.clone();
            for h in &f.hunks {
                for l in &h.lines {
                    let at = (l.old_line, l.new_line);
                    match l.kind {
                        LineKind::Added => {
                            if let Some(n) = l.new_line {
                                lines.insert((path.clone(), true, n), (None, Some(n)));
                            }
                        }
                        LineKind::Removed => {
                            if let Some(o) = l.old_line {
                                lines.insert((path.clone(), false, o), (Some(o), None));
                            }
                        }
                        LineKind::Context => {
                            if let (Some(o), Some(n)) = at {
                                lines.insert((path.clone(), true, n), at);
                                lines.insert((path.clone(), false, o), at);
                            }
                        }
                    }
                }
            }
            paths.insert(path, f.stat.old_path.clone());
        }
        Ok(DiffMap { paths, lines })
    })
    .await
}

fn severity_label(s: rules::Severity) -> &'static str {
    match s {
        rules::Severity::Info => "info",
        rules::Severity::Minor => "minor",
        rules::Severity::Major => "major",
        rules::Severity::Critical => "critical",
    }
}

async fn review_notes(
    tx: &mut PgConnection,
    pool: &PgPool,
    task: &db::Task,
    p: &db::Project,
    bot: i64,
    review: rules::Review,
) -> std::result::Result<Applied, Rejected> {
    let (target, mr_link) = noteable(pool, task, p).await?;
    let version = task.input.get("version").ok_or(ERROR)?;
    let sha = |k: &str| {
        version
            .get(k)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(Rejected("The merge request version is unknown."))
    };
    let (base, start, head) = (sha("base_sha")?, sha("start_sha")?, sha("head_sha")?);
    let map = diff_map(p.id, base.clone(), head.clone()).await?;
    let mut links = vec![mr_link];
    let mut dropped = false;
    for c in review.comments {
        let new_side = c.side == Side::New;
        let suggestion = c.body.contains("```suggestion");
        let (Some(old_path), Some(&(old_line, new_line))) = (
            map.paths.get(&c.path),
            map.lines.get(&(c.path.clone(), new_side, c.line)),
        ) else {
            dropped = true;
            continue;
        };
        // A suggestion replaces a line of the new version.
        if suggestion && new_line.is_none() {
            dropped = true;
            continue;
        }
        let pos = DiffPosition {
            base_sha: base.clone(),
            start_sha: start.clone(),
            head_sha: head.clone(),
            old_path: old_path.clone(),
            new_path: c.path.clone(),
            old_line,
            new_line,
            position_type: Some("text".into()),
            line_code: None,
            line_range: None,
        };
        let Ok(placed) = place_at(pool, p.id, task.target_id, pos).await else {
            dropped = true;
            continue;
        };
        let body = format!(
            "**{}:** {}",
            severity_label(c.severity),
            rules::redact(&c.body)
        );
        let (discussion, note) =
            notes_db::add(tx, &target, bot, &body, Thread::Start { resolvable: true })
                .await
                .map_err(|_| Rejected("A review comment could not be stored."))?
                .ok_or(Rejected("A review comment could not be stored."))?;
        bigit_db::merge_requests::place(tx, note, &placed.original)
            .await
            .map_err(|_| Rejected("A review comment could not be stored."))?;
        let outdated: &[i64] = if placed.outdated { &[discussion] } else { &[] };
        bigit_db::merge_requests::retrace(tx, &[note], &[placed.current], outdated)
            .await
            .map_err(|_| Rejected("A review comment could not be stored."))?;
        links.push(link("note", note, None, Some(discussion)));
    }
    let mut summary = rules::redact(&review.summary);
    if dropped {
        summary.push_str(DROPPED);
    }
    let (discussion, note) = post(tx, &target, bot, &summary, task.discussion_id).await?;
    links.insert(1, link("note", note, None, Some(discussion)));
    touch(tx, &target).await?;
    Ok(Applied {
        links,
        merge_request: None,
        result: json!({"summary": summary, "dropped_comments": dropped}),
    })
}

/// The branch a draft merge request targets: the failed job's branch for `fix_pipeline`
/// when it still exists, otherwise the default branch.
async fn target_branch(task: &db::Task, p: &db::Project, kind: Kind) -> Result<String> {
    if kind == Kind::FixPipeline
        && let Some(r) = task.input.get("ref").and_then(Value::as_str)
        && bigit_core::refs::valid(r, false)
    {
        let full = format!("refs/heads/{r}");
        let id = p.id;
        if storage::run(move || storage::resolve(id, &full))
            .await
            .is_ok()
        {
            return Ok(r.to_owned());
        }
    }
    Ok(p.default_branch.clone())
}

#[allow(clippy::too_many_arguments)]
async fn draft_mr(
    tx: &mut PgConnection,
    pool: &PgPool,
    task: &db::Task,
    p: &db::Project,
    bot: i64,
    kind: Kind,
    change: rules::Change,
    sha: String,
) -> std::result::Result<Applied, Rejected> {
    let branch = task.branch.clone().ok_or(ERROR)?;
    let full = format!("refs/heads/{branch}");
    let id = p.id;
    let head = storage::run(move || storage::resolve(id, &full))
        .await
        .map_err(|_| Rejected("The agent's branch was not pushed."))?;
    if head != sha {
        return Err(Rejected("The agent's branch does not match its result."));
    }
    let target = target_branch(task, p, kind).await?;
    let requester = db::users(pool, &[task.requested_by])
        .await
        .map_err(|_| Rejected("The requester is unavailable."))?
        .pop()
        .map(|u| u.username)
        .unwrap_or_default();
    let mut links = Vec::new();
    let mut closes = Vec::new();
    let mut origin = String::new();
    match kind {
        Kind::ImplementIssue => {
            let iid = task.input.get("iid").and_then(Value::as_i64).ok_or(ERROR)?;
            let issue = db::issue_by_id(pool, task.target_id)
                .await
                .map_err(|_| Rejected("The issue is unavailable."))?
                .ok_or(Rejected("The issue is unavailable."))?;
            if issue.confidential {
                return Err(Rejected("The issue became confidential."));
            }
            closes.push(issue.id);
            origin = format!("Closes #{iid}");
        }
        Kind::FixPipeline => origin = format!("Fixes the failed job {}.", task.target_id),
        _ => {
            if let Some(v) = task.input.get("vulnerability_id").and_then(Value::as_str) {
                origin = format!("Addresses `{}`.", rules::slug(v, 80));
            }
        }
    }
    let mut title = rules::redact(change.title.trim());
    rules::truncate(&mut title, 200);
    let description = format!(
        "{}\n\n{}\n\n---\n_Opened by bigit-bot for AI task {} requested by {}. Review the changes before marking this merge request ready._",
        rules::redact(&change.description),
        origin,
        task.id,
        requester
    );
    let label = db::ai_label(tx, p.id)
        .await
        .map_err(|_| Rejected("The merge request could not be opened."))?;
    let existing = db::open_mr(tx, p.id, &branch, &target)
        .await
        .map_err(|_| Rejected("The merge request could not be opened."))?;
    let (mr, iid) = match existing {
        Some((mr, iid, _)) => (mr, iid),
        None => create_draft(
            tx,
            &Draft {
                project_id: p.id,
                author: bot,
                title: &title,
                description: &description,
                source: &branch,
                target: &target,
                labels: &[label],
                closes: &closes,
            },
        )
        .await
        .map_err(|s| {
            if s == UNPROCESSABLE {
                Rejected("The agent's branch has no changes.")
            } else {
                Rejected("The merge request could not be opened.")
            }
        })?
        .ok_or(Rejected("The merge request could not be opened."))?,
    };
    links.push(link("merge_request", mr, Some(iid), None));
    links.push(
        json!({"type": "branch", "id": null, "iid": null, "discussion_id": null, "name": branch}),
    );
    if task.target_type == "issue" {
        let target = Noteable {
            project_id: p.id,
            kind: "issue",
            id: task.target_id,
        };
        let body = format!("Opened draft merge request !{iid} for this issue.");
        let (discussion, note) = post(tx, &target, bot, &body, task.discussion_id).await?;
        links.push(link("note", note, None, Some(discussion)));
    }
    Ok(Applied {
        links,
        merge_request: Some(mr),
        result: json!({"title": title, "commit_message": rules::redact(&change.commit_message),
            "branch": branch, "sha": sha}),
    })
}

async fn description(
    tx: &mut PgConnection,
    pool: &PgPool,
    task: &db::Task,
    p: &db::Project,
    bot: i64,
    d: rules::Description,
) -> std::result::Result<Applied, Rejected> {
    let mut title = rules::redact(d.title.trim());
    rules::truncate(&mut title, 255);
    let text = rules::redact(&d.description);
    let result = json!({"title": title, "description": text});
    let apply = task.input.get("apply").and_then(Value::as_bool) == Some(true);
    if task.target_type != "merge_request" || !apply {
        return Ok(Applied {
            links: Vec::new(),
            merge_request: None,
            result,
        });
    }
    let (target, mr_link) = noteable(pool, task, p).await?;
    let iid = task.input.get("iid").and_then(Value::as_i64).ok_or(ERROR)?;
    let m = bigit_db::merge_requests::lock(tx, p.id, iid)
        .await
        .map_err(|_| Rejected("The merge request is unavailable."))?
        .ok_or(Rejected("The merge request is unavailable."))?;
    let may_edit =
        bigit_core::merge_requests::can_update(p.level, m.author_id == task.requested_by);
    if !may_edit || m.state != "opened" || m.id != task.target_id {
        return Ok(Applied {
            links: vec![mr_link],
            merge_request: None,
            result,
        });
    }
    // Keep the draft state as the author set it.
    let new_title = if m.draft {
        bigit_core::merge_requests::draft_title(&title)
    } else {
        bigit_core::merge_requests::ready_title(&title)
    };
    let Some(new_title) = bigit_core::issues::title(&new_title).map(str::to_owned) else {
        return Err(Rejected("The generated title is not valid."));
    };
    if !bigit_core::issues::markdown(&text, true) {
        return Err(Rejected("The generated description is not valid."));
    }
    bigit_db::merge_requests::write(
        tx,
        m.id,
        &bigit_db::merge_requests::Fields {
            title: &new_title,
            description: &text,
            draft: m.draft,
            target_branch: &m.target_branch,
            milestone_id: m.milestone_id,
            squash: m.squash,
            remove_source_branch: m.remove_source_branch,
        },
    )
    .await
    .map_err(|_| Rejected("The merge request could not be updated."))?;
    if new_title != m.title {
        notes_db::system(
            tx,
            &target,
            bot,
            "title",
            &bigit_core::issues::title_note(&m.title, &new_title),
        )
        .await
        .map_err(|_| Rejected("The merge request could not be updated."))?;
    }
    if text != m.description {
        notes_db::system(
            tx,
            &target,
            bot,
            "description",
            bigit_core::issues::DESCRIPTION_NOTE,
        )
        .await
        .map_err(|_| Rejected("The merge request could not be updated."))?;
    }
    Ok(Applied {
        links: vec![mr_link],
        merge_request: Some(m.id),
        result: json!({"title": new_title, "description": text, "applied": true}),
    })
}

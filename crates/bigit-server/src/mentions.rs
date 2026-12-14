//! Side effects of Markdown written on an issue or a merge request: mention to-dos and
//! "mentioned in" cross-reference notes on the issues and merge requests it references.
//! Only targets the writer can read are touched, and only new mentions notify again
//! after an edit.
use crate::markdown::{self, Mentions};
use axum::http::StatusCode;
use bigit_core::issues as rules;
use bigit_db::{
    PgConnection, issues as issue_db, merge_requests as mr_db,
    notes::{self as notes_db, CrossReference},
    todos::{self as todo_db, Origin},
};

type Result<T> = std::result::Result<T, StatusCode>;

fn internal<E>(_: E) -> StatusCode {
    StatusCode::INTERNAL_SERVER_ERROR
}

/// The issue (`kind = "issue"`) or merge request (`"mr"`) the text belongs to.
pub(crate) struct Source<'a> {
    pub kind: &'static str,
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    pub project_path: &'a str,
}

/// Record mentions and cross-references for `text` (written by `actor`, optionally in
/// note `note_id`); `previous` is the text before an edit. Returns the usernames `text`
/// mentions that `previous` did not (they are notified).
pub(crate) async fn record(
    db: &mut PgConnection,
    src: &Source<'_>,
    actor: i64,
    note_id: Option<i64>,
    text: &str,
    previous: Option<&str>,
) -> Result<Vec<String>> {
    let mut texts = vec![text.to_owned()];
    if let Some(p) = previous {
        texts.push(p.to_owned());
    }
    let mut scanned = markdown::mentions(texts).await?.into_iter();
    let refs = scanned.next().unwrap_or_default();
    let old = scanned.next().unwrap_or_default();
    let fresh = |list: &[String]| -> Vec<String> {
        list.iter()
            .filter(|u| !old.users.contains(u))
            .cloned()
            .collect()
    };
    // bigit-bot is never notified or given a to-do; a mention of it starts an AI task
    // from the comment handlers instead.
    let not_bot = |list: Vec<String>| -> Vec<String> {
        list.into_iter()
            .filter(|u| !u.eq_ignore_ascii_case(crate::ai::BOT))
            .collect()
    };
    let users = not_bot(fresh(&refs.users));
    if !users.is_empty() {
        let origin = Origin {
            author: actor,
            project_id: src.project_id,
            target_type: src.kind,
            target_id: src.id,
            note_id,
        };
        todo_db::mentioned(db, &origin, &users, &not_bot(fresh(&refs.direct)))
            .await
            .map_err(internal)?;
    }
    cross_reference(db, src, actor, &refs).await?;
    Ok(users)
}

/// "mentioned in issue #x" / "mentioned in merge request !x" on every issue and merge
/// request referenced from the source that `actor` can read.
async fn cross_reference(
    db: &mut PgConnection,
    src: &Source<'_>,
    actor: i64,
    refs: &Mentions,
) -> Result<()> {
    let split =
        |list: &[(String, i64)]| -> (Vec<String>, Vec<i64>) { list.iter().cloned().unzip() };
    let local = rules::cross_reference_note(src.kind, None, src.iid);
    let remote = rules::cross_reference_note(src.kind, Some(src.project_path), src.iid);
    let r = CrossReference {
        source_type: src.kind,
        source_id: src.id,
        source_project: src.project_id,
        author: actor,
        local_body: &local,
        remote_body: &remote,
    };
    if !refs.issues.is_empty() {
        let (paths, iids) = split(&refs.issues);
        let exclude = if src.kind == "issue" { src.id } else { 0 };
        let targets = issue_db::referenced(db, actor, src.project_id, &paths, &iids, exclude)
            .await
            .map_err(internal)?;
        let pairs: Vec<(i64, i64)> = targets.iter().map(|t| (t.id, t.project_id)).collect();
        if !pairs.is_empty() {
            notes_db::cross_reference(db, &r, "issue", &pairs)
                .await
                .map_err(internal)?;
        }
    }
    if !refs.merge_requests.is_empty() {
        let (paths, iids) = split(&refs.merge_requests);
        let exclude = if src.kind == "mr" { src.id } else { 0 };
        let targets = mr_db::referenced(db, actor, src.project_id, &paths, &iids, exclude)
            .await
            .map_err(internal)?;
        let pairs: Vec<(i64, i64)> = targets.iter().map(|t| (t.id, t.project_id)).collect();
        if !pairs.is_empty() {
            notes_db::cross_reference(db, &r, "mr", &pairs)
                .await
                .map_err(internal)?;
        }
    }
    Ok(())
}

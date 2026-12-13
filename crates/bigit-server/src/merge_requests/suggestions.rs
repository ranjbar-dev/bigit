//! Applying suggestions from diff notes as one commit on the source branch.
//!
//! A suggestion replaces the commented line (widened by `-A+B`) of the new file. The lines
//! it replaces are read from the commit the thread was written on; the batch is applied
//! to the current source head only if those lines are unchanged there (otherwise 409).
//! The commit's author is the suggestion's author (the applier when several authors are
//! batched), its committer the applier. The ref moves through `refs::apply` with the
//! server-commit policy (push access level; the BiGit-created commit is exempt from
//! signature verification).
use super::*;
use axum::extract::Path;
use bigit_db::notes::{self as notes_db, Noteable};
use bigit_git::suggest::{FileEdits, LineEdit};
use std::collections::BTreeMap;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::apply_suggestion(app, apply_one);
    api::apply_suggestions(app, apply_batch)
}

async fn apply_one(
    a: Authorized,
    Path((id, iid, note)): Path<(String, i64, i64)>,
    body: Option<Json<api::ApplySuggestion>>,
) -> Result<Json<api::AppliedSuggestions>> {
    let message = body.and_then(|Json(b)| b.commit_message);
    apply(&a, &id, iid, vec![note], message).await.map(Json)
}

async fn apply_batch(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::ApplySuggestions>,
) -> Result<Json<api::AppliedSuggestions>> {
    apply(&a, &id, iid, input.note_ids, input.commit_message)
        .await
        .map(Json)
}

/// One suggestion with the lines it replaces.
struct Planned {
    path: String,
    /// Where it applies on the source head.
    from: u32,
    to: u32,
    /// Where it was written (on `written_head`).
    written_from: u32,
    written_head: String,
    replacement: Vec<String>,
}

fn range(line: u32, above: u32, below: u32) -> Result<(u32, u32)> {
    let from = line.checked_sub(above).filter(|f| *f >= 1).ok_or(BAD)?;
    let to = line.checked_add(below).ok_or(BAD)?;
    Ok((from, to))
}

fn replacement(text: &str) -> Vec<String> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect()
}

async fn apply(
    a: &Authorized,
    id: &str,
    iid: i64,
    mut ids: Vec<i64>,
    message: Option<String>,
) -> Result<api::AppliedSuggestions> {
    let p = project(a, id, true).await?;
    let m = readable(a, &p, iid).await?;
    if !rules::can_create(p.level) {
        return Err(DENIED);
    }
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() || ids.len() > rules::SUGGESTION_BATCH_MAX || ids.iter().any(|i| *i <= 0) {
        return Err(BAD);
    }
    let message = match message {
        Some(text) if text.trim().is_empty() || text.len() > 64 * 1024 || text.contains('\0') => {
            return Err(BAD);
        }
        Some(text) => Some(text),
        None => None,
    };
    if m.state != "opened" {
        return Err(CONFLICT);
    }
    if branch_head(p.id, &m.source_branch).await? != Some(m.head_sha.clone()) {
        return Err(CONFLICT);
    }
    let notes = db::suggestion_notes(&a.pool, m.id, &ids)
        .await
        .map_err(internal)?;
    if notes.len() != ids.len() {
        return Err(HIDDEN);
    }
    if notes.iter().any(|n| n.applied || n.outdated) {
        return Err(CONFLICT);
    }
    let bodies: Vec<String> = notes.iter().map(|n| n.body.clone()).collect();
    let parsed = tokio::task::spawn_blocking(move || {
        bodies
            .iter()
            .map(|b| bigit_markdown::parse_suggestions(b).unwrap_or_default())
            .collect::<Vec<_>>()
    })
    .await
    .map_err(internal)?;
    let mut planned = Vec::new();
    for (note, suggestions) in notes.iter().zip(parsed) {
        let position = |v: &Option<serde_json::Value>| -> Result<plan::DiffPosition> {
            v.clone()
                .and_then(|v| serde_json::from_value(v).ok())
                .ok_or(BAD)
        };
        let current = position(&note.position)?;
        let written = position(&note.original_position)?;
        if suggestions.is_empty() {
            return Err(BAD);
        }
        if current.head_sha != m.head_sha {
            return Err(CONFLICT);
        }
        let (Some(line), Some(written_line)) = (current.new_line, written.new_line) else {
            // Suggestions apply to lines of the new file only.
            return Err(BAD);
        };
        for s in suggestions {
            let (from, to) = range(line, s.lines_above, s.lines_below)?;
            let (written_from, _) = range(written_line, s.lines_above, s.lines_below)?;
            planned.push(Planned {
                path: current.new_path.clone(),
                from,
                to,
                written_from,
                written_head: written.head_sha.clone(),
                replacement: replacement(&s.text),
            });
        }
    }
    if planned.len() > bigit_git::suggest::MAX_EDITS {
        return Err(BAD);
    }
    let authors: Vec<i64> = notes.iter().map(|n| n.author_id).collect();
    let author_id = if authors.iter().all(|x| *x == authors[0]) {
        authors[0]
    } else {
        a.viewer
    };
    let people = identities(&a.pool, &[a.viewer, author_id]).await?;
    let committer = people.get(&a.viewer).cloned().ok_or(ERROR)?;
    let author = people.get(&author_id).cloned().ok_or(ERROR)?;
    let count = planned.len();
    let (project_id, branch, head) = (p.id, m.source_branch.clone(), m.head_sha.clone());
    let update = storage::run(move || {
        let root = storage::root(project_id)?;
        let reader = bigit_git::read::Reader::open(&root).map_err(|_| ERROR)?;
        let mut files: BTreeMap<String, Vec<LineEdit>> = BTreeMap::new();
        for s in planned {
            let commit = bigit_git::read::oid(&s.written_head).map_err(|_| CONFLICT)?;
            let file = reader
                .file(commit, &s.path, bigit_git::suggest::MAX_FILE)
                .map_err(|_| CONFLICT)?;
            let content = file.content.ok_or(UNPROCESSABLE)?;
            let lines: Vec<&[u8]> = content.split_inclusive(|b| *b == b'\n').collect();
            let len = (s.to - s.from + 1) as usize;
            let start = s.written_from as usize - 1;
            let expected = lines
                .get(start..start + len)
                .ok_or(CONFLICT)?
                .iter()
                .map(|l| {
                    let l = l.strip_suffix(b"\n").unwrap_or(l);
                    let l = l.strip_suffix(b"\r").unwrap_or(l);
                    String::from_utf8(l.to_vec()).map_err(|_| UNPROCESSABLE)
                })
                .collect::<Result<Vec<_>>>()?;
            files.entry(s.path).or_default().push(LineEdit {
                from_line: s.from,
                to_line: s.to,
                expected,
                replacement: s.replacement,
            });
        }
        let files: Vec<FileEdits> = files
            .into_iter()
            .map(|(path, edits)| FileEdits { path, edits })
            .collect();
        let message = message.unwrap_or_else(|| {
            rules::suggestion_commit_message(files.iter().map(|f| f.edits.len()).sum(), files.len())
        });
        bigit_git::suggest::apply_suggestions(
            &root, &branch, &head, &files, &message, &author, &committer,
        )
        .map_err(git_error)
    })
    .await?;
    let sha = update.new_sha.clone();
    crate::refs::apply(
        &a.pool,
        a.viewer,
        p.id,
        update,
        crate::refs::Policy::ServerCommit,
    )
    .await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    db::applied(&mut tx, &ids, a.viewer)
        .await
        .map_err(internal)?;
    let target = Noteable {
        project_id: p.id,
        kind: "mr",
        id: m.id,
    };
    notes_db::system(
        &mut tx,
        &target,
        a.viewer,
        "suggestion",
        &rules::suggestions_note(count),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(api::AppliedSuggestions { sha, note_ids: ids })
}

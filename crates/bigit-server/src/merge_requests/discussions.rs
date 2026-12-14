//! Merge request discussions: general threads and diff threads on a line of a version
//! diff, comments, replies, edits, deletion, resolving, and reactions. A diff position
//! must name an existing version and a line that version's diff shows (its `line_code`);
//! a position on an older version is traced to the latest one right away.
use super::*;
use crate::issues::notes::{
    EmojiName, Page, View, add_reaction, discussion_views, list_reactions, note_views,
    remove_reaction,
};
use axum::extract::{Path, Query};
use bigit_db::notes::{self as store, Noteable, Thread};
use bigit_git::{
    diff::{DiffLimits, LineKind},
    position::{DiffRefs, LinePosition, Traced, Tracer},
};
use serde_json::Value;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::merge_request_discussions(app, discussions);
    app = api::create_merge_request_discussion(app, start_thread);
    app = api::create_merge_request_note(app, comment);
    app = api::reply_merge_request_discussion(app, reply);
    app = api::update_merge_request_note(app, edit);
    app = api::delete_merge_request_note(app, remove);
    app = api::resolve_merge_request_discussion(app, resolve);
    app = api::merge_request_reactions(app, reactions);
    app = api::add_merge_request_reaction(app, react);
    app = api::remove_merge_request_reaction(app, unreact);
    app = api::merge_request_note_reactions(app, note_reactions);
    app = api::add_merge_request_note_reaction(app, react_note);
    api::remove_merge_request_note_reaction(app, unreact_note)
}

fn view<'a>(a: &Authorized, p: &'a Project) -> View<'a> {
    View {
        viewer: a.viewer,
        project: (p.id, &p.full_path),
        mr: true,
    }
}

async fn discussions(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = project(&a, &id, false).await?;
    let m = readable(&a, &p, iid).await?;
    let (after, size) = page.bounds()?;
    let rows = store::discussions(&a.pool, "mr", m.id, a.viewer, after, size + 1)
        .await
        .map_err(internal)?;
    let views = discussion_views(&a.pool, &view(&a, &p), rows).await?;
    paged(views, size, |d| d.id.to_string(), &uri)
}

/// A validated diff position: as written, and traced to the latest version.
pub(crate) struct Placed {
    pub(crate) original: Value,
    pub(crate) current: Value,
    pub(crate) outdated: bool,
}

fn position_json(
    refs: (&str, &str, &str),
    old_path: &str,
    new_path: &str,
    old_line: Option<u32>,
    new_line: Option<u32>,
    line_code: Option<String>,
    line_range: Option<plan::LineRange>,
) -> Result<Value> {
    serde_json::to_value(plan::DiffPosition {
        base_sha: refs.0.to_owned(),
        start_sha: refs.1.to_owned(),
        head_sha: refs.2.to_owned(),
        old_path: old_path.to_owned(),
        new_path: new_path.to_owned(),
        old_line,
        new_line,
        position_type: Some("text".into()),
        line_code,
        line_range,
    })
    .map_err(internal)
}

/// The most diff lines one comment may span.
const MAX_RANGE_LINES: usize = 1000;

fn point(
    old_line: Option<u32>,
    new_line: Option<u32>,
    line_code: Option<String>,
) -> plan::LineRangePoint {
    plan::LineRangePoint {
        old_line,
        new_line,
        line_code,
        line_type: match (old_line, new_line) {
            (Some(_), None) => Some("old".into()),
            (None, Some(_)) => Some("new".into()),
            _ => None,
        },
    }
}

/// A range between two traced lines (line codes are only kept for the written version).
pub(super) fn range(start: &LinePosition, end: &LinePosition) -> plan::LineRange {
    plan::LineRange {
        start: point(start.old_line, start.new_line, None),
        end: point(end.old_line, end.new_line, None),
    }
}

/// Whether diff line `l` is the line `(old, new)` names (added, removed or context).
fn is_line(l: &bigit_git::diff::DiffLine, old: Option<u32>, new: Option<u32>) -> bool {
    match (old, new) {
        (None, Some(n)) => l.kind == LineKind::Added && l.new_line == Some(n),
        (Some(o), None) => l.kind == LineKind::Removed && l.old_line == Some(o),
        (o, n) => l.kind == LineKind::Context && l.old_line == o && l.new_line == n,
    }
}

async fn place(a: &Authorized, p: &Project, m: &Row, pos: plan::DiffPosition) -> Result<Placed> {
    place_at(&a.pool, p.id, m.id, pos).await
}

/// Validates a diff position of merge request `mr` (also used for bigit-bot's review
/// comments): the version must exist and the line must be one its diff shows.
pub(crate) async fn place_at(
    pool: &PgPool,
    project_id: i64,
    mr: i64,
    pos: plan::DiffPosition,
) -> Result<Placed> {
    if pos.position_type.as_deref().is_some_and(|t| t != "text")
        || !bigit_git::tree_path_valid(&pos.old_path)
        || !bigit_git::tree_path_valid(&pos.new_path)
        || (pos.old_line.is_none() && pos.new_line.is_none())
        || pos.old_line == Some(0)
        || pos.new_line == Some(0)
    {
        return Err(BAD);
    }
    // A range ends on the position's own line and starts on a real line.
    let start_point = match pos.line_range {
        Some(r) => {
            if (r.end.old_line, r.end.new_line) != (pos.old_line, pos.new_line)
                || (r.start.old_line.is_none() && r.start.new_line.is_none())
                || r.start.old_line == Some(0)
                || r.start.new_line == Some(0)
            {
                return Err(BAD);
            }
            Some((r.start.old_line, r.start.new_line))
        }
        None => None,
    };
    let versions = db::versions(pool, mr).await.map_err(internal)?;
    let latest = versions.first().ok_or(ERROR)?;
    let version = versions
        .iter()
        .find(|v| {
            v.head_sha == pos.head_sha && v.base_sha == pos.base_sha && v.start_sha == pos.start_sha
        })
        .ok_or(BAD)?;
    let version_refs = (
        version.base_sha.clone(),
        version.start_sha.clone(),
        version.head_sha.clone(),
    );
    let old = DiffRefs {
        base_sha: version.base_sha.clone(),
        head_sha: version.head_sha.clone(),
    };
    let new = DiffRefs {
        base_sha: latest.base_sha.clone(),
        head_sha: latest.head_sha.clone(),
    };
    let latest_refs = (
        latest.base_sha.clone(),
        latest.start_sha.clone(),
        latest.head_sha.clone(),
    );
    let line = LinePosition {
        old_path: pos.old_path,
        new_path: pos.new_path,
        old_line: pos.old_line,
        new_line: pos.new_line,
    };
    let (code, written_range, written, traced) = storage::run(move || {
        let root = storage::root(project_id)?;
        let file = bigit_git::diff::file_diff(
            &root,
            &old.base_sha,
            &old.head_sha,
            &line.old_path,
            &line.new_path,
            &DiffLimits::default(),
        )
        .map_err(|e| match e {
            bigit_git::Error::NotFound => BAD,
            e => git_error(e),
        })?;
        let lines: Vec<&bigit_git::diff::DiffLine> =
            file.hunks.iter().flat_map(|h| &h.lines).collect();
        let end = lines
            .iter()
            .position(|l| is_line(l, line.old_line, line.new_line))
            .ok_or(BAD)?;
        let code = lines[end].line_code.clone();
        // The start must be a line of the same file diff, at most MAX_RANGE_LINES before.
        let written_range = match start_point {
            Some((o, n)) => {
                let start = lines.iter().position(|l| is_line(l, o, n)).ok_or(BAD)?;
                if start > end || end - start >= MAX_RANGE_LINES {
                    return Err(BAD);
                }
                Some(plan::LineRange {
                    start: point(o, n, Some(lines[start].line_code.clone())),
                    end: point(line.old_line, line.new_line, Some(code.clone())),
                })
            }
            None => None,
        };
        let start_line = start_point.map(|(o, n)| LinePosition {
            old_path: line.old_path.clone(),
            new_path: line.new_path.clone(),
            old_line: o,
            new_line: n,
        });
        if old == new {
            return Ok((
                code,
                written_range.clone(),
                line.clone(),
                Some((line, written_range)),
            ));
        }
        let mut tracer = Tracer::new(&root, old, new).map_err(git_error)?;
        let traced = match tracer.trace(&line) {
            Ok(Traced::Current(moved)) => {
                let moved_range = match start_line.map(|s| tracer.trace(&s)) {
                    Some(Ok(Traced::Current(s))) if s.new_path == moved.new_path => {
                        Some(range(&s, &moved))
                    }
                    _ => None,
                };
                Some((moved, moved_range))
            }
            Ok(Traced::Outdated) | Err(bigit_git::Error::Limit) => None,
            Err(e) => return Err(git_error(e)),
        };
        Ok((code, written_range, line, traced))
    })
    .await?;
    let same_version = version_refs == latest_refs;
    let original = position_json(
        (&version_refs.0, &version_refs.1, &version_refs.2),
        &written.old_path,
        &written.new_path,
        written.old_line,
        written.new_line,
        Some(code.clone()),
        written_range,
    )?;
    Ok(match traced {
        Some((l, line_range)) => Placed {
            current: position_json(
                (&latest_refs.0, &latest_refs.1, &latest_refs.2),
                &l.old_path,
                &l.new_path,
                l.old_line,
                l.new_line,
                same_version.then_some(code),
                line_range,
            )?,
            original,
            outdated: false,
        },
        None => Placed {
            current: original.clone(),
            original,
            outdated: true,
        },
    })
}

/// Validate, then store a note with its activity event, mention to-dos and
/// cross-references, resolving the author's own to-dos for the merge request.
async fn post(
    a: &Authorized,
    id: &str,
    iid: i64,
    body: String,
    thread: Thread,
    position: Option<plan::DiffPosition>,
) -> Result<(Project, Row, i64, i64)> {
    let p = project(a, id, true).await?;
    let m = readable(a, &p, iid).await?;
    if !issue_rules::markdown(&body, false) {
        return Err(BAD);
    }
    let placed = match position {
        Some(pos) => Some(place(a, &p, &m, pos).await?),
        None => None,
    };
    a.limit(Bucket::Note).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let target = Noteable {
        project_id: p.id,
        kind: "mr",
        id: m.id,
    };
    let (discussion, note) = store::add(&mut tx, &target, a.viewer, &body, thread)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if let Some(placed) = placed {
        db::place(&mut tx, note, &placed.original)
            .await
            .map_err(internal)?;
        let outdated: &[i64] = if placed.outdated { &[discussion] } else { &[] };
        db::retrace(&mut tx, &[note], &[placed.current], outdated)
            .await
            .map_err(internal)?;
    }
    db::touch(&mut tx, m.id).await.map_err(internal)?;
    bigit_db::issues::event(
        &mut tx,
        a.viewer,
        p.id,
        "commented",
        "note",
        note,
        serde_json::json!({"noteable_type":"merge_request","iid":iid}),
    )
    .await
    .map_err(internal)?;
    bigit_db::todos::resolve_for(&mut tx, a.viewer, "mr", m.id)
        .await
        .map_err(internal)?;
    let source = crate::mentions::Source {
        kind: "mr",
        id: m.id,
        iid,
        project_id: p.id,
        project_path: &p.full_path,
    };
    let mentioned =
        crate::mentions::record(&mut tx, &source, a.viewer, Some(note), &body, None).await?;
    let notice = bigit_db::notifications::Notice {
        note_id: Some(note),
        mentioned: &mentioned,
        ..super::notice("new_note", a.viewer, p.id, m.id)
    };
    crate::notify::queue(&mut tx, notice).await?;
    bigit_db::webhooks::emit_note(&mut tx, note)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if crate::ai::asks_bot(&body).await {
        let comment = crate::ai::Mention {
            kind: "mr",
            project_id: p.id,
            target_id: m.id,
            iid,
            note_id: note,
            discussion_id: discussion,
        };
        crate::ai::mentioned(&a.pool, comment, a.viewer, &body).await;
    }
    Ok((p, m, discussion, note))
}

pub(super) async fn one_note(
    a: &Authorized,
    p: &Project,
    mr: i64,
    note: i64,
) -> Result<Json<plan::Note>> {
    let row = store::note(&a.pool, "mr", mr, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    note_views(&a.pool, &view(a, p), vec![row])
        .await?
        .pop()
        .map(Json)
        .ok_or(ERROR)
}

async fn start_thread(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::CreateMergeRequestDiscussion>,
) -> Result<Json<plan::Discussion>> {
    let (p, m, discussion, _) = post(
        &a,
        &id,
        iid,
        input.body,
        Thread::Start { resolvable: true },
        input.position,
    )
    .await?;
    let rows = store::discussions(&a.pool, "mr", m.id, a.viewer, discussion - 1, 1)
        .await
        .map_err(internal)?;
    discussion_views(&a.pool, &view(&a, &p), rows)
        .await?
        .pop()
        .filter(|d| d.id == discussion)
        .map(Json)
        .ok_or(ERROR)
}

async fn comment(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<plan::NoteBody>,
) -> Result<Json<plan::Note>> {
    let (p, m, _, note) = post(&a, &id, iid, input.body, Thread::Individual, None).await?;
    one_note(&a, &p, m.id, note).await
}

async fn reply(
    a: Authorized,
    Path((id, iid, discussion)): Path<(String, i64, i64)>,
    Json(input): Json<plan::NoteBody>,
) -> Result<Json<plan::Note>> {
    let (p, m, _, note) = post(&a, &id, iid, input.body, Thread::Reply(discussion), None).await?;
    one_note(&a, &p, m.id, note).await
}

/// A user note of a readable merge request that the viewer may modify (author or
/// Maintainer+).
pub(super) async fn modifiable(
    a: &Authorized,
    id: &str,
    iid: i64,
    note: i64,
) -> Result<(Project, Row, store::Note)> {
    let p = project(a, id, true).await?;
    let m = readable(a, &p, iid).await?;
    let row = store::note(&a.pool, "mr", m.id, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if row.system {
        return Err(HIDDEN);
    }
    if !issue_rules::can_modify_note(p.level, row.author_id == a.viewer) {
        return Err(DENIED);
    }
    Ok((p, m, row))
}

async fn edit(
    a: Authorized,
    Path((id, iid, note)): Path<(String, i64, i64)>,
    Json(input): Json<plan::NoteBody>,
) -> Result<Json<plan::Note>> {
    let (p, m, _) = modifiable(&a, &id, iid, note).await?;
    if !issue_rules::markdown(&input.body, false) {
        return Err(BAD);
    }
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let previous = store::lock(&mut tx, "mr", m.id, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if previous != input.body {
        store::edit(&mut tx, note, &input.body)
            .await
            .map_err(internal)?;
        let source = crate::mentions::Source {
            kind: "mr",
            id: m.id,
            iid,
            project_id: p.id,
            project_path: &p.full_path,
        };
        crate::mentions::record(
            &mut tx,
            &source,
            a.viewer,
            Some(note),
            &input.body,
            Some(&previous),
        )
        .await?;
    }
    tx.commit().await.map_err(internal)?;
    one_note(&a, &p, m.id, note).await
}

async fn remove(a: Authorized, Path((id, iid, note)): Path<(String, i64, i64)>) -> Result<Status> {
    let (_, m, _) = modifiable(&a, &id, iid, note).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !store::delete(&mut tx, "mr", m.id, note)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    tx.commit().await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

/// Resolving needs the right to update the merge request (its author or Developer+).
async fn resolve(
    a: Authorized,
    Path((id, iid, discussion)): Path<(String, i64, i64)>,
    Json(input): Json<plan::ResolveDiscussion>,
) -> Result<Json<plan::Discussion>> {
    let p = project(&a, &id, true).await?;
    let m = readable(&a, &p, iid).await?;
    if !rules::can_resolve(p.level, m.author_id == a.viewer) {
        return Err(DENIED);
    }
    match store::resolve(&a.pool, "mr", m.id, discussion, a.viewer, input.resolved)
        .await
        .map_err(internal)?
    {
        store::Resolution::Missing => Err(HIDDEN),
        store::Resolution::NotResolvable => Err(BAD),
        store::Resolution::Done(row) => discussion_views(&a.pool, &view(&a, &p), vec![row])
            .await?
            .pop()
            .map(Json)
            .ok_or(ERROR),
    }
}

/// The reaction target: the merge request, or one of its user notes.
async fn reaction_target(
    a: &Authorized,
    id: &str,
    iid: i64,
    note: Option<i64>,
    write: bool,
) -> Result<(&'static str, i64)> {
    let p = project(a, id, write).await?;
    let m = readable(a, &p, iid).await?;
    let Some(note) = note else {
        return Ok(("mr", m.id));
    };
    let row = store::note(&a.pool, "mr", m.id, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if row.system {
        return Err(HIDDEN);
    }
    Ok(("note", row.id))
}

async fn reactions(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let target = reaction_target(&a, &id, iid, None, false).await?;
    list_reactions(a, target, page, uri).await
}
async fn react(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<plan::CreateReaction>,
) -> Result<Json<plan::Reaction>> {
    let target = reaction_target(&a, &id, iid, None, true).await?;
    add_reaction(a, target, &input.name).await
}
async fn unreact(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(q): Query<EmojiName>,
) -> Result<Status> {
    let target = reaction_target(&a, &id, iid, None, true).await?;
    remove_reaction(a, target, &q.name).await
}
async fn note_reactions(
    a: Authorized,
    Path((id, iid, note)): Path<(String, i64, i64)>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let target = reaction_target(&a, &id, iid, Some(note), false).await?;
    list_reactions(a, target, page, uri).await
}
async fn react_note(
    a: Authorized,
    Path((id, iid, note)): Path<(String, i64, i64)>,
    Json(input): Json<plan::CreateReaction>,
) -> Result<Json<plan::Reaction>> {
    let target = reaction_target(&a, &id, iid, Some(note), true).await?;
    add_reaction(a, target, &input.name).await
}
async fn unreact_note(
    a: Authorized,
    Path((id, iid, note)): Path<(String, i64, i64)>,
    Query(q): Query<EmojiName>,
) -> Result<Status> {
    let target = reaction_target(&a, &id, iid, Some(note), true).await?;
    remove_reaction(a, target, &q.name).await
}

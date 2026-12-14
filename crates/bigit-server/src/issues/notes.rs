//! Discussions, notes and reactions on issues. The data layer is keyed by
//! `(noteable_type, noteable_id)`; merge requests add their own routes on top of the same
//! functions with `kind = "mr"`.
use super::*;
use axum::extract::{Path, Query};
use bigit_db::notes::{self as store, Noteable, Thread};
use serde::Deserialize;

pub(super) fn register(mut app: axum::Router) -> axum::Router {
    app = api::issue_discussions(app, discussions);
    app = api::create_issue_discussion(app, start_thread);
    app = api::create_issue_note(app, comment);
    app = api::reply_issue_discussion(app, reply);
    app = api::update_issue_note(app, edit);
    app = api::delete_issue_note(app, remove);
    app = api::resolve_issue_discussion(app, resolve);
    app = api::issue_reactions(app, issue_reactions);
    app = api::add_issue_reaction(app, react_issue);
    app = api::remove_issue_reaction(app, unreact_issue);
    app = api::note_reactions(app, note_reactions);
    app = api::add_note_reaction(app, react_note);
    api::remove_note_reaction(app, unreact_note)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
    cursor: Option<i64>,
    per_page: Option<i64>,
}
impl Page {
    pub(crate) fn bounds(&self) -> Result<(i64, i64)> {
        let after = self.cursor.unwrap_or(0);
        if after < 0 {
            return Err(BAD);
        }
        Ok((after, page_size(self.per_page)?))
    }
}

/// How notes are rendered: for whom, in which project, and whether merge request fields
/// (positions, suggestions, outdated threads) apply.
pub(crate) struct View<'a> {
    pub viewer: i64,
    pub project: (i64, &'a str),
    pub mr: bool,
}

impl<'a> View<'a> {
    fn issue(a: &Authorized, scope: &'a Scope) -> Self {
        Self {
            viewer: a.viewer,
            project: (scope.id, &scope.full_path),
            mr: false,
        }
    }
}

pub(crate) async fn note_views(
    pool: &PgPool,
    v: &View<'_>,
    rows: Vec<store::Note>,
) -> Result<Vec<api::Note>> {
    let users = Users::load(pool, rows.iter().map(|n| n.author_id).collect()).await?;
    let user_notes: Vec<i64> = rows.iter().filter(|n| !n.system).map(|n| n.id).collect();
    let mut award_map = super::awards(pool, "note", &user_notes, v.viewer).await?;
    let ctx = crate::markdown::Context {
        viewer: v.viewer,
        project: Some(v.project),
    };
    let html =
        crate::markdown::render(pool, &ctx, rows.iter().map(|n| n.body.clone()).collect()).await?;
    rows.into_iter()
        .zip(html)
        .map(|(n, body_html)| {
            Ok(api::Note {
                author: users.get(n.author_id)?,
                position: if v.mr {
                    n.position.and_then(|p| serde_json::from_value(p).ok())
                } else {
                    None
                },
                suggestion_applied_at: if v.mr { n.suggestion_applied_at } else { None },
                award_emoji: award_map.remove(&n.id).unwrap_or_default(),
                id: n.id,
                discussion_id: n.discussion_id,
                body: n.body,
                body_html,
                system: n.system,
                system_action: n.system_action,
                created_at: n.created_at,
                updated_at: n.updated_at,
                edited_at: n.edited_at,
            })
        })
        .collect()
}

pub(crate) async fn discussion_views(
    pool: &PgPool,
    v: &View<'_>,
    rows: Vec<store::Discussion>,
) -> Result<Vec<api::Discussion>> {
    let ids: Vec<i64> = rows.iter().map(|d| d.id).collect();
    let notes = note_views(pool, v, store::notes(pool, &ids).await.map_err(internal)?).await?;
    let resolvers =
        Users::load(pool, rows.iter().filter_map(|d| d.resolved_by_id).collect()).await?;
    let mut grouped: HashMap<i64, Vec<api::Note>> = HashMap::new();
    for n in notes {
        grouped.entry(n.discussion_id).or_default().push(n);
    }
    rows.into_iter()
        .map(|d| {
            Ok(api::Discussion {
                resolved_by: d.resolved_by_id.map(|id| resolvers.get(id)).transpose()?,
                notes: grouped.remove(&d.id).unwrap_or_default(),
                id: d.id,
                individual_note: d.individual_note,
                outdated: v.mr.then_some(d.outdated),
                resolvable: d.resolvable,
                resolved: d.resolved,
                resolved_at: d.resolved_at,
            })
        })
        .collect()
}

async fn discussions(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let scope = project(&a, &id, false, true).await?;
    let (issue, _) = readable_issue(&a, &scope, iid).await?;
    let (after, size) = page.bounds()?;
    let rows = store::discussions(&a.pool, "issue", issue.id, a.viewer, after, size + 1)
        .await
        .map_err(internal)?;
    let views = discussion_views(&a.pool, &View::issue(&a, &scope), rows).await?;
    paged(views, size, |d| d.id.to_string(), &uri)
}

/// Validate, then store a note with its activity event, mention to-dos and
/// cross-references, resolving the author's own to-dos for the issue.
async fn post(
    a: &Authorized,
    id: &str,
    iid: i64,
    body: String,
    thread: Thread,
) -> Result<(Scope, i64, i64)> {
    let scope = project(a, id, true, true).await?;
    let (issue, _) = readable_issue(a, &scope, iid).await?;
    if !rules::markdown(&body, false) {
        return Err(BAD);
    }
    a.limit(crate::namespaces::Bucket::Note).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let target = Noteable {
        project_id: scope.id,
        kind: "issue",
        id: issue.id,
    };
    let (discussion, note) = store::add(&mut tx, &target, a.viewer, &body, thread)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    db::touch(&mut tx, issue.id).await.map_err(internal)?;
    db::event(
        &mut tx,
        a.viewer,
        scope.id,
        "commented",
        "note",
        note,
        serde_json::json!({"noteable_type":"issue","iid":iid}),
    )
    .await
    .map_err(internal)?;
    bigit_db::todos::resolve_for(&mut tx, a.viewer, "issue", issue.id)
        .await
        .map_err(internal)?;
    let mentioned = super::service::mentions(
        &mut tx,
        &scope,
        a.viewer,
        (issue.id, iid),
        Some(note),
        &body,
        None,
    )
    .await?;
    crate::notify::queue(
        &mut tx,
        bigit_db::notifications::Notice {
            note_id: Some(note),
            mentioned: &mentioned,
            ..super::service::notice("new_note", a.viewer, scope.id, issue.id)
        },
    )
    .await?;
    bigit_db::webhooks::emit_note(&mut tx, note)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if crate::ai::asks_bot(&body).await {
        let comment = crate::ai::Mention {
            kind: "issue",
            project_id: scope.id,
            target_id: issue.id,
            iid,
            note_id: note,
            discussion_id: discussion,
        };
        crate::ai::mentioned(&a.pool, comment, a.viewer, &body).await;
    }
    Ok((scope, discussion, note))
}

pub(super) async fn one_note(
    a: &Authorized,
    scope: &Scope,
    issue: i64,
    note: i64,
) -> Result<Json<api::Note>> {
    let row = store::note(&a.pool, "issue", issue, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    note_views(&a.pool, &View::issue(a, scope), vec![row])
        .await?
        .pop()
        .map(Json)
        .ok_or(ERROR)
}

async fn issue_id(a: &Authorized, scope: &Scope, iid: i64) -> Result<(i64, bool)> {
    readable_issue(a, scope, iid)
        .await
        .map(|(i, involved)| (i.id, involved))
}

async fn start_thread(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::NoteBody>,
) -> Result<Json<api::Discussion>> {
    let (scope, discussion, _) =
        post(&a, &id, iid, input.body, Thread::Start { resolvable: true }).await?;
    let (issue, _) = issue_id(&a, &scope, iid).await?;
    let rows = store::discussions(&a.pool, "issue", issue, a.viewer, discussion - 1, 1)
        .await
        .map_err(internal)?;
    discussion_views(&a.pool, &View::issue(&a, &scope), rows)
        .await?
        .pop()
        .filter(|d| d.id == discussion)
        .map(Json)
        .ok_or(ERROR)
}

async fn comment(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::NoteBody>,
) -> Result<Json<api::Note>> {
    let (scope, _, note) = post(&a, &id, iid, input.body, Thread::Individual).await?;
    let (issue, _) = issue_id(&a, &scope, iid).await?;
    one_note(&a, &scope, issue, note).await
}

async fn reply(
    a: Authorized,
    Path((id, iid, discussion)): Path<(String, i64, i64)>,
    Json(input): Json<api::NoteBody>,
) -> Result<Json<api::Note>> {
    let (scope, _, note) = post(&a, &id, iid, input.body, Thread::Reply(discussion)).await?;
    let (issue, _) = issue_id(&a, &scope, iid).await?;
    one_note(&a, &scope, issue, note).await
}

/// A user note of a readable issue that the viewer may modify (author or Maintainer+).
pub(super) async fn modifiable(
    a: &Authorized,
    id: &str,
    iid: i64,
    note: i64,
) -> Result<(Scope, i64, store::Note)> {
    let scope = project(a, id, true, true).await?;
    let (issue, _) = issue_id(a, &scope, iid).await?;
    let row = store::note(&a.pool, "issue", issue, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if row.system {
        return Err(HIDDEN);
    }
    if !rules::can_modify_note(scope.level, row.author_id == a.viewer) {
        return Err(DENIED);
    }
    Ok((scope, issue, row))
}

async fn edit(
    a: Authorized,
    Path((id, iid, note)): Path<(String, i64, i64)>,
    Json(input): Json<api::NoteBody>,
) -> Result<Json<api::Note>> {
    let (scope, issue, _) = modifiable(&a, &id, iid, note).await?;
    if !rules::markdown(&input.body, false) {
        return Err(BAD);
    }
    let mut tx = a.pool.begin().await.map_err(internal)?;
    let previous = store::lock(&mut tx, "issue", issue, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if previous != input.body {
        store::edit(&mut tx, note, &input.body)
            .await
            .map_err(internal)?;
        super::service::mentions(
            &mut tx,
            &scope,
            a.viewer,
            (issue, iid),
            Some(note),
            &input.body,
            Some(&previous),
        )
        .await?;
    }
    tx.commit().await.map_err(internal)?;
    one_note(&a, &scope, issue, note).await
}

async fn remove(a: Authorized, Path((id, iid, note)): Path<(String, i64, i64)>) -> Result<Status> {
    let (_, issue, _) = modifiable(&a, &id, iid, note).await?;
    let mut tx = a.pool.begin().await.map_err(internal)?;
    if !store::delete(&mut tx, "issue", issue, note)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    tx.commit().await.map_err(internal)?;
    Ok(Status::NO_CONTENT)
}

/// Resolving needs the right to update the issue (author, assignee or Reporter+).
async fn resolve(
    a: Authorized,
    Path((id, iid, discussion)): Path<(String, i64, i64)>,
    Json(input): Json<api::ResolveDiscussion>,
) -> Result<Json<api::Discussion>> {
    let scope = project(&a, &id, true, true).await?;
    let (issue, involved) = issue_id(&a, &scope, iid).await?;
    if !rules::can_update_issue(scope.level, involved) {
        return Err(DENIED);
    }
    match store::resolve(
        &a.pool,
        "issue",
        issue,
        discussion,
        a.viewer,
        input.resolved,
    )
    .await
    .map_err(internal)?
    {
        store::Resolution::Missing => Err(HIDDEN),
        store::Resolution::NotResolvable => Err(BAD),
        store::Resolution::Done(row) => {
            discussion_views(&a.pool, &View::issue(&a, &scope), vec![row])
                .await?
                .pop()
                .map(Json)
                .ok_or(ERROR)
        }
    }
}

// ---------------------------------------------------------------------------------------
// Reactions.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmojiName {
    pub(crate) name: String,
}

/// The reaction target: the issue, or one of its user notes.
async fn reaction_target(
    a: &Authorized,
    id: &str,
    iid: i64,
    note: Option<i64>,
    write: bool,
) -> Result<(&'static str, i64)> {
    let scope = project(a, id, write, true).await?;
    let (issue, _) = issue_id(a, &scope, iid).await?;
    let Some(note) = note else {
        return Ok(("issue", issue));
    };
    let row = store::note(&a.pool, "issue", issue, note)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if row.system {
        return Err(HIDDEN);
    }
    Ok(("note", row.id))
}

pub(crate) async fn list_reactions(
    a: Authorized,
    target: (&str, i64),
    page: Page,
    uri: OriginalUri,
) -> Result<Response> {
    let (after, size) = page.bounds()?;
    let rows = store::reactions(&a.pool, target.0, target.1, after, size + 1)
        .await
        .map_err(internal)?;
    let users = Users::load(&a.pool, rows.iter().map(|r| r.user_id).collect()).await?;
    let views = rows
        .into_iter()
        .map(|r| {
            Ok(api::Reaction {
                user: users.get(r.user_id)?,
                id: r.id,
                name: r.emoji,
                created_at: r.created_at,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    paged(views, size, |r| r.id.to_string(), &uri)
}

pub(crate) async fn add_reaction(
    a: Authorized,
    target: (&str, i64),
    name: &str,
) -> Result<Json<api::Reaction>> {
    if !rules::emoji(name) {
        return Err(BAD);
    }
    a.limit(crate::namespaces::Bucket::Reaction).await?;
    let row = store::react(&a.pool, a.viewer, target.0, target.1, name)
        .await
        .map_err(internal)?
        .ok_or(Status::CONFLICT)?;
    let users = Users::load(&a.pool, vec![a.viewer]).await?;
    Ok(Json(api::Reaction {
        user: users.get(a.viewer)?,
        id: row.id,
        name: row.emoji,
        created_at: row.created_at,
    }))
}

pub(crate) async fn remove_reaction(
    a: Authorized,
    target: (&str, i64),
    name: &str,
) -> Result<Status> {
    if !rules::emoji(name) {
        return Err(BAD);
    }
    if !store::unreact(&a.pool, a.viewer, target.0, target.1, name)
        .await
        .map_err(internal)?
    {
        return Err(HIDDEN);
    }
    Ok(Status::NO_CONTENT)
}

async fn issue_reactions(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let target = reaction_target(&a, &id, iid, None, false).await?;
    list_reactions(a, target, page, uri).await
}
async fn react_issue(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
    Json(input): Json<api::CreateReaction>,
) -> Result<Json<api::Reaction>> {
    let target = reaction_target(&a, &id, iid, None, true).await?;
    add_reaction(a, target, &input.name).await
}
async fn unreact_issue(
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
    Json(input): Json<api::CreateReaction>,
) -> Result<Json<api::Reaction>> {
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

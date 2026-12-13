//! Issue writes. Each change, its system notes, activity event, to-dos and
//! cross-references commit in one transaction (GitLab's Issues::UpdateService semantics).
use super::*;
use bigit_core::references::{self, References};
use bigit_db::PgConnection;
use bigit_db::{
    notes::{self as notes_db, CrossReference, Noteable},
    todos::{self as todo_db, Origin},
};

/// A validated change set. `None` leaves a field untouched.
#[derive(Default)]
pub(super) struct Patch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub confidential: Option<bool>,
    /// `Some(true)` closes, `Some(false)` reopens.
    pub closed: Option<bool>,
    pub labels: Option<Vec<String>>,
    pub add_labels: Vec<String>,
    pub remove_labels: Vec<String>,
    pub assignees: Option<Vec<i64>>,
    /// `Some(None)` removes the milestone.
    pub milestone: Option<Option<i64>>,
    /// `Some(None)` removes the due date.
    pub due_date: Option<Option<String>>,
}

impl Patch {
    fn touches_content(&self) -> bool {
        self.title.is_some()
            || self.description.is_some()
            || self.confidential.is_some()
            || self.closed.is_some()
    }
    pub(super) fn touches_metadata(&self) -> bool {
        self.labels.is_some()
            || !self.add_labels.is_empty()
            || !self.remove_labels.is_empty()
            || self.assignees.is_some()
            || self.milestone.is_some()
            || self.due_date.is_some()
    }
}

pub(super) fn label_list(names: Option<Vec<String>>) -> Result<Vec<String>> {
    let names = names.unwrap_or_default();
    if names.len() > rules::LABELS_MAX {
        return Err(BAD);
    }
    let mut out: Vec<String> = Vec::with_capacity(names.len());
    for n in &names {
        let n = rules::label_name(n).ok_or(BAD)?;
        if !out.iter().any(|o| o == n) {
            out.push(n.to_owned());
        }
    }
    Ok(out)
}

pub(super) fn assignee_list(ids: Option<Vec<i64>>) -> Result<Option<Vec<i64>>> {
    let Some(mut ids) = ids else { return Ok(None) };
    if ids.len() > rules::ASSIGNEES_MAX || ids.iter().any(|&id| id <= 0) {
        return Err(BAD);
    }
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(*id));
    Ok(Some(ids))
}

pub(super) fn due_date(value: Option<String>) -> Result<Option<Option<String>>> {
    match value {
        None => Ok(None),
        Some(d) if d.is_empty() => Ok(Some(None)),
        Some(d) if rules::date(&d) => Ok(Some(Some(d))),
        Some(_) => Err(BAD),
    }
}

pub(super) fn state_event(value: Option<&str>) -> Result<Option<bool>> {
    match value {
        None => Ok(None),
        Some("close") => Ok(Some(true)),
        Some("reopen") => Ok(Some(false)),
        Some(_) => Err(BAD),
    }
}

/// Resolve label names to `(id, title)` in the given order. Unknown names are an error.
async fn resolve(
    db: &mut PgConnection,
    scope: &Scope,
    names: &[String],
) -> Result<Vec<(i64, String)>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let found = db::resolve_labels(db, scope.id, scope.namespace_id, names)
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

async fn validated_assignees(
    db: &mut PgConnection,
    scope: &Scope,
    ids: &[i64],
) -> Result<Vec<db::Named>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let found = db::assignable(db, scope.id, scope.namespace_id, ids)
        .await
        .map_err(internal)?;
    if found.len() != ids.len() {
        return Err(BAD);
    }
    // Keep the requested order.
    Ok(ids
        .iter()
        .filter_map(|id| found.iter().find(|u| u.id == *id))
        .map(|u| db::Named {
            id: u.id,
            name: u.name.clone(),
        })
        .collect())
}

/// Mention to-dos and cross-references for Markdown written by `actor` on an issue.
/// `previous` holds the text before an edit: only new mentions notify again.
pub(super) async fn mentions(
    db: &mut PgConnection,
    scope: &Scope,
    actor: i64,
    issue: (i64, i64),
    note_id: Option<i64>,
    text: &str,
    previous: Option<&str>,
) -> Result<()> {
    let refs = references::extract(text);
    let old = previous.map(references::extract).unwrap_or_default();
    let fresh = |list: &[String]| -> Vec<String> {
        list.iter()
            .filter(|u| !old.users.iter().any(|o| o.eq_ignore_ascii_case(u)))
            .cloned()
            .collect()
    };
    let users = fresh(&refs.users);
    if !users.is_empty() {
        let origin = Origin {
            author: actor,
            project_id: scope.id,
            target_type: "issue",
            target_id: issue.0,
            note_id,
        };
        todo_db::mentioned(db, &origin, &users, &fresh(&refs.directly_addressed))
            .await
            .map_err(internal)?;
    }
    cross_reference(db, scope, actor, issue, &refs).await
}

/// "mentioned in issue #x" on every issue referenced from this issue that `actor` can read.
async fn cross_reference(
    db: &mut PgConnection,
    scope: &Scope,
    actor: i64,
    (id, iid): (i64, i64),
    refs: &References,
) -> Result<()> {
    if refs.issues.is_empty() {
        return Ok(());
    }
    let (paths, iids): (Vec<String>, Vec<i64>) = refs
        .issues
        .iter()
        .map(|r| (r.project.clone().unwrap_or_default(), r.iid))
        .unzip();
    let targets = db::referenced(db, actor, scope.id, &paths, &iids, id)
        .await
        .map_err(internal)?;
    if targets.is_empty() {
        return Ok(());
    }
    let local = rules::cross_reference_note("issue", None, iid);
    let remote = rules::cross_reference_note("issue", Some(&scope.full_path), iid);
    let pairs: Vec<(i64, i64)> = targets.iter().map(|t| (t.id, t.project_id)).collect();
    notes_db::cross_reference(
        db,
        &CrossReference {
            source_issue: id,
            source_project: scope.id,
            author: actor,
            local_body: &local,
            remote_body: &remote,
        },
        &pairs,
    )
    .await
    .map_err(internal)?;
    Ok(())
}

pub(super) struct NewIssue {
    pub title: String,
    pub description: String,
    pub confidential: bool,
    pub labels: Vec<String>,
    pub assignees: Vec<i64>,
    pub milestone: Option<i64>,
    pub due_date: Option<String>,
}

/// Create an issue and return its iid.
pub(super) async fn create(pool: &PgPool, scope: &Scope, actor: i64, new: NewIssue) -> Result<i64> {
    let mut tx = pool.begin().await.map_err(internal)?;
    let milestone = match new.milestone {
        Some(id) => Some(
            db::milestone(&mut tx, scope.id, scope.namespace_id, id)
                .await
                .map_err(internal)?
                .ok_or(BAD)?
                .id,
        ),
        None => None,
    };
    let labels = resolve(&mut tx, scope, &new.labels).await?;
    let assignees = validated_assignees(&mut tx, scope, &new.assignees).await?;
    let (id, iid) = db::insert(
        &mut tx,
        &db::NewIssue {
            project_id: scope.id,
            author_id: actor,
            title: &new.title,
            description: &new.description,
            confidential: new.confidential,
            milestone_id: milestone,
            due_date: new.due_date.as_deref(),
        },
    )
    .await
    .map_err(internal)?;
    let label_ids = rules::apply_labels(&[], &labels, &[]);
    db::set_labels(&mut tx, "issue", id, &label_ids)
        .await
        .map_err(internal)?;
    let assignee_ids: Vec<i64> = assignees.iter().map(|u| u.id).collect();
    db::set_assignees(&mut tx, id, &assignee_ids)
        .await
        .map_err(internal)?;
    db::event(
        &mut tx,
        actor,
        scope.id,
        "created",
        "issue",
        id,
        serde_json::json!({"iid":iid}),
    )
    .await
    .map_err(internal)?;
    let origin = Origin {
        author: actor,
        project_id: scope.id,
        target_type: "issue",
        target_id: id,
        note_id: None,
    };
    todo_db::assigned(&mut tx, &origin, &assignee_ids)
        .await
        .map_err(internal)?;
    mentions(
        &mut tx,
        scope,
        actor,
        (id, iid),
        None,
        &new.description,
        None,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(iid)
}

/// Apply a patch to one issue inside `tx`. `Ok(None)` when the issue does not exist.
/// Visibility and role checks run against the locked row.
pub(super) async fn apply(
    tx: &mut PgConnection,
    scope: &Scope,
    actor: i64,
    iid: i64,
    patch: &Patch,
) -> Result<Option<()>> {
    let Some(issue) = db::lock(tx, scope.id, iid).await.map_err(internal)? else {
        return Ok(None);
    };
    let assignees = db::current_assignees(tx, issue.id)
        .await
        .map_err(internal)?;
    let involved = issue.author_id == actor || assignees.iter().any(|u| u.id == actor);
    let internal_project = scope.visibility == "internal";
    if !rules::can_read_issue(scope.level, internal_project, issue.confidential, involved) {
        return Err(HIDDEN);
    }
    if patch.touches_content() && !rules::can_update_issue(scope.level, involved) {
        return Err(DENIED);
    }
    if patch.touches_metadata() && !rules::can_admin_issues(scope.level) {
        return Err(DENIED);
    }
    let target = Noteable {
        project_id: scope.id,
        kind: "issue",
        id: issue.id,
    };
    let mut notes: Vec<(&str, String)> = Vec::new();
    let mut changed = false;

    let title = patch.title.as_deref().unwrap_or(&issue.title);
    if title != issue.title {
        notes.push(("title", rules::title_note(&issue.title, title)));
    }
    let description = patch.description.as_deref().unwrap_or(&issue.description);
    let description_changed = description != issue.description;
    if description_changed {
        notes.push(("description", rules::DESCRIPTION_NOTE.into()));
    }
    let was_closed = issue.state == "closed";
    let closed = patch.closed.unwrap_or(was_closed);
    if closed != was_closed {
        notes.push(if closed {
            ("closed", "closed".into())
        } else {
            ("reopened", "reopened".into())
        });
    }
    let confidential = patch.confidential.unwrap_or(issue.confidential);
    if confidential != issue.confidential {
        notes.push((
            "confidential",
            rules::confidential_note(confidential).into(),
        ));
    }
    let milestone = match patch.milestone {
        None => issue.milestone_id,
        Some(None) => None,
        Some(Some(id)) => Some(
            db::milestone(tx, scope.id, scope.namespace_id, id)
                .await
                .map_err(internal)?
                .ok_or(BAD)?,
        )
        .map(|m| {
            if Some(m.id) != issue.milestone_id {
                notes.push(("milestone", rules::milestone_note(Some(&m.name))));
            }
            m.id
        }),
    };
    if milestone.is_none() && issue.milestone_id.is_some() {
        notes.push(("milestone", rules::milestone_note(None)));
    }
    let due = match &patch.due_date {
        None => issue.due_date.clone(),
        Some(d) => d.clone(),
    };
    if due != issue.due_date {
        notes.push(("due_date", rules::due_date_note(due.as_deref())));
    }
    if !notes.is_empty() {
        db::write(
            tx,
            issue.id,
            actor,
            &db::Fields {
                title,
                description,
                closed,
                confidential,
                milestone_id: milestone,
                due_date: due.as_deref(),
            },
        )
        .await
        .map_err(internal)?;
        changed = true;
    }

    if patch.labels.is_some() || !patch.add_labels.is_empty() || !patch.remove_labels.is_empty() {
        let current: Vec<(i64, String)> = db::current_labels(tx, "issue", issue.id)
            .await
            .map_err(internal)?
            .into_iter()
            .map(|l| (l.id, l.name))
            .collect();
        let resolved = resolve(
            tx,
            scope,
            patch.labels.as_ref().unwrap_or(&patch.add_labels),
        )
        .await?;
        let finals = if patch.labels.is_some() {
            rules::apply_labels(&[], &resolved, &[])
        } else {
            let remove: Vec<i64> = current
                .iter()
                .filter(|(_, t)| patch.remove_labels.contains(t))
                .map(|(id, _)| *id)
                .collect();
            rules::apply_labels(&current, &resolved, &remove)
        };
        let mut names: HashMap<i64, String> = current.iter().cloned().collect();
        names.extend(resolved);
        let added: Vec<&str> = finals
            .iter()
            .filter(|id| !current.iter().any(|(c, _)| c == *id))
            .filter_map(|id| names.get(id).map(String::as_str))
            .collect();
        let removed: Vec<&str> = current
            .iter()
            .filter(|(id, _)| !finals.contains(id))
            .map(|(_, t)| t.as_str())
            .collect();
        if let Some(text) = rules::labels_note(&added, &removed) {
            db::set_labels(tx, "issue", issue.id, &finals)
                .await
                .map_err(internal)?;
            notes.push(("label", text));
            changed = true;
        }
    }

    let mut new_assignees = Vec::new();
    if let Some(ids) = &patch.assignees {
        let wanted = validated_assignees(tx, scope, ids).await?;
        let added: Vec<&db::Named> = wanted
            .iter()
            .filter(|w| !assignees.iter().any(|a| a.id == w.id))
            .collect();
        let removed: Vec<&str> = assignees
            .iter()
            .filter(|a| !wanted.iter().any(|w| w.id == a.id))
            .map(|a| a.name.as_str())
            .collect();
        let added_names: Vec<&str> = added.iter().map(|a| a.name.as_str()).collect();
        if let Some(text) = rules::assignees_note(&added_names, &removed) {
            let ids: Vec<i64> = wanted.iter().map(|w| w.id).collect();
            db::set_assignees(tx, issue.id, &ids)
                .await
                .map_err(internal)?;
            new_assignees = added.iter().map(|a| a.id).collect();
            notes.push(("assignee", text));
            changed = true;
        }
    }

    if !changed {
        return Ok(Some(()));
    }
    db::touch(tx, issue.id).await.map_err(internal)?;
    for (action, body) in &notes {
        notes_db::system(tx, &target, actor, action, body)
            .await
            .map_err(internal)?;
    }
    if closed != was_closed {
        let action = if closed { "closed" } else { "reopened" };
        db::event(
            tx,
            actor,
            scope.id,
            action,
            "issue",
            issue.id,
            serde_json::json!({"iid":iid}),
        )
        .await
        .map_err(internal)?;
    }
    let origin = Origin {
        author: actor,
        project_id: scope.id,
        target_type: "issue",
        target_id: issue.id,
        note_id: None,
    };
    todo_db::resolve_for(tx, actor, "issue", issue.id)
        .await
        .map_err(internal)?;
    todo_db::assigned(tx, &origin, &new_assignees)
        .await
        .map_err(internal)?;
    if description_changed {
        mentions(
            tx,
            scope,
            actor,
            (issue.id, iid),
            None,
            description,
            Some(&issue.description),
        )
        .await?;
    }
    Ok(Some(()))
}

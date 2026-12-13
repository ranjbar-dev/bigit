//! Discussions, notes (user and system), cross-reference notes and reactions. Every
//! function is keyed by `(noteable_type, noteable_id)` so merge requests reuse it unchanged.
use sqlx::{PgConnection, PgPool, Result};

pub enum Thread {
    /// A plain comment (or system note): its own discussion with `individual_note`.
    Individual,
    /// A new thread, resolvable when `resolvable` is set.
    Start { resolvable: bool },
    /// A reply to an existing discussion of the same noteable.
    Reply(i64),
}

pub struct Noteable<'a> {
    pub project_id: i64,
    pub kind: &'a str,
    pub id: i64,
}

/// Add a user note. A reply to an individual comment turns it into a thread.
/// Returns `None` when the discussion does not exist on this noteable or holds a system note.
pub async fn add(
    db: &mut PgConnection,
    target: &Noteable<'_>,
    author: i64,
    body: &str,
    thread: Thread,
) -> Result<Option<(i64, i64)>> {
    let discussion = match thread {
        Thread::Reply(id) => {
            let Some(row) = sqlx::query!(
                r#"SELECT d.id,EXISTS(SELECT 1 FROM notes n WHERE n.discussion_id=d.id AND n.system) AS "system!"
                FROM discussions d WHERE d.id=$1 AND d.noteable_type=$2 AND d.noteable_id=$3 FOR UPDATE"#,
                id,
                target.kind,
                target.id
            )
            .fetch_optional(&mut *db)
            .await?
            else {
                return Ok(None);
            };
            if row.system {
                return Ok(None);
            }
            sqlx::query!(
                "UPDATE discussions SET individual_note=false,updated_at=now() WHERE id=$1",
                row.id
            )
            .execute(&mut *db)
            .await?;
            row.id
        }
        Thread::Individual => new_discussion(db, target, true, false).await?,
        Thread::Start { resolvable } => new_discussion(db, target, false, resolvable).await?,
    };
    let id = sqlx::query_scalar!(
        "INSERT INTO notes(discussion_id,author_id,body_md) VALUES($1,$2,$3) RETURNING id",
        discussion,
        author,
        body
    )
    .fetch_one(db)
    .await?;
    Ok(Some((discussion, id)))
}

async fn new_discussion(
    db: &mut PgConnection,
    target: &Noteable<'_>,
    individual: bool,
    resolvable: bool,
) -> Result<i64> {
    sqlx::query_scalar!(
        "INSERT INTO discussions(project_id,noteable_type,noteable_id,individual_note,resolvable)
        VALUES($1,$2,$3,$4,$5) RETURNING id",
        target.project_id,
        target.kind,
        target.id,
        individual,
        resolvable
    )
    .fetch_one(db)
    .await
}

/// Record an activity entry (system note) in the transaction of the change it describes.
pub async fn system(
    db: &mut PgConnection,
    target: &Noteable<'_>,
    author: i64,
    action: &str,
    body: &str,
) -> Result<()> {
    let discussion = new_discussion(db, target, true, false).await?;
    sqlx::query!(
        "INSERT INTO notes(discussion_id,author_id,body_md,system,system_action) VALUES($1,$2,$3,true,$4)",
        discussion,
        author,
        body,
        action
    )
    .execute(db)
    .await?;
    Ok(())
}

pub struct CrossReference<'a> {
    /// `issue` or `mr`: what mentioned the targets.
    pub source_type: &'a str,
    pub source_id: i64,
    pub source_project: i64,
    pub author: i64,
    /// Body for targets in the source project ("mentioned in issue #4").
    pub local_body: &'a str,
    /// Body for targets in other projects ("mentioned in issue group/project#4").
    pub remote_body: &'a str,
}

/// Add one "mentioned in" system note to each target (`target_type` `issue` or `mr`) the
/// source has not mentioned before. `targets` are `(id, project_id)`. Returns the number
/// of notes created.
pub async fn cross_reference(
    db: &mut PgConnection,
    r: &CrossReference<'_>,
    target_type: &str,
    targets: &[(i64, i64)],
) -> Result<u64> {
    let (ids, projects): (Vec<i64>, Vec<i64>) = targets.iter().copied().unzip();
    let created = if r.source_type == "mr" {
        sqlx::query!(
            "WITH t AS (SELECT * FROM unnest($2::bigint[],$3::bigint[]) AS t(id,project_id)),
            links AS (INSERT INTO mr_links(source_mr_id,target_type,target_id)
                SELECT $1,$8,t.id FROM t ON CONFLICT DO NOTHING RETURNING target_id),
            d AS (INSERT INTO discussions(project_id,noteable_type,noteable_id,individual_note)
                SELECT t.project_id,$8,t.id,true FROM t JOIN links l ON l.target_id=t.id
                RETURNING id,project_id)
            INSERT INTO notes(discussion_id,author_id,body_md,system,system_action,source_type,source_id)
            SELECT d.id,$4,CASE WHEN d.project_id=$5 THEN $6 ELSE $7 END,true,'cross_reference','mr',$1 FROM d",
            r.source_id,
            &ids,
            &projects,
            r.author,
            r.source_project,
            r.local_body,
            r.remote_body,
            target_type
        )
        .execute(db)
        .await?
    } else {
        sqlx::query!(
            "WITH t AS (SELECT * FROM unnest($2::bigint[],$3::bigint[]) AS t(id,project_id)),
            links AS (INSERT INTO issue_links(source_issue_id,target_type,target_id,kind)
                SELECT $1,$8,t.id,'mentions' FROM t ON CONFLICT DO NOTHING RETURNING target_id),
            d AS (INSERT INTO discussions(project_id,noteable_type,noteable_id,individual_note)
                SELECT t.project_id,$8,t.id,true FROM t JOIN links l ON l.target_id=t.id
                RETURNING id,project_id)
            INSERT INTO notes(discussion_id,author_id,body_md,system,system_action,source_type,source_id)
            SELECT d.id,$4,CASE WHEN d.project_id=$5 THEN $6 ELSE $7 END,true,'cross_reference','issue',$1 FROM d",
            r.source_id,
            &ids,
            &projects,
            r.author,
            r.source_project,
            r.local_body,
            r.remote_body,
            target_type
        )
        .execute(db)
        .await?
    };
    Ok(created.rows_affected())
}

pub struct Discussion {
    pub id: i64,
    pub individual_note: bool,
    /// A diff discussion whose line left the diff after a push.
    pub outdated: bool,
    pub resolvable: bool,
    pub resolved: bool,
    pub resolved_by_id: Option<i64>,
    pub resolved_at: Option<String>,
}

/// Discussions of a noteable in creation order. Cross-reference notes whose source the
/// viewer cannot read are hidden together with their discussion.
pub async fn discussions(
    pool: &PgPool,
    kind: &str,
    target: i64,
    viewer: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<Discussion>> {
    sqlx::query_as!(
        Discussion,
        r#"SELECT d.id,d.individual_note,d.outdated,d.resolvable,(d.resolved_at IS NOT NULL) AS "resolved!",d.resolved_by_id,
        to_char(d.resolved_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS resolved_at
        FROM discussions d WHERE d.noteable_type=$1 AND d.noteable_id=$2 AND d.id>$4
        AND NOT EXISTS(SELECT 1 FROM notes n WHERE n.discussion_id=d.id AND n.source_type IS NOT NULL
            AND NOT noteable_visible($3,n.source_type,n.source_id))
        ORDER BY d.id LIMIT $5"#,
        kind,
        target,
        viewer,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub struct Note {
    pub id: i64,
    pub discussion_id: i64,
    pub author_id: i64,
    pub body: String,
    pub system: bool,
    pub system_action: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub edited_at: Option<String>,
    /// Diff position (merge request diff notes), traced to the latest version.
    pub position: Option<serde_json::Value>,
    pub suggestion_applied_at: Option<String>,
}

pub async fn notes(pool: &PgPool, discussions: &[i64]) -> Result<Vec<Note>> {
    sqlx::query_as!(
        Note,
        r#"SELECT id,discussion_id,author_id,body_md AS body,system,system_action,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        to_char(edited_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS edited_at,position,
        to_char(suggestion_applied_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS suggestion_applied_at
        FROM notes WHERE discussion_id=ANY($1) ORDER BY discussion_id,id"#,
        discussions
    )
    .fetch_all(pool)
    .await
}

/// A note of this noteable (for authorization and responses).
pub async fn note(pool: &PgPool, kind: &str, target: i64, id: i64) -> Result<Option<Note>> {
    sqlx::query_as!(
        Note,
        r#"SELECT n.id,n.discussion_id,n.author_id,n.body_md AS body,n.system,n.system_action,
        to_char(n.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(n.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        to_char(n.edited_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS edited_at,n.position,
        to_char(n.suggestion_applied_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS suggestion_applied_at
        FROM notes n JOIN discussions d ON d.id=n.discussion_id
        WHERE n.id=$3 AND d.noteable_type=$1 AND d.noteable_id=$2
        AND (n.source_type IS NULL)"#,
        kind,
        target,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Lock a user note for an edit and return its previous body.
pub async fn lock(
    db: &mut PgConnection,
    kind: &str,
    target: i64,
    id: i64,
) -> Result<Option<String>> {
    sqlx::query_scalar!(
        "SELECT n.body_md FROM notes n JOIN discussions d ON d.id=n.discussion_id
        WHERE n.id=$3 AND d.noteable_type=$1 AND d.noteable_id=$2 AND NOT n.system FOR UPDATE OF n",
        kind,
        target,
        id
    )
    .fetch_optional(db)
    .await
}

pub async fn edit(db: &mut PgConnection, id: i64, body: &str) -> Result<()> {
    sqlx::query!(
        "UPDATE notes SET body_md=$2,edited_at=now(),updated_at=now() WHERE id=$1",
        id,
        body
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Delete a user note, its reactions, and its discussion once empty.
pub async fn delete(db: &mut PgConnection, kind: &str, target: i64, id: i64) -> Result<bool> {
    let Some(discussion) = sqlx::query_scalar!(
        "DELETE FROM notes n USING discussions d WHERE n.discussion_id=d.id AND n.id=$3
        AND d.noteable_type=$1 AND d.noteable_id=$2 AND NOT n.system RETURNING n.discussion_id",
        kind,
        target,
        id
    )
    .fetch_optional(&mut *db)
    .await?
    else {
        return Ok(false);
    };
    sqlx::query!(
        "DELETE FROM reactions WHERE target_type='note' AND target_id=$1",
        id
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "DELETE FROM discussions d WHERE d.id=$1 AND NOT EXISTS(SELECT 1 FROM notes WHERE discussion_id=$1)",
        discussion
    )
    .execute(db)
    .await?;
    Ok(true)
}

pub enum Resolution {
    Missing,
    NotResolvable,
    Done(Discussion),
}

pub async fn resolve(
    pool: &PgPool,
    kind: &str,
    target: i64,
    id: i64,
    actor: i64,
    resolved: bool,
) -> Result<Resolution> {
    let mut tx = pool.begin().await?;
    let Some(resolvable) = sqlx::query_scalar!(
        "SELECT resolvable FROM discussions WHERE id=$1 AND noteable_type=$2 AND noteable_id=$3 FOR UPDATE",
        id,
        kind,
        target
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(Resolution::Missing);
    };
    if !resolvable {
        return Ok(Resolution::NotResolvable);
    }
    let row = sqlx::query_as!(
        Discussion,
        r#"UPDATE discussions SET
        resolved_at=CASE WHEN NOT $2 THEN NULL WHEN resolved_at IS NULL THEN now() ELSE resolved_at END,
        resolved_by_id=CASE WHEN NOT $2 THEN NULL WHEN resolved_at IS NULL THEN $3 ELSE resolved_by_id END,
        updated_at=now() WHERE id=$1
        RETURNING id,individual_note,outdated,resolvable,(resolved_at IS NOT NULL) AS "resolved!",resolved_by_id,
        to_char(resolved_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS resolved_at"#,
        id,
        resolved,
        actor
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Resolution::Done(row))
}

// ---------------------------------------------------------------------------------------
// Reactions (award emoji) on issues, merge requests and notes.

pub struct Reaction {
    pub id: i64,
    pub user_id: i64,
    pub emoji: String,
    pub created_at: String,
}

/// Add the user's reaction. `None` when the user already reacted with this emoji.
pub async fn react(
    pool: &PgPool,
    user: i64,
    kind: &str,
    target: i64,
    emoji: &str,
) -> Result<Option<Reaction>> {
    sqlx::query_as!(
        Reaction,
        r#"INSERT INTO reactions(user_id,target_type,target_id,emoji) VALUES($1,$2,$3,$4)
        ON CONFLICT DO NOTHING RETURNING id,user_id,emoji,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!""#,
        user,
        kind,
        target,
        emoji
    )
    .fetch_optional(pool)
    .await
}

pub async fn unreact(
    pool: &PgPool,
    user: i64,
    kind: &str,
    target: i64,
    emoji: &str,
) -> Result<bool> {
    Ok(sqlx::query!(
        "DELETE FROM reactions WHERE user_id=$1 AND target_type=$2 AND target_id=$3 AND emoji=$4",
        user,
        kind,
        target,
        emoji
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn reactions(
    pool: &PgPool,
    kind: &str,
    target: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<Reaction>> {
    sqlx::query_as!(
        Reaction,
        r#"SELECT id,user_id,emoji,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
        FROM reactions WHERE target_type=$1 AND target_id=$2 AND id>$3 ORDER BY id LIMIT $4"#,
        kind,
        target,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

/// One emoji on one target: how many reacted and whether the viewer did.
pub struct AwardSummary {
    pub target_id: i64,
    pub emoji: String,
    pub count: i64,
    pub user_reacted: bool,
}

/// Reaction summaries for many targets of one kind in one query, each target's emoji in
/// the order they were first used.
pub async fn award_summaries(
    pool: &PgPool,
    kind: &str,
    ids: &[i64],
    viewer: i64,
) -> Result<Vec<AwardSummary>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        AwardSummary,
        r#"SELECT target_id,emoji,count(*) AS "count!",bool_or(user_id=$3) AS "user_reacted!"
        FROM reactions WHERE target_type=$1 AND target_id=ANY($2)
        GROUP BY target_id,emoji ORDER BY target_id,min(id)"#,
        kind,
        ids,
        viewer
    )
    .fetch_all(pool)
    .await
}

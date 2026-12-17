//! To-dos (the in-app inbox). Rows are created in the transaction of the change that
//! caused them. Lists show only to-dos whose target the user can still read, so a revoked
//! membership or a confidential issue never leaks through the inbox.
use sqlx::{PgConnection, PgPool, Result};

pub struct Origin<'a> {
    pub author: i64,
    pub project_id: i64,
    pub target_type: &'a str,
    pub target_id: i64,
    pub note_id: Option<i64>,
}

/// "assigned" to-dos for new assignees, also for people who assign themselves (GitLab).
pub async fn assigned(db: &mut PgConnection, o: &Origin<'_>, users: &[i64]) -> Result<()> {
    sqlx::query!(
        "INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,note_id,action)
        SELECT u,$1,$2,$3,$4,$5,'assigned' FROM unnest($6::bigint[]) AS u",
        o.author,
        o.project_id,
        o.target_type,
        o.target_id,
        o.note_id,
        users
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Mention to-dos for active human users who can read the target. Users in `direct`
/// get `directly_addressed`, the others `mentioned`. Mentioning yourself counts (GitLab).
pub async fn mentioned(
    db: &mut PgConnection,
    o: &Origin<'_>,
    usernames: &[String],
    direct: &[String],
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,note_id,action)
        SELECT u.id,$1,$2,$3,$4,$5,
            CASE WHEN lower(u.username::text)=ANY(SELECT lower(d) FROM unnest($7::text[]) d)
                THEN 'directly_addressed' ELSE 'mentioned' END
        FROM users u WHERE u.username=ANY($6::text[]::citext[]) AND u.state='active' AND NOT u.is_bot
        AND noteable_visible(u.id,$3,$4)",
        o.author,
        o.project_id,
        o.target_type,
        o.target_id,
        o.note_id,
        usernames,
        direct
    )
    .execute(db)
    .await?;
    Ok(())
}

/// "review_requested" to-dos for new reviewers, the author of the change included.
pub async fn review_requested(db: &mut PgConnection, o: &Origin<'_>, users: &[i64]) -> Result<()> {
    sqlx::query!(
        "INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,note_id,action)
        SELECT u,$1,$2,$3,$4,$5,'review_requested' FROM unnest($6::bigint[]) AS u",
        o.author,
        o.project_id,
        o.target_type,
        o.target_id,
        o.note_id,
        users
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Adds the viewer's own "marked" to-do unless they already have a pending one.
pub async fn mark(pool: &PgPool, user: i64, project: i64, kind: &str, target: i64) -> Result<()> {
    sqlx::query!(
        "INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,action)
        SELECT $1::bigint,$1::bigint,$2::bigint,$3::text,$4::bigint,'marked' WHERE NOT EXISTS (
            SELECT 1 FROM todos WHERE user_id=$1 AND target_type=$3 AND target_id=$4 AND state='pending')",
        user,
        project,
        kind,
        target
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Whether the user has a pending to-do for the target.
pub async fn has_pending(pool: &PgPool, user: i64, kind: &str, target: i64) -> Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM todos
            WHERE user_id=$1 AND target_type=$2 AND target_id=$3 AND state='pending') AS "e!""#,
        user,
        kind,
        target
    )
    .fetch_one(pool)
    .await
}

/// A finished pipeline of a commit, as the merge requests it belongs to see it.
pub struct Pipeline<'a> {
    pub project_id: i64,
    pub sha: &'a str,
    pub ref_name: &'a str,
    /// Set for merge request pipelines, which belong to that merge request only.
    pub mr_id: Option<i64>,
}

/// "build_failed" to-dos for the author of each open merge request at this commit, and for
/// the user whose automatic merge waits for it. One pending to-do per person is enough.
pub async fn build_failed(pool: &PgPool, p: &Pipeline<'_>) -> Result<()> {
    sqlx::query!(
        "INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,action)
        SELECT u.id,u.id,m.project_id,'mr',m.id,'build_failed'
        FROM merge_requests m JOIN users u
            ON u.id=m.author_id OR (m.merge_when_pipeline_succeeds AND u.id=m.merge_user_id)
        WHERE m.project_id=$1 AND m.state='opened' AND m.head_sha=$2
        AND (m.id=$4 OR ($4::bigint IS NULL AND m.source_branch=$3))
        AND u.state='active' AND NOT u.is_bot AND noteable_visible(u.id,'mr',m.id)
        AND NOT EXISTS (SELECT 1 FROM todos t WHERE t.user_id=u.id AND t.target_type='mr'
            AND t.target_id=m.id AND t.action='build_failed' AND t.state='pending')",
        p.project_id,
        p.sha,
        p.ref_name,
        p.mr_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A pipeline that passes resolves the "build_failed" to-dos of its merge requests.
pub async fn build_fixed(pool: &PgPool, p: &Pipeline<'_>) -> Result<()> {
    sqlx::query!(
        "UPDATE todos t SET state='done',updated_at=now() FROM merge_requests m
        WHERE m.project_id=$1 AND m.state='opened' AND m.head_sha=$2
        AND (m.id=$4 OR ($4::bigint IS NULL AND m.source_branch=$3))
        AND t.target_type='mr' AND t.target_id=m.id AND t.action='build_failed' AND t.state='pending'",
        p.project_id,
        p.sha,
        p.ref_name,
        p.mr_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// "unmergeable" to-dos for the author and for the user whose automatic merge failed.
pub async fn unmergeable(db: &mut PgConnection, mr: i64, merge_user: i64) -> Result<()> {
    sqlx::query!(
        "INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,action)
        SELECT u.id,u.id,m.project_id,'mr',m.id,'unmergeable'
        FROM merge_requests m JOIN users u ON u.id=m.author_id OR u.id=$2
        WHERE m.id=$1 AND m.state='opened'
        AND u.state='active' AND NOT u.is_bot AND noteable_visible(u.id,'mr',m.id)
        AND NOT EXISTS (SELECT 1 FROM todos t WHERE t.user_id=u.id AND t.target_type='mr'
            AND t.target_id=m.id AND t.action='unmergeable' AND t.state='pending')",
        mr,
        merge_user
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Merging or closing a target resolves everyone's pending to-dos for it.
pub async fn resolve_all(db: &mut PgConnection, kind: &str, target: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE todos SET state='done',updated_at=now()
        WHERE target_type=$1 AND target_id=$2 AND state='pending'",
        kind,
        target
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Acting on a target resolves the actor's own pending to-dos for it (GitLab behaviour).
pub async fn resolve_for(db: &mut PgConnection, user: i64, kind: &str, target: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE todos SET state='done',updated_at=now()
        WHERE target_type=$2 AND target_id=$3 AND user_id=$1 AND state='pending'",
        user,
        kind,
        target
    )
    .execute(db)
    .await?;
    Ok(())
}

pub struct Todo {
    pub id: i64,
    pub action: String,
    pub state: String,
    pub created_at: String,
    pub updated_at: String,
    pub author_id: i64,
    /// The target's project, or a personal to-do's linked project the user can read.
    pub project_id: Option<i64>,
    pub project_path: Option<String>,
    pub target_type: String,
    pub target_id: Option<i64>,
    pub target_iid: Option<i64>,
    pub target_title: Option<String>,
    pub target_state: Option<String>,
    pub note_id: Option<i64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub due_date: Option<String>,
    pub snoozed_until: Option<String>,
}

/// What a To-Do List page shows. `tab` is `pending` (not snoozed), `snoozed` or `done`.
pub struct Filter<'a> {
    pub tab: &'a str,
    pub project: Option<i64>,
    pub author: Option<i64>,
    pub action: Option<&'a str>,
    pub target_type: Option<&'a str>,
    /// Oldest first instead of newest first.
    pub ascending: bool,
    pub cursor: Option<i64>,
    /// Only this to-do, in whichever tab it is (create and update answers).
    pub id: Option<i64>,
}

/// The user's to-dos, by id (newest or oldest first), keyset paged. Issue and merge
/// request to-dos appear only while the user can still read their target; a personal
/// to-do's linked project only while the user can read that project.
pub async fn list(pool: &PgPool, user: i64, f: &Filter<'_>, limit: i64) -> Result<Vec<Todo>> {
    sqlx::query_as!(
        Todo,
        r#"SELECT t.id,t.action,t.state,
        to_char(t.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(t.updated_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "updated_at!",
        t.author_id,coalesce(p.id,lp.id) AS "project_id?",
        coalesce(p.full_path::text,lp.full_path::text) AS "project_path?",
        t.target_type,t.target_id,tg.iid AS "target_iid?",tg.title AS "target_title?",
        tg.state AS "target_state?",t.note_id,t.title,t.description,
        to_char(t.due_date,'YYYY-MM-DD') AS "due_date?",
        to_char(t.snoozed_until AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "snoozed_until?"
        FROM todos t
        LEFT JOIN projects p ON p.id=t.project_id AND p.deleted_at IS NULL
        LEFT JOIN LATERAL (
            SELECT l.id,l.full_path FROM projects l
            WHERE l.id=t.linked_project_id AND l.deleted_at IS NULL
            AND (l.visibility='internal' OR effective_level($1,l.namespace_id,l.id)>=10)
        ) lp ON true
        LEFT JOIN LATERAL (
            SELECT i.iid,i.title,i.state FROM issues i WHERE t.target_type='issue' AND i.id=t.target_id
            UNION ALL
            SELECT m.iid,m.title,m.state FROM merge_requests m WHERE t.target_type='mr' AND m.id=t.target_id
        ) tg ON true
        WHERE t.user_id=$1
        AND ($10::bigint IS NOT NULL OR (t.state=CASE WHEN $2='done' THEN 'done' ELSE 'pending' END
            AND CASE $2 WHEN 'pending' THEN t.snoozed_until IS NULL OR t.snoozed_until<=now()
                        WHEN 'snoozed' THEN t.snoozed_until>now() ELSE true END))
        AND ($10::bigint IS NULL OR t.id=$10)
        AND ($3::bigint IS NULL OR coalesce(t.project_id,t.linked_project_id)=$3)
        AND ($4::bigint IS NULL OR t.author_id=$4)
        AND ($5::text IS NULL OR t.action=$5)
        AND ($6::text IS NULL OR t.target_type=$6)
        AND ($7::bigint IS NULL OR CASE WHEN $8 THEN t.id>$7 ELSE t.id<$7 END)
        AND (t.target_type='personal'
            OR (p.id IS NOT NULL AND tg.iid IS NOT NULL AND noteable_visible($1,t.target_type,t.target_id)))
        ORDER BY CASE WHEN $8 THEN t.id END ASC, t.id DESC LIMIT $9"#,
        user,
        f.tab,
        f.project,
        f.author,
        f.action,
        f.target_type,
        f.cursor,
        f.ascending,
        limit,
        f.id
    )
    .fetch_all(pool)
    .await
}

/// Marks the user's to-dos as done (and awake). Returns how many changed.
pub async fn done(pool: &PgPool, user: i64, ids: &[i64]) -> Result<u64> {
    Ok(sqlx::query!(
        "UPDATE todos SET state='done',snoozed_until=NULL,updated_at=now()
        WHERE id=ANY($1) AND user_id=$2",
        ids,
        user
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Moves done (or snoozed) to-dos back to the pending list.
pub async fn restore(pool: &PgPool, user: i64, ids: &[i64]) -> Result<u64> {
    Ok(sqlx::query!(
        "UPDATE todos SET state='pending',snoozed_until=NULL,updated_at=now()
        WHERE id=ANY($1) AND user_id=$2",
        ids,
        user
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Snoozes pending to-dos until `until` (RFC 3339), or wakes them with `None`.
pub async fn snooze(pool: &PgPool, user: i64, ids: &[i64], until: Option<&str>) -> Result<u64> {
    Ok(sqlx::query!(
        "UPDATE todos SET snoozed_until=$3::text::timestamptz,updated_at=now()
        WHERE id=ANY($1) AND user_id=$2 AND state='pending'",
        ids,
        user,
        until
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Marks every pending to-do on the pending list (not snoozed ones) as done.
pub async fn all_done(pool: &PgPool, user: i64) -> Result<u64> {
    Ok(sqlx::query!(
        "UPDATE todos SET state='done',updated_at=now() WHERE user_id=$1 AND state='pending'
        AND (snoozed_until IS NULL OR snoozed_until<=now())",
        user
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// A personal to-do's fields. `None` in an update keeps the stored value; the inner
/// `None` of `Some(None)` clears it.
pub struct Personal<'a> {
    pub title: Option<&'a str>,
    pub description: Option<Option<&'a str>>,
    pub due_date: Option<Option<&'a str>>,
    pub project: Option<Option<i64>>,
}

/// Adds a pending personal to-do for the user. Returns its id.
pub async fn create_personal(pool: &PgPool, user: i64, p: &Personal<'_>) -> Result<i64> {
    sqlx::query_scalar!(
        "INSERT INTO todos(user_id,author_id,target_type,action,title,description,due_date,linked_project_id)
        VALUES($1,$1,'personal','personal',$2,$3,$4::text::date,$5) RETURNING id",
        user,
        p.title,
        p.description.flatten(),
        p.due_date.flatten(),
        p.project.flatten()
    )
    .fetch_one(pool)
    .await
}

/// Whether the to-do is the user's, and if so whether it is personal.
pub async fn kind(pool: &PgPool, user: i64, id: i64) -> Result<Option<bool>> {
    sqlx::query_scalar!(
        r#"SELECT target_type='personal' AS "personal!" FROM todos WHERE id=$1 AND user_id=$2"#,
        id,
        user
    )
    .fetch_optional(pool)
    .await
}

/// Changes the user's personal to-do. Returns false when there is none with that id.
pub async fn update_personal(pool: &PgPool, user: i64, id: i64, p: &Personal<'_>) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE todos SET title=coalesce($3,title),
            description=CASE WHEN $4 THEN $5 ELSE description END,
            due_date=CASE WHEN $6 THEN $7::text::date ELSE due_date END,
            linked_project_id=CASE WHEN $8 THEN $9 ELSE linked_project_id END,
            updated_at=now()
        WHERE id=$1 AND user_id=$2 AND target_type='personal'",
        id,
        user,
        p.title,
        p.description.is_some(),
        p.description.flatten(),
        p.due_date.is_some(),
        p.due_date.flatten(),
        p.project.is_some(),
        p.project.flatten()
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Deletes the user's personal to-do. Returns false when there is none with that id.
pub async fn delete_personal(pool: &PgPool, user: i64, id: i64) -> Result<bool> {
    Ok(sqlx::query!(
        "DELETE FROM todos WHERE id=$1 AND user_id=$2 AND target_type='personal'",
        id,
        user
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Pending, not snoozed to-dos: personal ones and those whose target the user can still
/// read, counted up to `cap`.
pub async fn pending_count(pool: &PgPool, user: i64, cap: i64) -> Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM (
            SELECT 1 FROM todos t LEFT JOIN projects p ON p.id=t.project_id AND p.deleted_at IS NULL
            WHERE t.user_id=$1 AND t.state='pending'
            AND (t.snoozed_until IS NULL OR t.snoozed_until<=now())
            AND (t.target_type='personal'
                OR (p.id IS NOT NULL AND noteable_visible($1,t.target_type,t.target_id)))
            LIMIT $2) x"#,
        user,
        cap
    )
    .fetch_one(pool)
    .await
}

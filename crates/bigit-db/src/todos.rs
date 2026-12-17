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
    pub author_id: i64,
    pub project_id: i64,
    pub project_path: String,
    pub target_type: String,
    pub target_id: i64,
    pub target_iid: i64,
    pub target_title: String,
    pub target_state: String,
    pub note_id: Option<i64>,
}

/// Newest first. `state` is 'pending' or 'done'.
pub async fn list(
    pool: &PgPool,
    user: i64,
    state: &str,
    before: Option<i64>,
    limit: i64,
) -> Result<Vec<Todo>> {
    sqlx::query_as!(
        Todo,
        r#"SELECT t.id,t.action,t.state,
        to_char(t.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        t.author_id,t.project_id,p.full_path::text AS "project_path!",t.target_type,t.target_id,
        tg.iid AS "target_iid!",tg.title AS "target_title!",tg.state AS "target_state!",t.note_id
        FROM todos t JOIN projects p ON p.id=t.project_id AND p.deleted_at IS NULL
        CROSS JOIN LATERAL (
            SELECT i.iid,i.title,i.state FROM issues i WHERE t.target_type='issue' AND i.id=t.target_id
            UNION ALL
            SELECT m.iid,m.title,m.state FROM merge_requests m WHERE t.target_type='mr' AND m.id=t.target_id
        ) tg
        WHERE t.user_id=$1 AND t.state=$2 AND ($3::bigint IS NULL OR t.id<$3)
        AND noteable_visible($1,t.target_type,t.target_id)
        ORDER BY t.id DESC LIMIT $4"#,
        user,
        state,
        before,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn done(pool: &PgPool, user: i64, id: i64) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE todos SET state='done',updated_at=now() WHERE id=$1 AND user_id=$2",
        id,
        user
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// Moves a done to-do back to the pending list.
pub async fn restore(pool: &PgPool, user: i64, id: i64) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE todos SET state='pending',updated_at=now() WHERE id=$1 AND user_id=$2",
        id,
        user
    )
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn all_done(pool: &PgPool, user: i64) -> Result<u64> {
    Ok(sqlx::query!(
        "UPDATE todos SET state='done',updated_at=now() WHERE user_id=$1 AND state='pending'",
        user
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Pending to-dos whose target the user can still read, counted up to `cap`.
pub async fn pending_count(pool: &PgPool, user: i64, cap: i64) -> Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM (
            SELECT 1 FROM todos t JOIN projects p ON p.id=t.project_id AND p.deleted_at IS NULL
            WHERE t.user_id=$1 AND t.state='pending' AND noteable_visible($1,t.target_type,t.target_id)
            LIMIT $2) x"#,
        user,
        cap
    )
    .fetch_one(pool)
    .await
}

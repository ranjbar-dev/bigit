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

/// "assigned" to-dos for new assignees other than the author of the change.
pub async fn assigned(db: &mut PgConnection, o: &Origin<'_>, users: &[i64]) -> Result<()> {
    sqlx::query!(
        "INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,note_id,action)
        SELECT u,$1,$2,$3,$4,$5,'assigned' FROM unnest($6::bigint[]) AS u WHERE u<>$1",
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
/// get `directly_addressed`, the others `mentioned`. The author never gets one.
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
        AND u.id<>$1 AND noteable_visible(u.id,$3,$4)",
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

/// "review_requested" to-dos for new reviewers other than the author of the change.
pub async fn review_requested(db: &mut PgConnection, o: &Origin<'_>, users: &[i64]) -> Result<()> {
    sqlx::query!(
        "INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,note_id,action)
        SELECT u,$1,$2,$3,$4,$5,'review_requested' FROM unnest($6::bigint[]) AS u WHERE u<>$1",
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

//! Deploy keys (AUTH-8): SSH keys owned by one project. Each key acts through its own bot
//! user, a project member at Reporter (read-only) or Developer (`can_push`), so Git
//! authorization reuses the project policy. The bot has no password, session or token, so a
//! deploy key never reaches the API or the web UI. Keys are never selected by id alone.
use sqlx::{PgPool, Result};

pub struct DeployKey {
    pub id: i64,
    pub title: String,
    pub key_type: String,
    pub public_key: String,
    pub fingerprint_sha256: String,
    pub can_push: bool,
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
    pub created_at: String,
}

pub async fn list(pool: &PgPool, project: i64, after: i64, limit: i64) -> Result<Vec<DeployKey>> {
    sqlx::query_as!(
        DeployKey,
        r#"SELECT id,title,key_type,public_key,fingerprint_sha256,can_push,
        to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "expires_at?",
        to_char(last_used_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "last_used_at?",
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
        FROM ssh_keys WHERE project_id=$1 AND id>$2 ORDER BY id LIMIT $3"#,
        project,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub struct NewKey<'a> {
    pub title: &'a str,
    pub key_type: &'a str,
    pub public_key: &'a str,
    pub fingerprint: &'a str,
    pub expiry: Option<i64>,
    pub can_push: bool,
}

/// Adds a deploy key as a project Maintainer (rechecked under the project row lock).
/// `None`: the project is gone, archived or the actor lost Maintainer, or the expiry is in
/// the past. A fingerprint that is already a user key or a deploy key is a unique violation.
pub async fn add(
    pool: &PgPool,
    project: i64,
    actor: i64,
    key: NewKey<'_>,
) -> Result<Option<DeployKey>> {
    let mut tx = pool.begin().await?;
    let permitted = sqlx::query!(
        "SELECT id FROM projects WHERE id=$1 AND archived_at IS NULL AND deleted_at IS NULL
         AND effective_level($2,namespace_id,id)>=40 FOR UPDATE",
        project,
        actor
    )
    .fetch_optional(&mut *tx)
    .await?;
    if permitted.is_none() || key.expiry.is_some_and(|e| e <= time_now()) {
        return Ok(None);
    }
    let bot = sqlx::query!(
        "WITH ident AS (SELECT 'deploy_' || replace(gen_random_uuid()::text,'-','') AS n)
         INSERT INTO users(username,email,name,is_bot,state)
         SELECT n::citext,(n||'@bots.invalid')::citext,$1,true,'active' FROM ident RETURNING id",
        key.title
    )
    .fetch_one(&mut *tx)
    .await?
    .id;
    let level: i16 = if key.can_push { 30 } else { 20 };
    sqlx::query!(
        "INSERT INTO members(user_id,source_type,source_id,access_level,expires_at)
         VALUES($1,'project',$2,$3,to_timestamp($4::bigint))",
        bot,
        project,
        level,
        key.expiry
    )
    .execute(&mut *tx)
    .await?;
    let row = sqlx::query_as!(
        DeployKey,
        r#"INSERT INTO ssh_keys(project_id,deploy_user_id,title,key_type,public_key,fingerprint_sha256,can_push,expires_at)
        VALUES($1,$2,$3,$4,$5,$6,$7,to_timestamp($8::bigint))
        RETURNING id,title,key_type,public_key,fingerprint_sha256,can_push,
        to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "expires_at?",
        NULL::text AS "last_used_at?",
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!""#,
        project,
        bot,
        key.title,
        key.key_type,
        key.public_key,
        key.fingerprint,
        key.can_push,
        key.expiry
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
         VALUES($1,'deploy_key.create','project',$2,$3)",
        actor,
        project,
        serde_json::json!({"id": row.id, "fingerprint": row.fingerprint_sha256, "can_push": row.can_push})
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(row))
}

/// Removes a deploy key as a project Maintainer: the key row goes, its bot is blocked and
/// loses its membership, in one transaction with the audit event.
pub async fn remove(pool: &PgPool, project: i64, actor: i64, id: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let Some(row) = sqlx::query!(
        r#"DELETE FROM ssh_keys k USING projects p
        WHERE k.id=$1 AND k.project_id=$2 AND p.id=k.project_id AND p.deleted_at IS NULL
        AND effective_level($3,p.namespace_id,p.id)>=40
        RETURNING k.deploy_user_id AS "bot!",k.fingerprint_sha256"#,
        id,
        project,
        actor
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(false);
    };
    sqlx::query!(
        "UPDATE users SET state='blocked',updated_at=now() WHERE id=$1 AND is_bot",
        row.bot
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM members WHERE source_type='project' AND source_id=$1 AND user_id=$2",
        project,
        row.bot
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
         VALUES($1,'deploy_key.delete','project',$2,$3)",
        actor,
        project,
        serde_json::json!({"id": id, "fingerprint": row.fingerprint_sha256})
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Whether `user` is the bot of a deploy key (its pushes never touch protected refs).
pub async fn is_deploy_bot(pool: &PgPool, user: i64) -> Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM ssh_keys WHERE deploy_user_id=$1) AS "bot!""#,
        user
    )
    .fetch_one(pool)
    .await
}

fn time_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

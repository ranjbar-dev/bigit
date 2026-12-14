//! Project-scoped token resolution always includes both token hash and destination.
//! An AI job token (`ai_job`, owned by bigit-bot) works only while its agent job runs
//! without a cancel request; what it may push is decided by the push hook.
use sqlx::{PgPool, Result};

pub async fn resolve(pool: &PgPool, project: i64, hash: &[u8], write: bool) -> Result<Option<i64>> {
    let actor = sqlx::query!(
        "UPDATE repository_tokens t SET last_used_at=now() FROM users u,projects p
 WHERE t.token_hash=$1 AND t.project_id=$2 AND p.id=t.project_id AND p.deleted_at IS NULL
 AND t.user_id=u.id AND u.state='active' AND t.revoked_at IS NULL AND t.expires_at>now()
 AND ((t.kind IN ('deploy','project') AND u.is_bot AND NOT u.is_admin) OR
      (t.kind='job' AND NOT $3 AND NOT u.is_bot AND NOT enrollment_due(u.id)) OR
      (t.kind='ai_job' AND u.is_bot AND NOT u.is_admin AND u.id=ai_bot_id() AND EXISTS(SELECT 1 FROM ci_jobs j
        WHERE j.id=t.job_id AND j.project_id=t.project_id AND j.executor_kind='agent' AND j.status='running'
        AND j.cancel_requested_at IS NULL)))
 AND (NOT $3 OR p.archived_at IS NULL)
 AND (CASE WHEN $3 THEN 'write_repository' ELSE 'read_repository' END)=ANY(t.scopes)
 RETURNING t.user_id",
        hash,
        project,
        write
    )
    .fetch_optional(pool)
    .await?;
    Ok(actor.map(|r| r.user_id))
}

pub struct Credential<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub prefix: &'a str,
    pub hash: &'a [u8],
    pub scopes: &'a [String],
    pub expiry: i64,
}
pub struct Token {
    pub id: i64,
    pub name: String,
    pub token_prefix: String,
    pub scopes: Vec<String>,
    pub expires_at: String,
    pub last_used_at: Option<String>,
}
pub async fn issue(
    pool: &PgPool,
    project: i64,
    actor: i64,
    input: Credential<'_>,
) -> Result<Option<Token>> {
    let mut tx = pool.begin().await?;
    let permitted = sqlx::query!(
        "SELECT id FROM projects WHERE id=$1 AND archived_at IS NULL AND deleted_at IS NULL
 AND effective_level($2,namespace_id,id)=50 FOR UPDATE",
        project,
        actor
    )
    .fetch_optional(&mut *tx)
    .await?;
    if permitted.is_none() || !matches!(input.kind, "project" | "deploy") {
        return Ok(None);
    }
    let user=sqlx::query!("WITH ident AS (SELECT 'bot_' || replace(gen_random_uuid()::text,'-','') AS n)
 INSERT INTO users(username,email,name,is_bot,state) SELECT n::citext,(n||'@bots.invalid')::citext,$1,true,'active' FROM ident RETURNING id",input.name).fetch_one(&mut *tx).await?.id;
    let level: i16 = if input.scopes.iter().any(|s| s == "write_repository") {
        30
    } else {
        20
    };
    let Some(token)=sqlx::query_as!(Token,r#"INSERT INTO repository_tokens(project_id,user_id,kind,name,token_hash,token_prefix,scopes,expires_at)
 SELECT $1,$2,$3,$4,$5,$6,$7,to_timestamp($8::bigint) WHERE to_timestamp($8::bigint)>now() AND to_timestamp($8::bigint)<=now()+interval '365 days'
 RETURNING id,name,token_prefix,scopes,to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "expires_at!",NULL::text as "last_used_at?""#,
 project,user,input.kind,input.name,input.hash,input.prefix,input.scopes,input.expiry).fetch_optional(&mut *tx).await? else{return Ok(None)};
    sqlx::query!("INSERT INTO members(user_id,source_type,source_id,access_level,expires_at) VALUES($1,'project',$2,$3,to_timestamp($4::bigint))",user,project,level,input.expiry).execute(&mut *tx).await?;
    sqlx::query!("INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES($1,'repository_token.create','project',$2,$3)",actor,project,serde_json::json!({"id":token.id,"kind":input.kind})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(token))
}
pub async fn list(
    pool: &PgPool,
    project: i64,
    kind: &str,
    after: i64,
    limit: i64,
) -> Result<Vec<Token>> {
    sqlx::query_as!(Token,r#"SELECT id,name,token_prefix,scopes,
 to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "expires_at!",
 to_char(last_used_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "last_used_at?"
 FROM repository_tokens WHERE project_id=$1 AND kind=$2 AND revoked_at IS NULL AND id>$3 ORDER BY id LIMIT $4"#,project,kind,after,limit).fetch_all(pool).await
}
pub async fn revoke(pool: &PgPool, project: i64, actor: i64, kind: &str, id: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let Some(bot) = sqlx::query!(
        "UPDATE repository_tokens t SET revoked_at=now() FROM projects p
 WHERE t.id=$1 AND t.project_id=$2 AND t.kind=$3 AND t.revoked_at IS NULL AND t.kind<>'job'
 AND p.id=t.project_id AND effective_level($4,p.namespace_id,p.id)=50 RETURNING t.user_id",
        id,
        project,
        kind,
        actor
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(false);
    };
    sqlx::query!(
        "UPDATE users SET state='blocked' WHERE id=$1 AND is_bot",
        bot.user_id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM members WHERE source_type='project' AND source_id=$1 AND user_id=$2",
        project,
        bot.user_id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES($1,'repository_token.revoke','project',$2,$3)",actor,project,serde_json::json!({"id":id,"kind":kind})).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(true)
}

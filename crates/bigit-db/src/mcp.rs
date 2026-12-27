//! MCP tokens: what an AI client may do as its owner, and from which addresses.
use serde_json::json;
use sqlx::{PgPool, Result};

/// Live tokens one user may hold.
pub const MAX_TOKENS: i64 = 50;

pub struct Token {
    pub id: i64,
    pub name: String,
    pub token_prefix: String,
    pub permissions: Vec<String>,
    pub project_ids: Option<Vec<i64>>,
    pub group_ids: Option<Vec<i64>>,
    pub allowed_ips: Vec<String>,
    /// `None`: valid until revoked.
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
    pub last_used_ip: Option<String>,
}

pub async fn list(pool: &PgPool, user: i64) -> Result<Vec<Token>> {
    sqlx::query_as!(
        Token,
        r#"SELECT id,name,token_prefix,permissions,project_ids,group_ids,
            ARRAY(SELECT a::text FROM unnest(allowed_ips) a) AS "allowed_ips!",
            to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS expires_at,
            to_char(last_used_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS last_used_at,
            host(last_used_ip) AS last_used_ip
        FROM mcp_tokens WHERE user_id=$1 AND revoked_at IS NULL ORDER BY id"#,
        user
    )
    .fetch_all(pool)
    .await
}

/// What a token may do. Addresses are validated CIDR blocks.
pub struct Grant<'a> {
    pub name: &'a str,
    pub permissions: &'a [String],
    pub allowed_ips: &'a [String],
    pub project_ids: Option<&'a [i64]>,
    pub group_ids: Option<&'a [i64]>,
}

pub enum Issued {
    Created(i64),
    /// The expiry is in the past or more than a year away (`None` never expires).
    Expiry,
    TooMany,
}

pub async fn issue(
    pool: &PgPool,
    user: i64,
    grant: &Grant<'_>,
    expires: Option<i64>,
    prefix: &str,
    hash: &[u8],
) -> Result<Issued> {
    let mut tx = pool.begin().await?;
    let held = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM mcp_tokens WHERE user_id=$1 AND revoked_at IS NULL"#,
        user
    )
    .fetch_one(&mut *tx)
    .await?;
    if held >= MAX_TOKENS {
        return Ok(Issued::TooMany);
    }
    let Some(id) = sqlx::query_scalar!(
        "INSERT INTO mcp_tokens(user_id,name,permissions,allowed_ips,expires_at,token_prefix,token_hash,project_ids,group_ids)
        SELECT $1,$2,$3,$4::text[]::cidr[],to_timestamp($5::bigint),$6,$7,$8,$9
        WHERE $5::bigint IS NULL
            OR (to_timestamp($5::bigint)>now() AND to_timestamp($5::bigint)<=now()+interval '365 days')
        RETURNING id",
        user,
        grant.name,
        grant.permissions,
        grant.allowed_ips,
        expires,
        prefix,
        hash,
        grant.project_ids,
        grant.group_ids
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(Issued::Expiry);
    };
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,'mcp_token.create','mcp_token',$2,$3)",
        user,
        id,
        json!({"permissions": grant.permissions, "allowed_ips": grant.allowed_ips,
            "project_ids": grant.project_ids, "group_ids": grant.group_ids})
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO jobs(kind,payload) VALUES('send_email',$1)",
        json!({"user_id": user, "event": "new_mcp_token"})
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO jobs(kind,payload,run_at) SELECT 'send_email',$2,expires_at-interval '7 days'
        FROM mcp_tokens WHERE id=$1 AND expires_at>now()+interval '7 days'",
        id,
        json!({"user_id": user, "token_id": id, "event": "mcp_token_expiry"})
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Issued::Created(id))
}

/// Older clients omit access. Keep the current selection atomically in that case.
pub async fn update(
    pool: &PgPool,
    user: i64,
    id: i64,
    grant: &Grant<'_>,
    replace_access: bool,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let Some(saved) = sqlx::query!(
        "UPDATE mcp_tokens SET name=$3,permissions=$4,allowed_ips=$5::text[]::cidr[],updated_at=now(),
            project_ids=CASE WHEN $6 THEN $7 ELSE project_ids END,
            group_ids=CASE WHEN $6 THEN $8 ELSE group_ids END
        WHERE user_id=$1 AND id=$2 AND revoked_at IS NULL RETURNING project_ids,group_ids",
        user,
        id,
        grant.name,
        grant.permissions,
        grant.allowed_ips,
        replace_access,
        grant.project_ids,
        grant.group_ids
    )
    .fetch_optional(&mut *tx)
    .await? else {
        return Ok(false);
    };
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,'mcp_token.update','mcp_token',$2,$3)",
        user,
        id,
        json!({"permissions": grant.permissions, "allowed_ips": grant.allowed_ips,
            "project_ids": saved.project_ids, "group_ids": saved.group_ids})
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn revoke(pool: &PgPool, user: i64, id: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "UPDATE mcp_tokens SET revoked_at=now(),updated_at=now()
        WHERE user_id=$1 AND id=$2 AND revoked_at IS NULL",
        user,
        id
    )
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() != 1 {
        return Ok(false);
    }
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id)
        VALUES($1,'mcp_token.revoke','mcp_token',$2)",
        user,
        id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn active(pool: &PgPool, user: i64, id: i64) -> Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM mcp_tokens WHERE user_id=$1 AND id=$2
            AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>now())) AS "x!""#,
        user,
        id
    )
    .fetch_one(pool)
    .await
}

pub struct Principal {
    pub id: i64,
    pub user_id: i64,
    pub permissions: Vec<String>,
    pub project_ids: Option<Vec<i64>>,
    pub group_ids: Option<Vec<i64>>,
    /// Whether the request's address is on the token's allowlist.
    pub address_allowed: bool,
}

/// The live token with this hash, under the same account rules as personal access tokens.
/// A use is recorded at most every ten minutes, or when the address changes.
pub async fn resolve(pool: &PgPool, hash: &[u8], ip: &str) -> Result<Option<Principal>> {
    sqlx::query_as!(
        Principal,
        r#"WITH t AS (
            SELECT t.id,t.user_id,t.permissions,t.project_ids,t.group_ids,t.last_used_at,t.last_used_ip,
                $2::text::inet <<= ANY(t.allowed_ips) AS ok
            FROM mcp_tokens t JOIN users u ON u.id=t.user_id
            WHERE t.token_hash=$1 AND t.revoked_at IS NULL
              AND (t.expires_at IS NULL OR t.expires_at>now())
              AND u.state='active' AND NOT u.is_bot AND NOT enrollment_due(u.id)
        ), used AS (
            UPDATE mcp_tokens m SET last_used_at=now(),last_used_ip=$2::text::inet FROM t
            WHERE m.id=t.id AND t.ok AND (t.last_used_at IS NULL
                OR t.last_used_at<now()-interval '10 minutes'
                OR t.last_used_ip IS DISTINCT FROM $2::text::inet)
        )
        SELECT id AS "id!",user_id AS "user_id!",permissions AS "permissions!",
            project_ids,group_ids,ok AS "address_allowed!" FROM t"#,
        hash,
        ip
    )
    .fetch_optional(pool)
    .await
}

/// Record a call that may change something (the change itself is audited as usual).
pub async fn called(pool: &PgPool, token: &Principal, tool: &str, failed: bool) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,'mcp.call','mcp_token',$2,$3)",
        token.user_id,
        token.id,
        json!({"tool": tool, "failed": failed})
    )
    .execute(pool)
    .await?;
    Ok(())
}

use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};
pub struct User {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub state: String,
    pub totp_enabled: bool,
}
pub async fn users(pool: &PgPool, after: i64, limit: i64) -> Result<Vec<User>> {
    sqlx::query_as!(User,r#"SELECT id,username::text AS "username!",email::text AS "email!",name,is_admin,state,(totp_enabled_at IS NOT NULL) AS "totp_enabled!" FROM users WHERE id>$1 AND NOT is_bot ORDER BY id LIMIT $2"#,after,limit).fetch_all(pool).await
}
async fn audit(
    tx: &mut PgConnection,
    actor: i64,
    action: &str,
    kind: &str,
    id: Option<i64>,
    details: Value,
) -> Result<()> {
    sqlx::query!("INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES($1,$2,$3,$4,$5)",actor,action,kind,id,details).execute(tx).await?;
    Ok(())
}
#[derive(Clone, Copy)]
pub enum Change {
    Block,
    Unblock,
    Reset,
}
pub async fn change(pool: &PgPool, actor: i64, id: i64, op: Change) -> Result<bool> {
    if id == actor {
        return Ok(false);
    }
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let (action,affected)=match op {
 Change::Block=>("admin.block",sqlx::query!("UPDATE users SET state='blocked',updated_at=now() WHERE id=$1 AND state='active' AND NOT is_bot",id).execute(&mut *tx).await?),
 Change::Unblock=>("admin.unblock",sqlx::query!("UPDATE users SET state='active',updated_at=now() WHERE id=$1 AND state='blocked' AND NOT is_bot",id).execute(&mut *tx).await?),
 Change::Reset=>("admin.reset_2fa",sqlx::query!("UPDATE users SET totp_secret_enc=NULL,totp_enabled_at=NULL,totp_last_step=NULL,updated_at=now() WHERE id=$1 AND state='active' AND NOT is_bot",id).execute(&mut *tx).await?)
 };
    if affected.rows_affected() != 1 {
        return Ok(false);
    }
    if matches!(op, Change::Reset) {
        crate::identity::notify(&mut tx, id, "factors_reset").await?;
        sqlx::query!("DELETE FROM recovery_codes WHERE user_id=$1", id)
            .execute(&mut *tx)
            .await?;
        sqlx::query!("DELETE FROM webauthn_credentials WHERE user_id=$1", id)
            .execute(&mut *tx)
            .await?;
    }
    if !matches!(op, Change::Unblock) {
        sqlx::query!(
            "UPDATE sessions SET revoked_at=now() WHERE (user_id=$1 OR impersonator_id=$1) AND revoked_at IS NULL",
            id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!("UPDATE personal_access_tokens SET revoked_at=now() WHERE user_id=$1 AND revoked_at IS NULL",id).execute(&mut *tx).await?;
        sqlx::query!(
            "UPDATE password_resets SET used_at=now() WHERE user_id=$1 AND used_at IS NULL",
            id
        )
        .execute(&mut *tx)
        .await?;
    }
    audit(
        &mut tx,
        actor,
        action,
        "user",
        Some(id),
        serde_json::json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}
pub async fn settings(pool: &PgPool) -> Result<Option<Value>> {
    Ok(
        sqlx::query!("SELECT value FROM instance_settings WHERE key='security'")
            .fetch_optional(pool)
            .await?
            .map(|r| r.value),
    )
}
pub async fn save(pool: &PgPool, actor: i64, value: Value) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO instance_settings AS s(key,value,updated_by)
 VALUES('security',$1::jsonb || jsonb_build_object('started_at',now()),$2)
 ON CONFLICT(key) DO UPDATE SET updated_at=now(),updated_by=$2,
 value=CASE WHEN (s.value->>'require_2fa')::boolean AND ($1->>'require_2fa')::boolean
 THEN $1 || jsonb_build_object('started_at',s.value->'started_at') ELSE excluded.value END",
        value,
        actor
    )
    .execute(&mut *tx)
    .await?;
    audit(&mut tx, actor, "admin.settings", "instance", None, value).await?;
    tx.commit().await
}
pub async fn group_policy(
    pool: &PgPool,
    actor: i64,
    id: i64,
    required: bool,
    days: i32,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let n = sqlx::query!(
        "UPDATE groups SET require_2fa=$3,two_factor_grace_days=$4,updated_at=now(),
 enforcement_started_at=CASE WHEN NOT $3 THEN NULL ELSE coalesce(enforcement_started_at,now()) END
 WHERE id=$1 AND deleted_at IS NULL AND effective_level($2,namespace_id,NULL)=50",
        id,
        actor,
        required,
        days
    )
    .execute(&mut *tx)
    .await?;
    if n.rows_affected() != 1 {
        return Ok(false);
    }
    audit(
        &mut tx,
        actor,
        "group.security",
        "group",
        Some(id),
        serde_json::json!({"require_2fa":required,"grace_days":days}),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}
pub struct Event {
    pub id: i64,
    pub occurred_at: String,
    pub actor_id: Option<i64>,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<i64>,
    pub details: Value,
    pub prev_hash: String,
    pub row_hash: String,
}
pub struct Filter<'a> {
    pub before: i64,
    pub limit: i64,
    pub actor: Option<i64>,
    pub action: Option<&'a str>,
    pub from: Option<f64>,
    pub to: Option<f64>,
}
pub async fn events(pool: &PgPool, f: Filter<'_>) -> Result<Vec<Event>> {
    sqlx::query_as!(Event,r#"SELECT id,to_char(occurred_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS "occurred_at!",actor_id,action,entity_type,entity_id,details,
 encode(prev_hash,'hex') AS "prev_hash!",encode(row_hash,'hex') AS "row_hash!"
 FROM audit_events WHERE id<$1 AND ($2::bigint IS NULL OR actor_id=$2) AND ($3::text IS NULL OR action=$3)
 AND ($4::float8 IS NULL OR occurred_at>=to_timestamp($4)) AND ($5::float8 IS NULL OR occurred_at<=to_timestamp($5))
 ORDER BY id DESC LIMIT $6"#,f.before,f.actor,f.action,f.from,f.to,f.limit).fetch_all(pool).await
}

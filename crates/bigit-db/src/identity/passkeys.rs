//! Single-use WebAuthn ceremonies and account-bound credentials.
use super::{NewSession, audit, issue, notify};
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};

pub struct Summary {
    pub id: i64,
    pub name: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

pub struct Stored {
    pub id: i64,
    pub user_id: i64,
    pub passkey: Value,
}

pub async fn save(
    pool: &PgPool,
    hash: &[u8],
    session: Option<i64>,
    kind: &str,
    state: &Value,
) -> Result<()> {
    sqlx::query!(
        "WITH expired AS (DELETE FROM webauthn_challenges WHERE id IN
        (SELECT id FROM webauthn_challenges WHERE expires_at<=now() ORDER BY expires_at LIMIT 32))
        INSERT INTO webauthn_challenges(token_hash,session_id,kind,state) VALUES($1,$2,$3,$4)",
        hash,
        session,
        kind,
        state
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn consume(
    pool: &PgPool,
    hash: &[u8],
    session: Option<i64>,
    kind: &str,
) -> Result<Option<Value>> {
    Ok(sqlx::query!(
        "DELETE FROM webauthn_challenges WHERE token_hash=$1
        AND session_id IS NOT DISTINCT FROM $2 AND kind=$3 AND expires_at>now() RETURNING state",
        hash,
        session,
        kind
    )
    .fetch_optional(pool)
    .await?
    .map(|row| row.state))
}

pub struct Registration {
    pub handle: String,
    pub username: String,
    pub name: String,
    pub exclude: Vec<Vec<u8>>,
}

pub async fn registration(pool: &PgPool, id: i64) -> Result<Registration> {
    sqlx::query_as!(
        Registration,
        r#"SELECT webauthn_handle::text AS "handle!", username::text AS "username!", name,
        ARRAY(SELECT credential_id FROM webauthn_credentials WHERE user_id=$1) AS "exclude!"
        FROM users WHERE id=$1 AND state='active' AND NOT is_bot"#,
        id
    )
    .fetch_one(pool)
    .await
}

pub(super) async fn lock_sudo(
    db: &mut PgConnection,
    user: i64,
    session: Option<i64>,
) -> Result<()> {
    sqlx::query!(
        "SELECT id FROM users WHERE id=$1 AND state='active' AND NOT is_bot FOR UPDATE",
        user
    )
    .fetch_one(&mut *db)
    .await?;
    sqlx::query!(
        "SELECT id FROM sessions WHERE user_id=$1 AND id=$2 AND revoked_at IS NULL
       AND mfa_verified AND sudo_until>now() AND expires_at>now() FOR UPDATE",
        user,
        session
    )
    .fetch_one(&mut *db)
    .await?;
    Ok(())
}

async fn changed(
    db: &mut PgConnection,
    user: i64,
    session: &NewSession<'_>,
    action: &str,
) -> Result<()> {
    sqlx::query!("UPDATE sessions SET revoked_at=now(),updated_at=now() WHERE user_id=$1 AND id<>$2 AND revoked_at IS NULL",user,session.previous)
        .execute(&mut *db).await?;
    issue(db, user, session, true, true).await?;
    notify(db, user, "passkey_changed").await?;
    audit(db, Some(user), user, action).await
}

pub async fn add(
    pool: &PgPool,
    user: i64,
    session: &NewSession<'_>,
    name: &str,
    credential: &[u8],
    key: &Value,
) -> Result<Option<Summary>> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    lock_sudo(&mut tx, user, session.previous).await?;
    let summary=sqlx::query_as!(Summary,r#"INSERT INTO webauthn_credentials(user_id,name,credential_id,passkey)
        VALUES ($1,$2,$3,$4) ON CONFLICT(credential_id) DO NOTHING
        RETURNING id,name,to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(last_used_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "last_used_at?""#,user,name,credential,key)
        .fetch_optional(&mut *tx).await?;
    if summary.is_some() {
        changed(&mut tx, user, session, "passkey.add").await?;
        tx.commit().await?;
    }
    Ok(summary)
}

/// Remove a passkey. Under 2FA enforcement the last second factor stays (`Required`):
/// the passkey cannot go when no other passkey and no TOTP remain.
pub async fn delete(
    pool: &PgPool,
    user: i64,
    session: &NewSession<'_>,
    id: i64,
) -> Result<super::factors::Outcome> {
    use super::factors::Outcome;
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    lock_sudo(&mut tx, user, session.previous).await?;
    let deleted = sqlx::query!(
        "DELETE FROM webauthn_credentials WHERE user_id=$1 AND id=$2",
        user,
        id
    )
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() != 1 {
        return Ok(Outcome::NotEnabled);
    }
    let last = sqlx::query_scalar!(
        r#"SELECT (two_factor_required(u.id) AND u.totp_enabled_at IS NULL
          AND NOT EXISTS(SELECT 1 FROM webauthn_credentials w WHERE w.user_id=u.id)) AS "last!"
        FROM users u WHERE u.id=$1"#,
        user
    )
    .fetch_one(&mut *tx)
    .await?;
    if last {
        return Ok(Outcome::Required);
    }
    changed(&mut tx, user, session, "passkey.remove").await?;
    tx.commit().await?;
    Ok(Outcome::Done)
}

pub async fn list(pool: &PgPool, user: i64, cursor: i64, take: i64) -> Result<Vec<Summary>> {
    sqlx::query_as!(
        Summary,
        r#"SELECT id,name,
        to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(last_used_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "last_used_at?"
        FROM webauthn_credentials WHERE user_id=$1 AND id>$2 ORDER BY id LIMIT $3"#,
        user,
        cursor,
        take
    )
    .fetch_all(pool)
    .await
}

pub async fn lookup(pool: &PgPool, handle: &str, credential: &[u8]) -> Result<Option<Stored>> {
    sqlx::query_as!(Stored,"SELECT k.id,k.user_id,k.passkey FROM webauthn_credentials k JOIN users u ON u.id=k.user_id
        WHERE u.webauthn_handle=$1::text::uuid AND k.credential_id=$2 AND u.state='active' AND NOT u.is_bot
        AND (u.locked_until IS NULL OR u.locked_until<=now())",handle,credential)
        .fetch_optional(pool).await
}

pub async fn complete(
    pool: &PgPool,
    stored: &Stored,
    updated: &Value,
    session: &NewSession<'_>,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let id = stored.user_id;
    let active=sqlx::query!("UPDATE users SET last_login_at=now(),failed_attempts=0,updated_at=now()
        WHERE id=$1 AND state='active' AND NOT is_bot AND (locked_until IS NULL OR locked_until<=now())",id)
        .execute(&mut *tx).await?;
    if active.rows_affected() != 1 {
        return Ok(false);
    }
    // A competing assertion must never overwrite a newer signature counter.
    let changed = sqlx::query!(
        "UPDATE webauthn_credentials SET passkey=$1,last_used_at=now(),updated_at=now()
        WHERE user_id=$2 AND id=$3 AND passkey=$4",
        updated,
        id,
        stored.id,
        &stored.passkey
    )
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        return Ok(false);
    }
    issue(&mut tx, id, session, true, false).await?;
    audit(&mut tx, Some(id), id, "auth.passkey").await?;
    notify(&mut tx, id, "login").await?;
    tx.commit().await?;
    Ok(true)
}

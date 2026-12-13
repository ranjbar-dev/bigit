//! Account keys are never selected or changed by ID alone.
use sqlx::{PgConnection, PgPool, Result};

pub struct SshKey {
    pub id: i64,
    pub title: String,
    pub key_type: String,
    pub public_key: String,
    pub fingerprint_sha256: String,
    pub expires_at: Option<String>,
}

pub struct GpgKey {
    pub id: i64,
    pub key_id: String,
    pub fingerprint: String,
    pub public_key: String,
    pub emails: Vec<String>,
}

pub async fn ssh_keys(pool: &PgPool, user: i64, cursor: i64, count: i64) -> Result<Vec<SshKey>> {
    sqlx::query_as!(
        SshKey,
        r#"SELECT id,title,key_type,public_key,fingerprint_sha256,
        to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "expires_at?"
        FROM ssh_keys WHERE user_id=$1 AND id>$2 ORDER BY id LIMIT $3"#,
        user,
        cursor,
        count
    )
    .fetch_all(pool)
    .await
}
pub async fn gpg_keys(pool: &PgPool, user: i64, cursor: i64, count: i64) -> Result<Vec<GpgKey>> {
    sqlx::query_as!(
        GpgKey,
        "SELECT id,key_id,fingerprint,public_key,emails
        FROM gpg_keys WHERE user_id=$1 AND id>$2 ORDER BY id LIMIT $3",
        user,
        cursor,
        count
    )
    .fetch_all(pool)
    .await
}

async fn audit(db: &mut PgConnection, user: i64, kind: &str, id: i64, action: &str) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,entity_type,entity_id,action)
        VALUES($1,$2,$3,$4)",
        user,
        kind,
        id,
        action
    )
    .execute(&mut *db)
    .await?;
    crate::identity::notify(db, user, "keys_changed").await
}

pub async fn add_ssh(
    pool: &PgPool,
    user: i64,
    title: &str,
    kind: &str,
    key: &str,
    fingerprint: &str,
    expiry: Option<i64>,
) -> Result<Option<SshKey>> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query_as!(
        SshKey,
        r#"INSERT INTO ssh_keys(user_id,title,key_type,public_key,fingerprint_sha256,expires_at)
        SELECT $1,$2,$3,$4,$5,to_timestamp($6::bigint)
        WHERE $6::bigint IS NULL OR to_timestamp($6::bigint)>now()
        RETURNING id,title,key_type,public_key,fingerprint_sha256,
          to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "expires_at?""#,
        user,
        title,
        kind,
        key,
        fingerprint,
        expiry
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(row) = &row {
        audit(&mut tx, user, "ssh_key", row.id, "ssh_key.create").await?;
    }
    tx.commit().await?;
    Ok(row)
}

pub async fn add_gpg(
    pool: &PgPool,
    user: i64,
    key_id: &str,
    fingerprint: &str,
    key: &str,
    emails: &[String],
) -> Result<Option<GpgKey>> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query_as!(
        GpgKey,
        "INSERT INTO gpg_keys(user_id,key_id,fingerprint,public_key,emails)
        SELECT $1,$2,$3,$4,array_agg(email::text ORDER BY email::text) FROM user_emails
        WHERE user_id=$1 AND verified_at IS NOT NULL AND lower(email::text)=ANY($5::text[])
        HAVING count(*)>0 RETURNING id,key_id,fingerprint,public_key,emails",
        user,
        key_id,
        fingerprint,
        key,
        emails
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(row) = &row {
        audit(&mut tx, user, "gpg_key", row.id, "gpg_key.create").await?;
    }
    tx.commit().await?;
    Ok(row)
}

pub enum Kind {
    Ssh,
    Gpg,
}

pub async fn remove(pool: &PgPool, user: i64, id: i64, kind: Kind) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let (result, entity, action) = match kind {
        Kind::Ssh => (
            sqlx::query!("DELETE FROM ssh_keys WHERE user_id=$1 AND id=$2", user, id)
                .execute(&mut *tx)
                .await?,
            "ssh_key",
            "ssh_key.delete",
        ),
        Kind::Gpg => (
            sqlx::query!("DELETE FROM gpg_keys WHERE user_id=$1 AND id=$2", user, id)
                .execute(&mut *tx)
                .await?,
            "gpg_key",
            "gpg_key.delete",
        ),
    };
    if result.rows_affected() == 0 {
        return Ok(false);
    }
    audit(&mut tx, user, entity, id, action).await?;
    tx.commit().await?;
    Ok(true)
}
pub fn conflict(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .is_some_and(|err| err.is_unique_violation())
}

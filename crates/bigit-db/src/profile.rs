//! Personal profile, primary email change and notification preferences.
//! Email change tokens are persisted only as hashes; job payloads carry a nonce
//! or a sealed previous address, never a token or a plaintext address.
use serde_json::json;
use sqlx::{PgConnection, PgPool, Result};

async fn audit(
    db: &mut PgConnection,
    id: i64,
    action: &str,
    details: serde_json::Value,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES($1,$2,'user',$1,$3)",
        id,
        action,
        details
    )
    .execute(db)
    .await?;
    Ok(())
}

pub enum Avatar<'a> {
    Keep,
    /// A re-encoded PNG still and, for an animated avatar, the re-encoded GIF.
    Replace {
        png: &'a [u8],
        gif: Option<&'a [u8]>,
    },
    Remove,
}

pub struct Changes<'a> {
    pub name: Option<&'a str>,
    pub theme: Option<&'a str>,
    pub locale: Option<&'a str>,
    pub avatar: Avatar<'a>,
}

/// Apply a profile change and record it in the same transaction.
/// Returns false if the account is not active.
pub async fn update(pool: &PgPool, id: i64, changes: &Changes<'_>) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let (png, gif, remove) = match changes.avatar {
        Avatar::Keep => (None, None, false),
        Avatar::Replace { png, gif } => (Some(png), gif, false),
        Avatar::Remove => (None, None, true),
    };
    // The version suffix busts caches whenever the image changes (the animation, if any,
    // includes the still).
    let updated = sqlx::query!(
        "UPDATE users SET name=coalesce($2,name),theme=coalesce($3,theme),locale=coalesce($4,locale),
        avatar_path=CASE WHEN $5 THEN NULL
            WHEN $6::bytea IS NOT NULL THEN '/-/avatars/'||id||'?v='||left(encode(sha256(coalesce($7::bytea,$6::bytea)),'hex'),16)
            ELSE avatar_path END,updated_at=now()
        WHERE id=$1 AND state='active' RETURNING id",
        id,
        changes.name,
        changes.theme,
        changes.locale,
        remove,
        png,
        gif
    )
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Ok(false);
    }
    if let Some(png) = png {
        sqlx::query!(
            "INSERT INTO user_avatars(user_id,png,gif) VALUES($1,$2,$3)
            ON CONFLICT(user_id) DO UPDATE SET png=excluded.png,gif=excluded.gif",
            id,
            png,
            gif
        )
        .execute(&mut *tx)
        .await?;
    } else if remove {
        sqlx::query!("DELETE FROM user_avatars WHERE user_id=$1", id)
            .execute(&mut *tx)
            .await?;
    }
    let mut fields = Vec::new();
    for (field, set) in [
        ("name", changes.name.is_some()),
        ("theme", changes.theme.is_some()),
        ("locale", changes.locale.is_some()),
        ("avatar", !matches!(changes.avatar, Avatar::Keep)),
    ] {
        if set {
            fields.push(field);
        }
    }
    audit(&mut tx, id, "profile.update", json!({ "fields": fields })).await?;
    tx.commit().await?;
    Ok(true)
}

pub struct AvatarImage {
    pub version: String,
    /// Absent when the caller already holds this version.
    pub bytes: Option<Vec<u8>>,
    /// `bytes` is the animated GIF (otherwise a PNG).
    pub gif: bool,
}

/// The avatar of user `id`: the animation when there is one, or the PNG still (`still`).
pub async fn avatar(
    pool: &PgPool,
    id: i64,
    known: Option<&str>,
    still: bool,
) -> Result<Option<AvatarImage>> {
    sqlx::query_as!(
        AvatarImage,
        r#"SELECT split_part(u.avatar_path,'?v=',2) AS "version!",
        CASE WHEN split_part(u.avatar_path,'?v=',2) IS DISTINCT FROM $2
            THEN CASE WHEN $3 THEN a.png ELSE coalesce(a.gif,a.png) END END AS bytes,
        (a.gif IS NOT NULL AND NOT $3) AS "gif!"
        FROM users u JOIN user_avatars a ON a.user_id=u.id
        WHERE u.id=$1 AND u.avatar_path IS NOT NULL"#,
        id,
        known,
        still
    )
    .fetch_optional(pool)
    .await
}

/// Queue a confirmation for a new primary address, replacing any pending change.
/// An address already in use by any account is accepted silently and nothing is sent.
pub async fn request_email(
    pool: &PgPool,
    id: i64,
    email: &str,
    token_hash: &[u8],
    nonce: &str,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    sqlx::query!(
        "SELECT id FROM users WHERE id=$1 AND state='active' FOR UPDATE",
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!("DELETE FROM email_changes WHERE user_id=$1", id)
        .execute(&mut *tx)
        .await?;
    let taken = sqlx::query_scalar!(
        r#"SELECT (EXISTS(SELECT 1 FROM users WHERE email=$1::text::citext)
            OR EXISTS(SELECT 1 FROM user_emails WHERE email=$1::text::citext AND user_id<>$2)) AS "taken!""#,
        email,
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    if !taken {
        sqlx::query!(
            "INSERT INTO email_changes(user_id,email,token_hash,expires_at)
            VALUES($1,$2::text::citext,$3,now()+interval '30 minutes')",
            id,
            email,
            token_hash
        )
        .execute(&mut *tx)
        .await?;
        let data = json!({"event":"confirm_email","user_id":id,"nonce":nonce});
        sqlx::query!(
            "INSERT INTO jobs(kind,payload) VALUES('send_email',$1)",
            data
        )
        .execute(&mut *tx)
        .await?;
    }
    audit(&mut tx, id, "email.change_requested", json!({})).await?;
    tx.commit().await
}

/// The pending address for a confirmation job, if that request is still current.
pub async fn destination(pool: &PgPool, id: i64, token_hash: &[u8]) -> Result<Option<String>> {
    sqlx::query_scalar!(
        r#"SELECT c.email::text AS "email!" FROM email_changes c JOIN users u ON u.id=c.user_id
        WHERE c.user_id=$1 AND c.token_hash=$2 AND c.expires_at>now() AND u.state='active'"#,
        id,
        token_hash
    )
    .fetch_optional(pool)
    .await
}

pub enum Confirmation {
    Changed,
    Invalid,
}

/// Consume a confirmation token for `id`, switch the primary address, sign out every
/// other session and notify the previous address. `seal` encrypts the previous
/// address for the notification job with the given job id.
pub async fn confirm_email<F>(
    pool: &PgPool,
    id: i64,
    session: i64,
    token_hash: &[u8],
    seal: F,
) -> Result<Confirmation>
where
    F: FnOnce(i64, &str) -> Option<String>,
{
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let Some(change) = sqlx::query!(
        r#"SELECT u.email::text AS "previous!",c.email::text AS "next!" FROM users u
        JOIN email_changes c ON c.user_id=u.id
        WHERE u.id=$1 AND u.state='active' AND c.token_hash=$2 AND c.expires_at>now()
        FOR UPDATE OF u,c"#,
        id,
        token_hash
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(Confirmation::Invalid);
    };
    sqlx::query!("DELETE FROM email_changes WHERE user_id=$1", id)
        .execute(&mut *tx)
        .await?;
    let taken = sqlx::query_scalar!(
        r#"SELECT (EXISTS(SELECT 1 FROM users WHERE email=$1::text::citext AND id<>$2)
            OR EXISTS(SELECT 1 FROM user_emails WHERE email=$1::text::citext AND user_id<>$2)) AS "taken!""#,
        change.next,
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        // The address was claimed after the request; the token is spent.
        tx.commit().await?;
        return Ok(Confirmation::Invalid);
    }
    // A concurrent claim surfaces as a unique violation and rolls everything back.
    sqlx::query!(
        "UPDATE users SET email=$2::text::citext,email_verified_at=now(),updated_at=now() WHERE id=$1",
        id,
        change.next
    )
    .execute(&mut *tx)
    .await?;
    // As in GitLab, the previous primary stays a verified secondary address.
    sqlx::query!(
        "INSERT INTO user_emails(user_id,email,verified_at) VALUES($1,$2::text::citext,now()),($1,$3::text::citext,now())
        ON CONFLICT(email) DO UPDATE SET verified_at=coalesce(user_emails.verified_at,now()),updated_at=now()
        WHERE user_emails.user_id=$1",
        id,
        change.next,
        change.previous
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE sessions SET revoked_at=now(),updated_at=now()
        WHERE user_id=$1 AND id<>$2 AND revoked_at IS NULL",
        id,
        session
    )
    .execute(&mut *tx)
    .await?;
    audit(&mut tx, id, "email.change", json!({})).await?;
    let job = sqlx::query_scalar!(
        "INSERT INTO jobs(kind,payload) VALUES('send_email','{}') RETURNING id"
    )
    .fetch_one(&mut *tx)
    .await?;
    let sealed = seal(job, &change.previous)
        .ok_or_else(|| sqlx::Error::Protocol("previous address could not be sealed".into()))?;
    let data = json!({"event":"email_changed","user_id":id,"recipient":sealed});
    sqlx::query!("UPDATE jobs SET payload=$2 WHERE id=$1", job, data)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Confirmation::Changed)
}

pub const LEVELS: [&str; 5] = ["global", "watch", "participating", "mention", "disabled"];

/// Effective stored level: a source inherits (`global`), the account defaults to participating.
pub async fn notification_level(
    pool: &PgPool,
    id: i64,
    source: Option<(&str, i64)>,
) -> Result<String> {
    let (kind, source_id) = source.unzip();
    let level = sqlx::query_scalar!(
        "SELECT level FROM notification_settings
        WHERE user_id=$1 AND source_type IS NOT DISTINCT FROM $2 AND source_id IS NOT DISTINCT FROM $3",
        id,
        kind,
        source_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(level.unwrap_or_else(|| {
        if source.is_some() {
            "global"
        } else {
            "participating"
        }
        .into()
    }))
}

pub async fn set_notification_level(
    pool: &PgPool,
    id: i64,
    source: Option<(&str, i64)>,
    level: &str,
) -> Result<String> {
    let (kind, source_id) = source.unzip();
    sqlx::query_scalar!(
        "INSERT INTO notification_settings(user_id,source_type,source_id,level) VALUES($1,$2,$3,$4)
        ON CONFLICT(user_id,source_type,source_id) DO UPDATE SET level=excluded.level RETURNING level",
        id,
        kind,
        source_id,
        level
    )
    .fetch_one(pool)
    .await
}

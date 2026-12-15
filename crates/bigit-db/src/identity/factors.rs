//! Self-service second-factor changes: turning TOTP off and replacing recovery codes.
//! A user under 2FA enforcement (instance or group, AUTH-4) never loses their last factor.
use super::{NewSession, audit, issue, notify, passkeys::lock_sudo};
use sqlx::{PgPool, Result};

pub enum Outcome {
    Done,
    /// TOTP is not enabled (nothing to disable or regenerate).
    NotEnabled,
    /// 2FA is enforced for the user and no other second factor (passkey) remains.
    Required,
}

/// Turn TOTP off: forget the secret, the last step and every recovery code, revoke the
/// user's other sessions, rotate the current one (keeping its absolute expiry), audit and
/// queue the security email, all in one transaction.
pub async fn disable_totp(pool: &PgPool, user: i64, session: &NewSession<'_>) -> Result<Outcome> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    // The sudo session must still be live when the change commits.
    lock_sudo(&mut tx, user, session.previous).await?;
    let Some(row) = sqlx::query!(
        r#"SELECT (totp_enabled_at IS NOT NULL) AS "enabled!",
        EXISTS(SELECT 1 FROM webauthn_credentials w WHERE w.user_id=users.id) AS "passkey!",
        two_factor_required(id) AS "required!"
        FROM users WHERE id=$1 AND state='active' AND NOT is_bot FOR UPDATE"#,
        user
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(Outcome::NotEnabled);
    };
    if !row.enabled {
        return Ok(Outcome::NotEnabled);
    }
    if row.required && !row.passkey {
        return Ok(Outcome::Required);
    }
    sqlx::query!(
        "UPDATE users SET totp_secret_enc=NULL,totp_enabled_at=NULL,totp_last_step=NULL,updated_at=now()
         WHERE id=$1",
        user
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("DELETE FROM recovery_codes WHERE user_id=$1", user)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "UPDATE sessions SET revoked_at=now(),updated_at=now()
         WHERE user_id=$1 AND id<>$2 AND revoked_at IS NULL",
        user,
        session.previous
    )
    .execute(&mut *tx)
    .await?;
    issue(&mut tx, user, session, true, true).await?;
    audit(&mut tx, Some(user), user, "totp.disabled").await?;
    notify(&mut tx, user, "totp_disabled").await?;
    tx.commit().await?;
    Ok(Outcome::Done)
}

/// Replace every recovery code (used or not) with `codes` (hashes) while TOTP is enabled.
pub async fn replace_recovery_codes(
    pool: &PgPool,
    user: i64,
    codes: &[Vec<u8>],
) -> Result<Outcome> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let enabled = sqlx::query_scalar!(
        r#"SELECT (totp_enabled_at IS NOT NULL) AS "enabled!" FROM users
        WHERE id=$1 AND state='active' AND NOT is_bot FOR UPDATE"#,
        user
    )
    .fetch_optional(&mut *tx)
    .await?;
    if enabled != Some(true) {
        return Ok(Outcome::NotEnabled);
    }
    sqlx::query!("DELETE FROM recovery_codes WHERE user_id=$1", user)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "INSERT INTO recovery_codes(user_id,code_hash) SELECT $1,unnest($2::bytea[])",
        user,
        codes
    )
    .execute(&mut *tx)
    .await?;
    audit(&mut tx, Some(user), user, "totp.recovery_codes").await?;
    notify(&mut tx, user, "recovery_codes").await?;
    tx.commit().await?;
    Ok(Outcome::Done)
}

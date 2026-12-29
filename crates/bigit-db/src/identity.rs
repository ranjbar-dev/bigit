//! Transactions for the account and session lifecycle. No bearer secrets are persisted.
use serde_json::json;
use sqlx::{PgConnection, PgPool, Result};
pub mod factors;
pub mod passkeys;
#[cfg(test)]
mod tests;

pub struct Account {
    pub avatar_path: Option<String>,
    pub theme: String,
    pub locale: String,
    pub default_visibility: String,
    pub enrollment_required: bool,
    pub id: i64,
    pub username: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub totp_enabled: bool,
    /// The personal namespace (`/<username>`).
    pub namespace_id: Option<i64>,
}
pub struct Credentials {
    pub has_passkey: bool,
    pub id: i64,
    pub password_hash: Option<String>,
    pub active: bool,
    pub totp_enabled: bool,
}
pub struct Principal {
    pub impersonator_id: Option<i64>,
    pub enrollment_required: bool,
    pub id: i64,
    pub user_id: i64,
    pub mfa_verified: bool,
    pub sudo: bool,
    /// When re-authentication expires (RFC 3339), while it is still in force.
    pub sudo_until: Option<String>,
    pub is_admin: bool,
    pub csrf_hash: Vec<u8>,
}
impl Principal {
    /// The principal of a personal access token: no session (`id` 0 never names one), no
    /// sudo mode, no administrator powers and no CSRF secret.
    pub fn token(user_id: i64) -> Self {
        Self {
            impersonator_id: None,
            enrollment_required: false,
            id: 0,
            user_id,
            mfa_verified: true,
            sudo: false,
            sudo_until: None,
            is_admin: false,
            csrf_hash: Vec::new(),
        }
    }
}
pub struct Session {
    pub impersonator_id: Option<i64>,
    pub id: i64,
    pub user_agent: Option<String>,
    pub last_seen_at: String,
    pub expires_at: String,
}
pub struct NewSession<'a> {
    pub previous: Option<i64>,
    pub token_hash: &'a [u8],
    pub csrf_hash: &'a [u8],
    pub ip: &'a str,
    pub user_agent: Option<&'a str>,
}

async fn audit(db: &mut PgConnection, actor: Option<i64>, id: i64, action: &str) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id) VALUES($1,$2,'user',$3)",
        actor,
        action,
        id
    )
    .execute(db)
    .await?;
    Ok(())
}

pub(crate) async fn notify(db: &mut PgConnection, id: i64, event: &str) -> Result<()> {
    let data = json!({"user_id":id,"event":event});
    sqlx::query!(
        "INSERT INTO jobs(kind,payload) VALUES('send_email',$1)",
        data
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn account(pool: &PgPool, id: i64) -> Result<Account> {
    sqlx::query_as!(Account,r#"SELECT id,username::text AS "username!",email::text AS "email!",name,is_admin,avatar_path,theme,locale,
      (totp_enabled_at IS NOT NULL) AS "totp_enabled!",enrollment_due(id) AS "enrollment_required!",coalesce((SELECT value->>'default_visibility' FROM instance_settings WHERE key='security'),'private') AS "default_visibility!",(SELECT n.id FROM namespaces n WHERE n.kind='user' AND n.owner_user_id=users.id) AS namespace_id FROM users WHERE id=$1 AND state<>'blocked'"#,id).fetch_one(pool).await
}

pub async fn invite(
    pool: &PgPool,
    actor: Option<i64>,
    username: &str,
    email: &str,
    name: &str,
    token_hash: &[u8],
    nonce: Option<&str>,
) -> Result<Account> {
    let mut tx = pool.begin().await?;
    let account=sqlx::query_as!(Account,r#"INSERT INTO users(username,email,name,is_admin) VALUES ($1::text,$2::text,$3,$4)
    RETURNING id,username::text as "username!",email::text as "email!",name,is_admin,avatar_path,theme,locale,false as "totp_enabled!",false as "enrollment_required!",coalesce((SELECT value->>'default_visibility' FROM instance_settings WHERE key='security'),'private') AS "default_visibility!",NULL::bigint AS namespace_id"#,username,email,name,actor.is_none()).fetch_one(&mut *tx).await?;
    sqlx::query!("INSERT INTO namespaces(kind,path,full_path,owner_user_id,depth) VALUES('user',lower($1::text),lower($1::text),$2,1)",username,account.id).execute(&mut *tx).await?;
    let invite=sqlx::query!("INSERT INTO invitations(email,invited_by,target_type,target_id,token_hash,expires_at) VALUES ($1::text,$2,'user',$3,$4,now()+interval '24 hours') RETURNING id",email,actor,account.id,token_hash).fetch_one(&mut *tx).await?;
    if let Some(nonce) = nonce {
        let data = json!({"invite_id":invite.id,"nonce":nonce,"event":"invitation"});
        sqlx::query!(
            "INSERT INTO jobs(kind,payload) VALUES('send_email',$1)",
            data
        )
        .execute(&mut *tx)
        .await?;
    }
    audit(
        &mut tx,
        actor,
        account.id,
        if actor.is_none() {
            "admin.create"
        } else {
            "user.invite"
        },
    )
    .await?;
    tx.commit().await?;
    Ok(account)
}

/// The name of the account with this primary address, to greet its owner.
pub async fn name_of(pool: &PgPool, email: &str) -> Result<Option<String>> {
    sqlx::query_scalar!("SELECT name FROM users WHERE email=$1::text::citext", email)
        .fetch_optional(pool)
        .await
}

pub async fn invitation_address(
    pool: &PgPool,
    id: i64,
    token_hash: &[u8],
) -> Result<Option<String>> {
    Ok(sqlx::query!(r#"SELECT email::text as "email!" FROM invitations WHERE id=$1 AND token_hash=$2 AND accepted_at IS NULL AND expires_at>now()"#,id,token_hash).fetch_optional(pool).await?.map(|r|r.email))
}

pub async fn forgot_password(pool: &PgPool, email: &str, hash: &[u8], nonce: &str) -> Result<()> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let account = sqlx::query!(
        "SELECT id FROM users WHERE email=$1::text::citext AND state='active'
            AND NOT is_bot AND email_verified_at IS NOT NULL FOR UPDATE",
        email
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(user) = account {
        sqlx::query!(
            "UPDATE password_resets SET used_at=now(),updated_at=now()
                WHERE user_id=$1 AND used_at IS NULL",
            user.id
        )
        .execute(&mut *tx)
        .await?;
        let reset = sqlx::query!(
            "INSERT INTO password_resets(user_id,token_hash,expires_at)
                VALUES ($1,$2,now()+interval '30 minutes') RETURNING id",
            user.id,
            hash
        )
        .fetch_one(&mut *tx)
        .await?;
        let data = json!({"event":"reset","nonce":nonce,"reset_id":reset.id});
        sqlx::query!(
            "INSERT INTO jobs(kind,payload) VALUES('send_email',$1)",
            data
        )
        .execute(&mut *tx)
        .await?;
        audit(&mut tx, None, user.id, "password.requested").await?;
    }
    tx.commit().await
}

pub async fn reset_address(pool: &PgPool, id: i64, hash: &[u8]) -> Result<Option<String>> {
    Ok(sqlx::query!(
        r#"SELECT u.email::text AS "email!" FROM password_resets r JOIN users u ON u.id=r.user_id
            WHERE r.id=$1 AND r.token_hash=$2 AND r.used_at IS NULL AND r.expires_at>now()
            AND u.state='active' AND NOT u.is_bot AND u.email_verified_at IS NOT NULL"#,
        id,
        hash
    )
    .fetch_optional(pool)
    .await?
    .map(|row| row.email))
}

pub async fn reset_password(pool: &PgPool, hash: &[u8], password_hash: &str) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    // Acquire the user lock before the token lock, as in reset issuance.
    let user = sqlx::query!(
        "SELECT u.id FROM users u JOIN password_resets r ON r.user_id=u.id
         WHERE r.token_hash=$1 AND r.used_at IS NULL AND r.expires_at>now()
           AND u.state='active' AND NOT u.is_bot AND u.email_verified_at IS NOT NULL
         FOR UPDATE OF u",
        hash
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(user) = user else { return Ok(false) };
    let consumed = sqlx::query!(
        "UPDATE password_resets SET used_at=now(),updated_at=now()
         WHERE user_id=$1 AND token_hash=$2 AND used_at IS NULL AND expires_at>now()",
        user.id,
        hash
    )
    .execute(&mut *tx)
    .await?;
    if consumed.rows_affected() != 1 {
        return Ok(false);
    }
    sqlx::query!(
        "UPDATE users SET password_hash=$2,updated_at=now() WHERE id=$1",
        user.id,
        password_hash
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE sessions SET revoked_at=now(),updated_at=now()
            WHERE user_id=$1 AND revoked_at IS NULL",
        user.id
    )
    .execute(&mut *tx)
    .await?;
    audit(&mut tx, Some(user.id), user.id, "password.reset").await?;
    notify(&mut tx, user.id, "password_changed").await?;
    tx.commit().await?;
    Ok(true)
}

/// The stored hash of an active, unlocked human account, if it has a password.
pub async fn password_hash(pool: &PgPool, id: i64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar!(
        "SELECT password_hash FROM users WHERE id=$1 AND state='active' AND NOT is_bot
         AND (locked_until IS NULL OR locked_until<=now())",
        id
    )
    .fetch_optional(pool)
    .await?
    .flatten())
}

/// Replace the password of a signed-in user. `previous_hash` must still be the stored
/// hash (the one the current password was verified against), so a concurrent change
/// or reset wins and this one fails. In one transaction: store the new hash, revoke
/// every other session, spend pending reset links, rotate the current session
/// (keeping its absolute expiry), audit and queue the security notice.
pub async fn change_password(
    pool: &PgPool,
    id: i64,
    previous_hash: &str,
    password_hash: &str,
    session: &NewSession<'_>,
) -> Result<bool> {
    let current = session.previous.ok_or(sqlx::Error::RowNotFound)?;
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let changed = sqlx::query!(
        "UPDATE users SET password_hash=$3,failed_attempts=0,updated_at=now()
         WHERE id=$1 AND password_hash=$2 AND state='active' AND NOT is_bot
           AND (locked_until IS NULL OR locked_until<=now()) RETURNING id",
        id,
        previous_hash,
        password_hash
    )
    .fetch_optional(&mut *tx)
    .await?;
    if changed.is_none() {
        return Ok(false);
    }
    sqlx::query!(
        "UPDATE sessions SET revoked_at=now(),updated_at=now()
         WHERE user_id=$1 AND id<>$2 AND revoked_at IS NULL",
        id,
        current
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE password_resets SET used_at=now(),updated_at=now()
         WHERE user_id=$1 AND used_at IS NULL",
        id
    )
    .execute(&mut *tx)
    .await?;
    issue(&mut tx, id, session, true, true).await?;
    audit(&mut tx, Some(id), id, "password.change").await?;
    notify(&mut tx, id, "password_changed").await?;
    tx.commit().await?;
    Ok(true)
}

async fn issue(
    db: &mut PgConnection,
    id: i64,
    session: &NewSession<'_>,
    verified: bool,
    inherit_expiry: bool,
) -> Result<()> {
    if let Some(previous) = session.previous {
        let retired=sqlx::query!("UPDATE sessions SET revoked_at=now(),updated_at=now() WHERE id=$1 AND revoked_at IS NULL AND expires_at>now() AND (NOT $2 OR user_id=$3)",previous,inherit_expiry,id).execute(&mut *db).await?;
        if retired.rows_affected() != 1 {
            return Err(sqlx::Error::RowNotFound);
        }
    }
    let previous = session.previous.filter(|_| inherit_expiry);
    sqlx::query!("INSERT INTO sessions(user_id,token_hash,csrf_hash,ip,user_agent,mfa_verified,sudo_until,expires_at)
        VALUES ($1,$2,$3,$4::text::inet,$5,$6,CASE WHEN $6 THEN now()+interval '10 minutes' END,
            coalesce((SELECT expires_at FROM sessions WHERE id=$7),
            CASE WHEN $6 THEN now()+interval '30 days' ELSE now()+interval '5 minutes' END))",
        id,session.token_hash,session.csrf_hash,session.ip,session.user_agent,verified,previous).execute(db).await?;
    Ok(())
}

pub async fn accept(
    pool: &PgPool,
    hash: &[u8],
    password: &str,
    session: &NewSession<'_>,
) -> Result<Option<i64>> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let Some(invite)=sqlx::query!("UPDATE invitations SET accepted_at=now(),updated_at=now() WHERE token_hash=$1 AND target_type='user' AND accepted_at IS NULL AND expires_at>now() RETURNING target_id",hash).fetch_optional(&mut *tx).await? else {return Ok(None)};
    let id = invite.target_id;
    sqlx::query!("UPDATE users SET state='active',password_hash=$2,email_verified_at=now(),last_login_at=now(),updated_at=now() WHERE id=$1 AND state='pending' RETURNING id",id,password).fetch_one(&mut *tx).await?;
    sqlx::query!("INSERT INTO user_emails(user_id,email,verified_at) SELECT id,email,now() FROM users WHERE id=$1",id).execute(&mut *tx).await?;
    issue(&mut tx, id, session, true, false).await?;
    audit(&mut tx, Some(id), id, "invitation.accept").await?;
    tx.commit().await?;
    Ok(Some(id))
}

/// A fixed-window limit: at most `max` requests per `window_seconds` for one bucket key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    pub max: u32,
    pub window_seconds: u32,
}

impl Limit {
    /// Authentication and credential buckets (SECURITY.md §2): 10 per 15 minutes.
    pub const STRICT: Limit = Limit {
        max: 10,
        window_seconds: 900,
    };
}

pub struct Window {
    pub allowed: bool,
    /// The bucket's limit, reported as `RateLimit-Limit`.
    pub limit: u32,
    pub remaining: u32,
    pub reset_seconds: i32,
}

/// Count one request against `key` under `limit`. The window starts with the first
/// request and restarts once it has elapsed; requests over the limit are not counted.
pub async fn throttle(pool: &PgPool, key: &str, limit: Limit) -> Result<Window> {
    let max = limit.max.max(1) as f32;
    let seconds = i32::try_from(limit.window_seconds.max(1)).unwrap_or(i32::MAX);
    let row = sqlx::query!(
        "INSERT INTO rate_limit_buckets AS b(key,tokens) VALUES ($1,1)
        ON CONFLICT (key) DO UPDATE SET
        tokens=CASE WHEN b.updated_at<=now()-make_interval(secs=>$3) THEN 1 ELSE b.tokens+1 END,
        updated_at=CASE WHEN b.updated_at<=now()-make_interval(secs=>$3) THEN now() ELSE b.updated_at END
        WHERE b.tokens<$2 OR b.updated_at<=now()-make_interval(secs=>$3)
        RETURNING tokens,ceil(extract(epoch FROM updated_at + make_interval(secs=>$3) - now()))::int AS seconds",
        key,
        max,
        f64::from(seconds)
    )
    .fetch_optional(pool)
    .await?;
    if let Some(r) = row {
        Ok(Window {
            allowed: true,
            limit: limit.max,
            remaining: limit.max.saturating_sub(r.tokens.max(0.0) as u32),
            reset_seconds: r.seconds.unwrap_or(seconds).clamp(1, seconds),
        })
    } else {
        let reset = sqlx::query!(
            "SELECT ceil(extract(epoch FROM updated_at + make_interval(secs=>$2) - now()))::int AS seconds
            FROM rate_limit_buckets WHERE key=$1",
            key,
            f64::from(seconds)
        )
        .fetch_optional(pool)
        .await?;
        Ok(Window {
            allowed: false,
            limit: limit.max,
            remaining: 0,
            reset_seconds: reset.and_then(|r| r.seconds).unwrap_or(1).clamp(1, seconds),
        })
    }
}

/// Gives back one attempt taken by [`throttle`], for a bucket that limits failures only.
/// Taking it first and returning it on success keeps parallel guesses within the limit.
pub async fn refund(pool: &PgPool, key: &str) -> Result<()> {
    sqlx::query!(
        "UPDATE rate_limit_buckets SET tokens=greatest(tokens-1,0) WHERE key=$1",
        key
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn credentials(pool: &PgPool, login: &str) -> Result<Option<Credentials>> {
    sqlx::query_as!(Credentials,r#"SELECT id,password_hash,
       (state='active' AND NOT is_bot AND (locked_until IS NULL OR locked_until<=now())) AS "active!",
       (totp_enabled_at IS NOT NULL) AS "totp_enabled!",
       EXISTS(SELECT 1 FROM webauthn_credentials w WHERE w.user_id=users.id) AS "has_passkey!"
       FROM users WHERE username=$1::text::citext OR email=$1::text::citext"#,login).fetch_optional(pool).await
}

/// The signed-in user's own credentials for re-authentication (sudo mode), looked up by
/// id rather than by login, with the seconds left on a soft lock.
pub struct Reauthentication {
    pub username: String,
    pub credentials: Credentials,
    pub locked_seconds: Option<i32>,
}

pub async fn reauthentication(pool: &PgPool, id: i64) -> Result<Option<Reauthentication>> {
    let row = sqlx::query!(
        r#"SELECT id,username::text AS "username!",password_hash,
       (state='active' AND NOT is_bot AND (locked_until IS NULL OR locked_until<=now())) AS "active!",
       (totp_enabled_at IS NOT NULL) AS "totp_enabled!",
       EXISTS(SELECT 1 FROM webauthn_credentials w WHERE w.user_id=users.id) AS "has_passkey!",
       CASE WHEN locked_until>now() THEN greatest(ceil(extract(epoch FROM locked_until-now())),1)::int END AS "locked_seconds?"
       FROM users WHERE id=$1"#,
        id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| Reauthentication {
        username: r.username,
        locked_seconds: r.locked_seconds,
        credentials: Credentials {
            has_passkey: r.has_passkey,
            id: r.id,
            password_hash: r.password_hash,
            active: r.active,
            totp_enabled: r.totp_enabled,
        },
    }))
}

pub async fn failed(pool: &PgPool, user: Option<i64>) -> Result<()> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    if let Some(id) = user {
        let lock=sqlx::query!(r#"UPDATE users SET
        failed_attempts=CASE WHEN failed_attempts>=19 THEN 0 ELSE failed_attempts+1 END,
        locked_until=CASE WHEN failed_attempts>=19 THEN now()+interval '30 minutes' END,updated_at=now()
        WHERE id=$1 AND state='active' AND (locked_until IS NULL OR locked_until<=now())
        RETURNING (locked_until IS NOT NULL) AS "locked!""#,id).fetch_optional(&mut *tx).await?;
        if lock.is_some_and(|r| r.locked) {
            notify(&mut tx, id, "lock").await?;
            audit(&mut tx, None, id, "auth.locked").await?;
        }
    }
    sqlx::query!(
        "INSERT INTO audit_events(action,entity_type,entity_id) VALUES('auth.failure','user',$1)",
        user
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

pub async fn login(
    pool: &PgPool,
    credentials: &Credentials,
    rehash: Option<&str>,
    session: &NewSession<'_>,
    sudo: bool,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let id = credentials.id;
    let verified = sudo || !(credentials.totp_enabled || credentials.has_passkey);
    // Serialize with passkey enrollment before checking current factor requirements.
    sqlx::query!("SELECT id FROM users WHERE id=$1 FOR UPDATE", id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query!("UPDATE users SET password_hash=coalesce($3,password_hash),updated_at=now(),
       last_login_at=CASE WHEN $4 THEN now() ELSE last_login_at END,failed_attempts=CASE WHEN $4 THEN 0 ELSE failed_attempts END
       WHERE id=$1 AND state='active' AND password_hash=$2 AND NOT is_bot AND
       (totp_enabled_at IS NOT NULL)=$5 AND (locked_until IS NULL OR locked_until<=now())
       AND EXISTS(SELECT 1 FROM webauthn_credentials WHERE user_id=$1)=$6 RETURNING id",
       id,credentials.password_hash.as_deref(),rehash,verified,credentials.totp_enabled,credentials.has_passkey).fetch_one(&mut *tx).await?;
    issue(&mut tx, id, session, verified, sudo).await?;
    let event = if sudo {
        "auth.sudo"
    } else if verified {
        "auth.login"
    } else {
        "auth.pending"
    };
    audit(&mut tx, Some(id), id, event).await?;
    if !sudo && verified {
        notify(&mut tx, id, "login").await?;
    }
    tx.commit().await
}

pub(crate) fn idle_days() -> Result<i32> {
    match std::env::var("BIGIT__SESSION_IDLE_DAYS") {
        Err(std::env::VarError::NotPresent) => Ok(7),
        value => value
            .ok()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|days| (1..=30).contains(days))
            .ok_or_else(|| {
                sqlx::Error::Configuration("BIGIT__SESSION_IDLE_DAYS must be 1–30".into())
            }),
    }
}

pub async fn resolve(pool: &PgPool, hash: &[u8]) -> Result<Option<Principal>> {
    // `last_seen_at` (idle timeout, session list) is written at most once a minute, so
    // concurrent requests of one session do not queue on its row lock.
    sqlx::query_as!(Principal,r#"WITH s AS (
        SELECT s.id,s.user_id,s.impersonator_id,s.mfa_verified,s.sudo_until,s.csrf_hash,s.last_seen_at,u.is_admin
        FROM sessions s JOIN users u ON u.id=s.user_id
        WHERE s.token_hash=$1 AND s.revoked_at IS NULL AND s.expires_at>now()
        AND s.last_seen_at>now()-make_interval(days => $2) AND u.state='active'
        AND (s.impersonator_id IS NULL OR (NOT u.is_admin AND EXISTS(SELECT FROM users a WHERE a.id=s.impersonator_id AND a.state='active' AND a.is_admin AND NOT enrollment_due(a.id))))
      ), seen AS (
        UPDATE sessions t SET last_seen_at=now(),updated_at=now() FROM s
        WHERE t.id=s.id AND s.last_seen_at<now()-interval '1 minute'
      )
      SELECT s.impersonator_id,enrollment_due(s.user_id) as "enrollment_required!",s.id AS "id!",s.user_id AS "user_id!",
      s.mfa_verified AS "mfa_verified!",coalesce(s.sudo_until>now(),false) AS "sudo!",CASE WHEN s.sudo_until>now() THEN to_char(s.sudo_until AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') END AS "sudo_until?",s.is_admin AS "is_admin!",s.csrf_hash AS "csrf_hash!" FROM s"#,hash,idle_days()?).fetch_optional(pool).await
}

pub async fn sessions(pool: &PgPool, id: i64, before: i64, take: i64) -> Result<Vec<Session>> {
    sqlx::query_as!(Session,r#"SELECT id,impersonator_id,user_agent,
    to_char(last_seen_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "last_seen_at!",
    to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "expires_at!"
    FROM sessions WHERE user_id=$1 AND revoked_at IS NULL AND expires_at>now() AND last_seen_at>now()-make_interval(days => $4) AND id>$2 ORDER BY id ASC LIMIT $3"#,
    id,before,take,idle_days()?).fetch_all(pool).await
}

pub async fn revoke(pool: &PgPool, id: i64, session_id: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let result=sqlx::query!("UPDATE sessions SET revoked_at=now(),updated_at=now() WHERE user_id=$1 AND id=$2 AND revoked_at IS NULL",id,session_id).execute(&mut *tx).await?;
    if result.rows_affected() == 0 {
        return Ok(false);
    }
    audit(&mut tx, Some(id), id, "session.revoke").await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn setup(pool: &PgPool, id: i64, encrypted: &[u8]) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let r=sqlx::query!("UPDATE users SET totp_secret_enc=$2,updated_at=now() WHERE id=$1 AND state='active' AND totp_enabled_at IS NULL",id,encrypted).execute(&mut *tx).await?;
    if r.rows_affected() == 0 {
        return Ok(false);
    }
    audit(&mut tx, Some(id), id, "totp.setup").await?;
    tx.commit().await?;
    Ok(true)
}
pub async fn seed(pool: &PgPool, id: i64, enabled: bool) -> Result<Option<Vec<u8>>> {
    Ok(sqlx::query!("SELECT totp_secret_enc FROM users WHERE id=$1 AND state='active' AND (totp_enabled_at IS NOT NULL)=$2",id,enabled).fetch_optional(pool).await?.and_then(|r|r.totp_secret_enc))
}

pub enum Proof<'a> {
    Otp { step: i64, encrypted: &'a [u8] },
    Recovery(&'a [u8]),
}

pub async fn confirm(
    pool: &PgPool,
    id: i64,
    proof: Proof<'_>,
    codes: Option<&[Vec<u8>]>,
    session: &NewSession<'_>,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let enabling = codes.is_some();
    let row=sqlx::query!("SELECT id FROM users WHERE id=$1 AND state='active' AND (locked_until IS NULL OR locked_until<=now()) AND (totp_enabled_at IS NULL)=$2 FOR UPDATE",id,enabling).fetch_optional(&mut *tx).await?;
    if row.is_none() {
        return Ok(false);
    }
    let used=match proof {
        Proof::Otp{step,encrypted}=>sqlx::query!("UPDATE users SET totp_enabled_at=coalesce(totp_enabled_at,now()),totp_last_step=$2,updated_at=now()
            WHERE id=$1 AND coalesce(totp_last_step,-1)<$2 AND totp_secret_enc=$3",id,step,encrypted).execute(&mut *tx).await?,
        Proof::Recovery(hash) if !enabling=>sqlx::query!("UPDATE recovery_codes SET used_at=now(),updated_at=now() WHERE user_id=$1 AND code_hash=$2 AND used_at IS NULL",id,hash).execute(&mut *tx).await?,
        _=>return Ok(false),
    };
    if used.rows_affected() != 1 {
        return Ok(false);
    }
    if let Some(codes) = codes {
        sqlx::query!(
            "INSERT INTO recovery_codes(user_id,code_hash) SELECT $1,unnest($2::bytea[])",
            id,
            codes
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!("UPDATE sessions SET revoked_at=now(),updated_at=now() WHERE user_id=$1 AND id<>$2 AND revoked_at IS NULL",id,session.previous).execute(&mut *tx).await?;
    }
    sqlx::query!(
        "UPDATE users SET last_login_at=now(),failed_attempts=0,updated_at=now() WHERE id=$1",
        id
    )
    .execute(&mut *tx)
    .await?;
    issue(&mut tx, id, session, true, enabling).await?;
    audit(
        &mut tx,
        Some(id),
        id,
        if enabling { "totp.enabled" } else { "auth.mfa" },
    )
    .await?;
    notify(&mut tx, id, if enabling { "totp" } else { "login" }).await?;
    tx.commit().await?;
    Ok(true)
}

/// Retire the elevated session atomically. The replacement cannot outlive its elevation.
pub async fn impersonate(
    pool: &PgPool,
    actor: i64,
    target: i64,
    session: NewSession<'_>,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let created=sqlx::query!("WITH retired AS (
 UPDATE sessions s SET revoked_at=now(),updated_at=now()
 FROM users admin, users subject
 WHERE s.id=$1 AND s.user_id=$2 AND admin.id=s.user_id AND admin.is_admin AND admin.state='active'
 AND s.mfa_verified AND s.sudo_until>now() AND s.revoked_at IS NULL AND s.expires_at>now()
 AND s.impersonator_id IS NULL AND subject.id=$3 AND subject.state='active' AND NOT subject.is_admin
 AND NOT subject.is_bot AND NOT enrollment_due(subject.id)
 RETURNING least(s.sudo_until,s.expires_at,now()+interval '10 minutes') AS deadline)
 INSERT INTO sessions(user_id,impersonator_id,token_hash,csrf_hash,ip,user_agent,mfa_verified,expires_at)
 SELECT $3,$2,$4,$5,$6::text::inet,$7,true,deadline FROM retired",
 session.previous,actor,target,session.token_hash,session.csrf_hash,session.ip,session.user_agent).execute(&mut *tx).await?;
    if created.rows_affected() != 1 {
        return Ok(false);
    }
    audit(&mut tx, Some(actor), target, "admin.impersonate").await?;
    notify(&mut tx, target, "impersonation").await?;
    tx.commit().await?;
    Ok(true)
}

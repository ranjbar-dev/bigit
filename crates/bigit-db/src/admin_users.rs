//! Instance user administration (PRD ADM-1): the admin user list and detail, edits of
//! profile fields and the access level, invitation resends, and deletion that moves a
//! user's contributions to the Ghost User (GitLab's `Users::DestroyService` and
//! `Users::MigrateRecordsToGhostUserService` are the reference).
//!
//! Safety rules enforced here, in the same transaction as the write: an administrator
//! cannot remove their own administrator access, block or delete themself; the last
//! active administrator is never demoted, blocked or deleted (the active administrator
//! rows are locked first, in id order, so concurrent changes serialise); bot accounts
//! (deploy and project token bots, `bigit-bot`, the ghost) are not edited or deleted.
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Result};

/// A row of the admin user list.
pub struct Row {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub state: String,
    pub totp_enabled: bool,
    pub two_factor_enabled: bool,
    pub is_bot: bool,
    pub avatar_path: Option<String>,
    pub created_at: String,
    pub last_sign_in_at: Option<String>,
}

/// Filters of `GET /admin/users`. `search` is a lowercased prefix of the username, name
/// or e-mail address; `username` an exact (case-insensitive) username.
pub struct Filter<'a> {
    pub search: Option<&'a str>,
    pub username: Option<&'a str>,
    pub state: Option<&'a str>,
    pub admins: bool,
    pub two_factor: Option<bool>,
    pub bots: bool,
    /// Keyset cursor: the id of the last row of the previous page.
    pub cursor: Option<i64>,
    pub descending: bool,
    pub limit: i64,
}

pub async fn list(pool: &PgPool, f: &Filter<'_>) -> Result<Vec<Row>> {
    // Two statements so each keeps its keyset condition and order in the index scan.
    if f.descending {
        sqlx::query_as!(
            Row,
            r#"SELECT u.id,u.username::text AS "username!",u.email::text AS "email!",u.name,u.is_admin,u.state,
            (u.totp_enabled_at IS NOT NULL) AS "totp_enabled!",
            (u.totp_enabled_at IS NOT NULL OR EXISTS(SELECT 1 FROM webauthn_credentials w WHERE w.user_id=u.id)) AS "two_factor_enabled!",
            u.is_bot,u.avatar_path,
            to_char(u.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
            to_char(u.last_login_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "last_sign_in_at?"
            FROM users u
            WHERE u.is_bot=$1
            AND ($2::text IS NULL
              OR (lower(u.username::text) ~>=~ $2 AND lower(u.username::text) ~<~ ($2 || chr(1114111)))
              OR (lower(u.name) ~>=~ $2 AND lower(u.name) ~<~ ($2 || chr(1114111)))
              OR (lower(u.email::text) ~>=~ $2 AND lower(u.email::text) ~<~ ($2 || chr(1114111))))
            AND ($3::text IS NULL OR u.username=$3::text::citext)
            AND ($4::text IS NULL OR u.state=$4)
            AND (NOT $5 OR u.is_admin)
            AND ($6::bool IS NULL OR (u.totp_enabled_at IS NOT NULL
                OR EXISTS(SELECT 1 FROM webauthn_credentials w WHERE w.user_id=u.id))=$6)
            AND u.id<$7
            ORDER BY u.id DESC LIMIT $8"#,
            f.bots,
            f.search,
            f.username,
            f.state,
            f.admins,
            f.two_factor,
            f.cursor.unwrap_or(i64::MAX),
            f.limit
        )
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as!(
            Row,
            r#"SELECT u.id,u.username::text AS "username!",u.email::text AS "email!",u.name,u.is_admin,u.state,
            (u.totp_enabled_at IS NOT NULL) AS "totp_enabled!",
            (u.totp_enabled_at IS NOT NULL OR EXISTS(SELECT 1 FROM webauthn_credentials w WHERE w.user_id=u.id)) AS "two_factor_enabled!",
            u.is_bot,u.avatar_path,
            to_char(u.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
            to_char(u.last_login_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "last_sign_in_at?"
            FROM users u
            WHERE u.is_bot=$1
            AND ($2::text IS NULL
              OR (lower(u.username::text) ~>=~ $2 AND lower(u.username::text) ~<~ ($2 || chr(1114111)))
              OR (lower(u.name) ~>=~ $2 AND lower(u.name) ~<~ ($2 || chr(1114111)))
              OR (lower(u.email::text) ~>=~ $2 AND lower(u.email::text) ~<~ ($2 || chr(1114111))))
            AND ($3::text IS NULL OR u.username=$3::text::citext)
            AND ($4::text IS NULL OR u.state=$4)
            AND (NOT $5 OR u.is_admin)
            AND ($6::bool IS NULL OR (u.totp_enabled_at IS NOT NULL
                OR EXISTS(SELECT 1 FROM webauthn_credentials w WHERE w.user_id=u.id))=$6)
            AND u.id>$7
            ORDER BY u.id LIMIT $8"#,
            f.bots,
            f.search,
            f.username,
            f.state,
            f.admins,
            f.two_factor,
            f.cursor.unwrap_or(0),
            f.limit
        )
        .fetch_all(pool)
        .await
    }
}

/// The admin user page: profile, state, factors and credential counts (never values).
pub struct Detail {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
    pub state: String,
    pub is_bot: bool,
    pub is_ghost: bool,
    pub avatar_path: Option<String>,
    pub created_at: String,
    pub last_sign_in_at: Option<String>,
    pub last_activity_at: Option<String>,
    pub totp_enabled: bool,
    pub passkeys: i64,
    pub ssh_keys: i64,
    pub gpg_keys: i64,
    pub personal_access_tokens: i64,
    pub invitation_expires_at: Option<String>,
}

pub async fn detail(pool: &PgPool, id: i64) -> Result<Option<Detail>> {
    sqlx::query_as!(
        Detail,
        r#"SELECT u.id,u.username::text AS "username!",u.email::text AS "email!",u.name,u.is_admin,u.state,u.is_bot,u.is_ghost,u.avatar_path,
        to_char(u.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
        to_char(u.last_login_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "last_sign_in_at?",
        (SELECT to_char(max(s.last_seen_at) AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM sessions s
            WHERE s.user_id=u.id AND s.impersonator_id IS NULL) AS "last_activity_at?",
        (u.totp_enabled_at IS NOT NULL) AS "totp_enabled!",
        (SELECT count(*) FROM webauthn_credentials w WHERE w.user_id=u.id) AS "passkeys!",
        (SELECT count(*) FROM ssh_keys k WHERE k.user_id=u.id) AS "ssh_keys!",
        (SELECT count(*) FROM gpg_keys k WHERE k.user_id=u.id) AS "gpg_keys!",
        (SELECT count(*) FROM personal_access_tokens t WHERE t.user_id=u.id AND t.revoked_at IS NULL
            AND (t.expires_at IS NULL OR t.expires_at>now())) AS "personal_access_tokens!",
        (SELECT to_char(max(i.expires_at) AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') FROM invitations i
            WHERE i.target_type='user' AND i.target_id=u.id AND i.accepted_at IS NULL AND u.state='pending') AS "invitation_expires_at?"
        FROM users u WHERE u.id=$1"#,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct Membership {
    pub source_type: String,
    pub source_id: i64,
    pub full_path: String,
    pub name: String,
    pub access_level: i16,
    pub expires_at: Option<String>,
}

/// Direct group and project memberships by path (one statement, at most `limit`).
pub async fn memberships(pool: &PgPool, id: i64, limit: i64) -> Result<Vec<Membership>> {
    sqlx::query_as!(
        Membership,
        r#"SELECT m.source_type AS "source_type!",m.source_id AS "source_id!",x.full_path AS "full_path!",x.name AS "name!",
        m.access_level AS "access_level!",
        to_char(m.expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "expires_at?"
        FROM members m
        CROSS JOIN LATERAL (
            SELECT n.full_path::text AS full_path,g.name FROM groups g JOIN namespaces n ON n.id=g.namespace_id
            WHERE m.source_type='group' AND g.id=m.source_id AND g.deleted_at IS NULL
            UNION ALL
            SELECT p.full_path::text,p.name FROM projects p
            WHERE m.source_type='project' AND p.id=m.source_id AND p.deleted_at IS NULL
        ) x
        WHERE m.user_id=$1
        ORDER BY x.full_path LIMIT $2"#,
        id,
        limit
    )
    .fetch_all(pool)
    .await
}

/// What stops a deletion: a group with no other active Owner (directly or inherited), or
/// a project in the user's personal namespace.
pub struct Blocker {
    pub kind: String,
    pub id: i64,
    pub full_path: String,
}

async fn blockers_in(db: &mut PgConnection, id: i64) -> Result<Vec<Blocker>> {
    sqlx::query_as!(
        Blocker,
        r#"SELECT 'group' AS "kind!",g.id AS "id!",n.full_path::text AS "full_path!"
        FROM members m JOIN groups g ON g.id=m.source_id AND g.deleted_at IS NULL
        JOIN namespaces n ON n.id=g.namespace_id
        WHERE m.user_id=$1 AND m.source_type='group' AND m.access_level=50
        AND (m.expires_at IS NULL OR m.expires_at>now())
        AND NOT EXISTS (
            WITH RECURSIVE anc(id,parent_id) AS (
                SELECT n.id,n.parent_id
                UNION ALL
                SELECT x.id,x.parent_id FROM anc JOIN namespaces x ON x.id=anc.parent_id
            )
            SELECT 1 FROM anc JOIN groups ag ON ag.namespace_id=anc.id AND ag.deleted_at IS NULL
            JOIN members o ON o.source_type='group' AND o.source_id=ag.id AND o.access_level=50
                AND o.user_id<>$1 AND (o.expires_at IS NULL OR o.expires_at>now())
            JOIN users ou ON ou.id=o.user_id AND ou.state='active'
        )
        UNION ALL
        SELECT 'project',p.id,p.full_path::text FROM namespaces un
        JOIN projects p ON p.namespace_id=un.id AND p.deleted_at IS NULL
        WHERE un.kind='user' AND un.owner_user_id=$1
        ORDER BY 3 LIMIT 100"#,
        id
    )
    .fetch_all(db)
    .await
}

pub async fn blockers(pool: &PgPool, id: i64) -> Result<Vec<Blocker>> {
    let mut conn = pool.acquire().await?;
    blockers_in(&mut conn, id).await
}

/// Why a change was refused (409, except `NotFound`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The user, or the acting administrator's own access, is gone.
    NotFound,
    /// An administrator removing their own administrator access, or deleting themself.
    Myself,
    /// The last active administrator.
    LastAdmin,
    /// Bot and service accounts are managed by the feature that created them.
    Bot,
    /// The username or e-mail address is taken.
    Taken,
    /// The user is the only Owner of a group or has personal projects.
    SoleOwner,
    /// The typed confirmation does not match the username.
    Confirmation,
}

struct Target {
    username: String,
    email: String,
    name: String,
    is_admin: bool,
    state: String,
    is_bot: bool,
}

/// Lock the active human administrators (id order: every writer takes them in the same
/// order, so two concurrent changes serialise instead of both seeing another admin), then
/// the target. Returns the locked administrator ids, or `None` when the actor is no longer
/// an active administrator.
async fn lock(db: &mut PgConnection, actor: i64, id: i64) -> Result<Option<(Vec<i64>, Target)>> {
    let admins = sqlx::query_scalar!(
        "SELECT id FROM users WHERE is_admin AND state='active' AND NOT is_bot ORDER BY id FOR UPDATE"
    )
    .fetch_all(&mut *db)
    .await?;
    if !admins.contains(&actor) {
        return Ok(None);
    }
    let target = sqlx::query_as!(
        Target,
        r#"SELECT username::text AS "username!",email::text AS "email!",name,is_admin,state,is_bot
        FROM users WHERE id=$1 FOR UPDATE"#,
        id
    )
    .fetch_optional(&mut *db)
    .await?;
    Ok(target.map(|t| (admins, t)))
}

/// Whether removing `id` from the active administrators would leave none.
fn last_admin(admins: &[i64], id: i64) -> bool {
    admins.contains(&id) && admins.iter().all(|a| *a == id)
}

async fn audit(
    db: &mut PgConnection,
    actor: i64,
    action: &str,
    id: i64,
    details: Value,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details) VALUES($1,$2,'user',$3,$4)",
        actor,
        action,
        id,
        details
    )
    .execute(db)
    .await?;
    Ok(())
}

async fn notify(db: &mut PgConnection, id: i64, event: &str) -> Result<()> {
    crate::identity::notify(db, id, event).await
}

/// `PATCH /admin/users/:id`. Absent fields are kept.
pub struct Changes<'a> {
    pub name: Option<&'a str>,
    pub username: Option<&'a str>,
    pub email: Option<&'a str>,
    pub is_admin: Option<bool>,
}

/// Apply an administrator's edit. `seal(job, address)` encrypts the previous e-mail
/// address for its notification job. Returns the names of the changed fields.
pub async fn update<F>(
    pool: &PgPool,
    actor: i64,
    id: i64,
    changes: &Changes<'_>,
    seal: F,
) -> Result<std::result::Result<Vec<&'static str>, Refusal>>
where
    F: FnOnce(i64, &str) -> Option<String>,
{
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let Some((admins, t)) = lock(&mut tx, actor, id).await? else {
        return Ok(Err(Refusal::NotFound));
    };
    if t.is_bot {
        return Ok(Err(Refusal::Bot));
    }
    let name = changes.name.filter(|v| *v != t.name);
    let username = changes.username.filter(|v| *v != t.username);
    let email = changes.email.filter(|v| !v.eq_ignore_ascii_case(&t.email));
    let admin = changes.is_admin.filter(|v| *v != t.is_admin);
    if admin == Some(false) {
        if id == actor {
            return Ok(Err(Refusal::Myself));
        }
        if t.state == "active" && last_admin(&admins, id) {
            return Ok(Err(Refusal::LastAdmin));
        }
    }
    let mut fields = Vec::new();
    if let Some(name) = name {
        sqlx::query!(
            "UPDATE users SET name=$2,updated_at=now() WHERE id=$1",
            id,
            name
        )
        .execute(&mut *tx)
        .await?;
        fields.push("name");
    }
    if let Some(username) = username {
        // Renaming a personal namespace with projects would need redirects for every
        // project, so it is refused rather than half-renamed.
        let personal = sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT 1 FROM namespaces n JOIN projects p ON p.namespace_id=n.id
            WHERE n.kind='user' AND n.owner_user_id=$1) AS "x!""#,
            id
        )
        .fetch_one(&mut *tx)
        .await?;
        if personal {
            return Ok(Err(Refusal::SoleOwner));
        }
        let renamed = sqlx::query!(
            "UPDATE users SET username=$2::text::citext,updated_at=now() WHERE id=$1",
            id,
            username
        )
        .execute(&mut *tx)
        .await;
        let namespace = match renamed {
            Ok(_) => {
                sqlx::query!(
                    "UPDATE namespaces SET path=lower($2::text)::citext,full_path=lower($2::text)::citext,updated_at=now()
                    WHERE kind='user' AND owner_user_id=$1",
                    id,
                    username
                )
                .execute(&mut *tx)
                .await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = namespace {
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation())
            {
                return Ok(Err(Refusal::Taken));
            }
            return Err(e);
        }
        fields.push("username");
    }
    if let Some(email) = email {
        let taken = sqlx::query_scalar!(
            r#"SELECT (EXISTS(SELECT 1 FROM users WHERE email=$1::text::citext AND id<>$2)
            OR EXISTS(SELECT 1 FROM user_emails WHERE email=$1::text::citext AND user_id<>$2)) AS "taken!""#,
            email,
            id
        )
        .fetch_one(&mut *tx)
        .await?;
        if taken {
            return Ok(Err(Refusal::Taken));
        }
        // As with GitLab's skip-confirmation: an address an administrator sets is
        // confirmed. Links sent to the previous address (password resets, pending
        // address changes, invitations) stop working and every session ends.
        sqlx::query!(
            "UPDATE users SET email=$2::text::citext,email_verified_at=CASE WHEN state='pending' THEN email_verified_at ELSE now() END,
            updated_at=now() WHERE id=$1",
            id,
            email
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!("DELETE FROM email_changes WHERE user_id=$1", id)
            .execute(&mut *tx)
            .await?;
        sqlx::query!(
            "UPDATE password_resets SET used_at=now(),updated_at=now() WHERE user_id=$1 AND used_at IS NULL",
            id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "UPDATE invitations SET expires_at=now(),updated_at=now()
            WHERE target_type='user' AND target_id=$1 AND accepted_at IS NULL AND expires_at>now()",
            id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "UPDATE sessions SET revoked_at=now(),updated_at=now() WHERE user_id=$1 AND revoked_at IS NULL",
            id
        )
        .execute(&mut *tx)
        .await?;
        if t.state != "pending" {
            // A pending account's addresses are recorded when it accepts its invitation.
            // As for a confirmed change, the previous primary stays a verified secondary.
            sqlx::query!(
                "INSERT INTO user_emails(user_id,email,verified_at) VALUES($1,$2::text::citext,now()),($1,$3::text::citext,now())
                ON CONFLICT(email) DO UPDATE SET verified_at=coalesce(user_emails.verified_at,now()),updated_at=now()
                WHERE user_emails.user_id=$1",
                id,
                email,
                &t.email
            )
            .execute(&mut *tx)
            .await?;
        }
        if t.state == "active" {
            let job = sqlx::query_scalar!(
                "INSERT INTO jobs(kind,payload) VALUES('send_email','{}') RETURNING id"
            )
            .fetch_one(&mut *tx)
            .await?;
            let sealed = seal(job, &t.email).ok_or_else(|| {
                sqlx::Error::Protocol("previous address could not be sealed".into())
            })?;
            let data = json!({"event":"email_changed","user_id":id,"recipient":sealed});
            sqlx::query!("UPDATE jobs SET payload=$2 WHERE id=$1", job, data)
                .execute(&mut *tx)
                .await?;
            notify(&mut tx, id, "email_set_by_admin").await?;
        }
        fields.push("email");
    }
    if !fields.is_empty() {
        audit(
            &mut tx,
            actor,
            "user.updated",
            id,
            json!({ "fields": fields }),
        )
        .await?;
    }
    if let Some(admin) = admin {
        sqlx::query!(
            "UPDATE users SET is_admin=$2,updated_at=now() WHERE id=$1",
            id,
            admin
        )
        .execute(&mut *tx)
        .await?;
        if admin {
            // Impersonation never targets administrators: end any read-only session.
            sqlx::query!(
                "UPDATE sessions SET revoked_at=now(),updated_at=now()
                WHERE user_id=$1 AND impersonator_id IS NOT NULL AND revoked_at IS NULL",
                id
            )
            .execute(&mut *tx)
            .await?;
        } else {
            // Demotion ends the sudo window and every impersonation the user started.
            sqlx::query!(
                "UPDATE sessions SET sudo_until=NULL,updated_at=now() WHERE user_id=$1 AND sudo_until IS NOT NULL",
                id
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!(
                "UPDATE sessions SET revoked_at=now(),updated_at=now() WHERE impersonator_id=$1 AND revoked_at IS NULL",
                id
            )
            .execute(&mut *tx)
            .await?;
        }
        let action = if admin {
            "user.admin_granted"
        } else {
            "user.admin_revoked"
        };
        audit(&mut tx, actor, action, id, json!({})).await?;
        if t.state == "active" {
            notify(
                &mut tx,
                id,
                if admin {
                    "admin_granted"
                } else {
                    "admin_revoked"
                },
            )
            .await?;
        }
        fields.push("is_admin");
    }
    tx.commit().await?;
    Ok(Ok(fields))
}

/// Block an account (refusing the last active administrator); see `admin::change`.
pub(crate) async fn guard_block(
    db: &mut PgConnection,
    actor: i64,
    id: i64,
) -> Result<Option<Refusal>> {
    let Some((admins, t)) = lock(db, actor, id).await? else {
        return Ok(Some(Refusal::NotFound));
    };
    if t.is_bot {
        return Ok(Some(Refusal::NotFound));
    }
    if t.is_admin && t.state == "active" && last_admin(&admins, id) {
        return Ok(Some(Refusal::LastAdmin));
    }
    Ok(None)
}

/// Queue a new invitation for a pending account and expire the earlier ones.
pub async fn resend_invite(
    pool: &PgPool,
    actor: i64,
    id: i64,
    token_hash: &[u8],
    nonce: &str,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let Some(email) = sqlx::query_scalar!(
        r#"SELECT email::text AS "email!" FROM users WHERE id=$1 AND state='pending' AND NOT is_bot FOR UPDATE"#,
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(false);
    };
    sqlx::query!(
        "UPDATE invitations SET expires_at=now(),updated_at=now()
        WHERE target_type='user' AND target_id=$1 AND accepted_at IS NULL AND expires_at>now()",
        id
    )
    .execute(&mut *tx)
    .await?;
    let invite = sqlx::query_scalar!(
        "INSERT INTO invitations(email,invited_by,target_type,target_id,token_hash,expires_at)
        VALUES($1::text,$2,'user',$3,$4,now()+interval '24 hours') RETURNING id",
        email,
        actor,
        id,
        token_hash
    )
    .fetch_one(&mut *tx)
    .await?;
    let data = json!({"invite_id":invite,"nonce":nonce,"event":"invitation"});
    sqlx::query!(
        "INSERT INTO jobs(kind,payload) VALUES('send_email',$1)",
        data
    )
    .execute(&mut *tx)
    .await?;
    audit(&mut tx, actor, "user.invitation_resent", id, json!({})).await?;
    tx.commit().await?;
    Ok(true)
}

/// Delete an account, GitLab style: contributions stay and are attributed to the Ghost
/// User; credentials, sessions, memberships, settings and to-dos go; the username and
/// e-mail addresses become free. One transaction (every touched column is indexed).
pub async fn delete(
    pool: &PgPool,
    actor: i64,
    id: i64,
    confirm: &str,
) -> Result<std::result::Result<(), Refusal>> {
    if id == actor {
        return Ok(Err(Refusal::Myself));
    }
    let mut tx = pool.begin().await?;
    // Audit chain before the user's row (DECISIONS.md, audit lock order).
    crate::audit_chain::lock(&mut tx).await?;
    let Some((admins, t)) = lock(&mut tx, actor, id).await? else {
        return Ok(Err(Refusal::NotFound));
    };
    if t.is_bot {
        return Ok(Err(Refusal::Bot));
    }
    if confirm != t.username {
        return Ok(Err(Refusal::Confirmation));
    }
    if t.state == "active" && last_admin(&admins, id) {
        return Ok(Err(Refusal::LastAdmin));
    }
    if !blockers_in(&mut tx, id).await?.is_empty() {
        return Ok(Err(Refusal::SoleOwner));
    }
    let ghost = sqlx::query_scalar!("SELECT id FROM users WHERE is_ghost")
        .fetch_one(&mut *tx)
        .await?;
    // Contributions move to the ghost.
    sqlx::query!(
        "UPDATE issues SET author_id=$2 WHERE author_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE issues SET closed_by_id=$2 WHERE closed_by_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE merge_requests SET author_id=$2 WHERE author_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE merge_requests SET closed_by_id=$2 WHERE closed_by_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE merge_requests SET merge_user_id=$2 WHERE merge_user_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE notes SET author_id=$2 WHERE author_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE discussions SET resolved_by_id=$2 WHERE resolved_by_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE snippets SET author_id=$2 WHERE author_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE releases SET author_id=$2 WHERE author_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("UPDATE events SET actor_id=$2 WHERE actor_id=$1", id, ghost)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "UPDATE todos SET author_id=$2 WHERE author_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE uploads SET uploader_id=$2 WHERE uploader_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    // Award emoji: one per user, target and emoji, so the ghost keeps a single one.
    sqlx::query!(
        "DELETE FROM reactions r WHERE r.user_id=$1 AND EXISTS(SELECT 1 FROM reactions g
        WHERE g.user_id=$2 AND g.target_type=r.target_type AND g.target_id=r.target_id AND g.emoji=r.emoji)",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE reactions SET user_id=$2 WHERE user_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    // CI history keeps its rows; nothing runs as the ghost (it is blocked and a member of
    // nothing), so mirrors, imports and AI tasks it now owns fail their access checks.
    sqlx::query!(
        "UPDATE ci_pipelines SET user_id=$2 WHERE user_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("UPDATE ci_jobs SET user_id=$2 WHERE user_id=$1", id, ghost)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "UPDATE commit_statuses SET user_id=$2 WHERE user_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE repository_tokens SET user_id=$2,revoked_at=coalesce(revoked_at,now()),updated_at=now() WHERE user_id=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE mirrors SET created_by=$2 WHERE created_by=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE imports SET created_by=$2 WHERE created_by=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE ai_tasks SET requested_by=$2 WHERE requested_by=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE ai_chats SET created_by=$2 WHERE created_by=$1",
        id,
        ghost
    )
    .execute(&mut *tx)
    .await?;
    // Things that would act as the user stop.
    sqlx::query!("DELETE FROM ci_pipeline_requests WHERE user_id=$1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM ci_trigger_tokens WHERE owner_id=$1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "UPDATE ci_pipeline_schedules SET owner_id=NULL,active=false,deactivated_reason='The owner was deleted',updated_at=now()
        WHERE owner_id=$1",
        id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("DELETE FROM lfs_locks WHERE user_id=$1", id)
        .execute(&mut *tx)
        .await?;
    // Cached signature verifications name the user's keys, which go.
    sqlx::query!("DELETE FROM commit_signatures WHERE user_id=$1", id)
        .execute(&mut *tx)
        .await?;
    // Creator columns without contribution meaning are cleared.
    sqlx::query!(
        "UPDATE ci_runners SET created_by=NULL WHERE created_by=$1",
        id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE ci_runner_registration_tokens SET created_by=NULL WHERE created_by=$1",
        id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE webhooks SET created_by=NULL WHERE created_by=$1",
        id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE instance_settings SET updated_by=NULL WHERE updated_by=$1",
        id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE invitations SET invited_by=NULL WHERE invited_by=$1",
        id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE invitations SET expires_at=least(expires_at,now()),updated_at=now()
        WHERE target_type='user' AND target_id=$1 AND accepted_at IS NULL",
        id
    )
    .execute(&mut *tx)
    .await?;
    // Impersonations the user started end; the rows lose the link to the deleted account.
    sqlx::query!(
        "UPDATE sessions SET revoked_at=coalesce(revoked_at,now()),impersonator_id=NULL,updated_at=now() WHERE impersonator_id=$1",
        id
    )
    .execute(&mut *tx)
    .await?;
    // Credentials and access.
    sqlx::query!("DELETE FROM ssh_keys WHERE user_id=$1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM gpg_keys WHERE user_id=$1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM members WHERE user_id=$1", id)
        .execute(&mut *tx)
        .await?;
    // Live personal projects refuse the deletion (`blockers`). Deleted ones wait for their
    // removal in the ghost's namespace, under a name nobody else has.
    sqlx::query!(
        "UPDATE projects p SET namespace_id=g.id,path=left(p.path::text,40)||'-'||p.id,
            full_path=g.full_path::text||'/'||left(p.path::text,40)||'-'||p.id,updated_at=now()
        FROM namespaces own,namespaces g JOIN users u ON u.id=g.owner_user_id AND u.is_ghost
        WHERE own.kind='user' AND own.owner_user_id=$1 AND g.kind='user'
          AND p.namespace_id=own.id AND p.deleted_at IS NOT NULL",
        id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM namespaces WHERE kind='user' AND owner_user_id=$1",
        id
    )
    .execute(&mut *tx)
    .await?;
    // The search index drops the user document when its row is gone.
    sqlx::query!("SELECT search_enqueue('user',$1)", id)
        .execute(&mut *tx)
        .await?;
    // Sessions, tokens, factors, e-mail addresses, avatar, notification settings,
    // subscriptions, to-dos, assignments, reviews and approvals cascade; package and
    // registry creator columns become NULL.
    sqlx::query!("DELETE FROM users WHERE id=$1", id)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut tx,
        actor,
        "user.deleted",
        id,
        json!({"username": t.username}),
    )
    .await?;
    tx.commit().await?;
    Ok(Ok(()))
}

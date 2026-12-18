//! Telegram notifications: the instance's bot, connected accounts, one-time connection
//! links, and the recipients and facts of each message. Triggers queue `telegram_event`
//! jobs; payloads hold ids only, and access, account state and preferences are checked
//! again when a message is sent.
use crate::notifications::Fanout;
use serde_json::{Value, json};
use sqlx::{PgPool, Result};

/// The worker's job kinds.
pub const KINDS: [&str; 2] = ["telegram_event", "telegram_send"];

// ---------------------------------------------------------------------------------------
// The bot.

pub struct Bot {
    /// Sealed with the associated data `telegram_bot:token_enc:1`.
    pub token_enc: Vec<u8>,
    pub bot_id: i64,
    pub username: String,
    pub last_update_id: i64,
}

pub async fn bot(pool: &PgPool) -> Result<Option<Bot>> {
    sqlx::query_as!(
        Bot,
        "SELECT token_enc,bot_id,username,last_update_id FROM telegram_bot WHERE id=1"
    )
    .fetch_optional(pool)
    .await
}

/// Accounts connected to the current bot.
pub async fn connected(pool: &PgPool) -> Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM telegram_accounts a
        JOIN telegram_bot b ON b.bot_id=a.bot_id WHERE a.unreachable_at IS NULL"#
    )
    .fetch_one(pool)
    .await
}

/// Store the bot (audited, without its token). Another bot starts reading its own updates
/// from the beginning; chats connected to the previous one have to connect again.
/// The audit event has no actor when the server's command line set it.
pub async fn set_bot(
    pool: &PgPool,
    actor: Option<i64>,
    token_enc: &[u8],
    bot_id: i64,
    username: &str,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO telegram_bot AS b(id,token_enc,bot_id,username) VALUES(1,$1,$2,$3)
        ON CONFLICT(id) DO UPDATE SET token_enc=$1,bot_id=$2,username=$3,updated_at=now(),
            last_update_id=CASE WHEN b.bot_id=$2 THEN b.last_update_id ELSE 0 END",
        token_enc,
        bot_id,
        username
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,details)
        VALUES($1,'admin.telegram_bot.set','instance',jsonb_build_object('username',$2::text))",
        actor,
        username
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

pub async fn remove_bot(pool: &PgPool, actor: i64) -> Result<()> {
    let mut tx = pool.begin().await?;
    let removed = sqlx::query_scalar!("DELETE FROM telegram_bot RETURNING username")
        .fetch_optional(&mut *tx)
        .await?;
    if let Some(username) = removed {
        sqlx::query!("DELETE FROM telegram_links")
            .execute(&mut *tx)
            .await?;
        sqlx::query!(
            "INSERT INTO audit_events(actor_id,action,entity_type,details)
            VALUES($1,'admin.telegram_bot.remove','instance',jsonb_build_object('username',$2::text))",
            actor,
            username
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Remember the last processed update, unless the bot was replaced meanwhile.
pub async fn processed(pool: &PgPool, bot_id: i64, last: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE telegram_bot SET last_update_id=greatest(last_update_id,$2) WHERE bot_id=$1",
        bot_id,
        last
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Accounts.

pub struct Account {
    pub telegram_username: Option<String>,
    pub telegram_name: String,
    pub events: Vec<String>,
    pub scope: String,
    pub connected_at: String,
    /// False when the user blocked the bot or the instance's bot was replaced.
    pub reachable: bool,
}

pub async fn account(pool: &PgPool, user: i64) -> Result<Option<Account>> {
    sqlx::query_as!(
        Account,
        r#"SELECT a.telegram_username,a.telegram_name,a.events,a.scope,
            to_char(a.connected_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "connected_at!",
            (a.unreachable_at IS NULL AND EXISTS(
                SELECT 1 FROM telegram_bot b WHERE b.bot_id=a.bot_id)) AS "reachable!"
        FROM telegram_accounts a WHERE a.user_id=$1"#,
        user
    )
    .fetch_optional(pool)
    .await
}

/// False when the user has no connected account.
pub async fn set_preferences(
    pool: &PgPool,
    user: i64,
    events: &[String],
    scope: &str,
) -> Result<bool> {
    let done = sqlx::query!(
        "UPDATE telegram_accounts SET events=$2,scope=$3,updated_at=now() WHERE user_id=$1",
        user,
        events,
        scope
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Replace the user's pending link; returns when it expires.
pub async fn create_link(pool: &PgPool, user: i64, hash: &[u8], minutes: i32) -> Result<String> {
    sqlx::query_scalar!(
        r#"INSERT INTO telegram_links(user_id,token_hash,expires_at)
        VALUES($1,$2,now()+make_interval(mins=>$3))
        ON CONFLICT(user_id) DO UPDATE SET token_hash=excluded.token_hash,
            expires_at=excluded.expires_at,created_at=now()
        RETURNING to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "s!""#,
        user,
        hash,
        minutes
    )
    .fetch_one(pool)
    .await
}

pub async fn disconnect(pool: &PgPool, user: i64) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!("DELETE FROM telegram_links WHERE user_id=$1", user)
        .execute(&mut *tx)
        .await?;
    let gone = sqlx::query!("DELETE FROM telegram_accounts WHERE user_id=$1", user)
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() > 0 {
        sqlx::query!(
            "INSERT INTO audit_events(actor_id,action,entity_type,entity_id)
            VALUES($1,'user.telegram.disconnect','user',$1)",
            user
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// The chat that opened a connection link.
pub struct Chat<'a> {
    pub bot_id: i64,
    pub chat_id: i64,
    pub username: Option<&'a str>,
    pub name: &'a str,
}

/// Redeem a one-time link: connect its user to the chat and return the BiGit username.
/// The chat leaves any account it was connected to before. A reconnecting user keeps their
/// choices; a new one starts with `defaults`. A security email goes out.
pub async fn connect(
    pool: &PgPool,
    hash: &[u8],
    chat: &Chat<'_>,
    defaults: &[String],
) -> Result<Option<String>> {
    let mut tx = pool.begin().await?;
    let Some(user) = sqlx::query!(
        r#"DELETE FROM telegram_links l USING users u
        WHERE l.token_hash=$1 AND l.expires_at>now() AND u.id=l.user_id
          AND u.state='active' AND NOT u.is_bot
        RETURNING u.id,u.username::text AS "username!""#,
        hash
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    sqlx::query!(
        "DELETE FROM telegram_accounts WHERE bot_id=$1 AND chat_id=$2 AND user_id<>$3",
        chat.bot_id,
        chat.chat_id,
        user.id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO telegram_accounts(user_id,bot_id,chat_id,telegram_username,telegram_name,events)
        VALUES($1,$2,$3,$4,$5,$6)
        ON CONFLICT(user_id) DO UPDATE SET bot_id=$2,chat_id=$3,telegram_username=$4,telegram_name=$5,
            unreachable_at=NULL,connected_at=now(),updated_at=now()",
        user.id,
        chat.bot_id,
        chat.chat_id,
        chat.username,
        chat.name,
        defaults
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO jobs(kind,payload) VALUES('send_email',
            jsonb_build_object('event','telegram_connected','user_id',$1::bigint))",
        user.id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id)
        VALUES($1,'user.telegram.connect','user',$1)",
        user.id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(user.username))
}

/// `/stop` in the chat: disconnect whoever it belongs to. False when nobody does.
pub async fn disconnect_chat(pool: &PgPool, bot_id: i64, chat_id: i64) -> Result<bool> {
    let user = sqlx::query_scalar!(
        "SELECT user_id FROM telegram_accounts WHERE bot_id=$1 AND chat_id=$2",
        bot_id,
        chat_id
    )
    .fetch_optional(pool)
    .await?;
    match user {
        Some(user) => disconnect(pool, user).await.map(|()| true),
        None => Ok(false),
    }
}

/// Telegram refused the chat: send nothing more until the user connects again.
pub async fn unreachable(pool: &PgPool, user: i64, chat_id: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE telegram_accounts SET unreachable_at=now(),updated_at=now()
        WHERE user_id=$1 AND chat_id=$2 AND unreachable_at IS NULL",
        user,
        chat_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Queueing messages. Every message is one `telegram_send` job with a de-duplication key
// made of its source job and recipient, so a retried fan-out never sends twice.

/// Queue a push, pipeline or job event for everyone who wants it: the user who caused it,
/// and with scope `projects` the members of the project, unless their notification level
/// for it is `disabled`. All must be able to read the repository or its pipelines.
pub async fn fan_out(pool: &PgPool, source_job: i64, payload: &Value) -> Result<u64> {
    let (Some(project), Some(event), Some(kind)) = (
        payload["project_id"].as_i64(),
        payload["event"].as_str(),
        payload["type"].as_str(),
    ) else {
        return Ok(0);
    };
    let done = sqlx::query!(
        "INSERT INTO jobs(kind,payload,dedup_key)
        SELECT 'telegram_send',$2::jsonb||jsonb_build_object('user_id',a.user_id),
            'telegram:'||$1::bigint||':'||a.user_id
        FROM telegram_accounts a
        JOIN telegram_bot b ON b.bot_id=a.bot_id
        JOIN users u ON u.id=a.user_id AND u.state='active'
        JOIN projects p ON p.id=$3 AND p.deleted_at IS NULL
        CROSS JOIN LATERAL (SELECT effective_level(u.id,p.namespace_id,p.id) AS level) l
        WHERE a.events @> ARRAY[$4::text] AND a.unreachable_at IS NULL
          AND (l.level>=20 OR p.visibility='internal')
          AND ($6::text='push' OR p.ci_enabled)
          AND (a.user_id=$5::bigint OR (a.scope='projects' AND l.level>0
               AND notification_level(u.id,p.id)<>'disabled'))
        ON CONFLICT (dedup_key) WHERE dedup_key IS NOT NULL DO NOTHING",
        source_job,
        payload,
        project,
        event,
        payload["actor_id"].as_i64(),
        kind
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Who hears about an issue or merge request change, why, and the two events either of
/// which covers it (`bigit_core::telegram::noteable_events`).
pub struct Wanted<'a> {
    pub user_id: i64,
    pub reason: &'a str,
    pub event: &'a str,
    pub also: &'a str,
}

/// Queue an issue or merge request notification for the recipients of its email who also
/// connected Telegram and want the event.
pub async fn fan_out_noteable(
    pool: &PgPool,
    source_job: i64,
    f: &Fanout,
    recipients: &[Wanted<'_>],
) -> Result<u64> {
    let users: Vec<i64> = recipients.iter().map(|r| r.user_id).collect();
    let column = |pick: fn(&Wanted<'_>) -> String| recipients.iter().map(pick).collect::<Vec<_>>();
    let reasons = column(|r| r.reason.to_owned());
    let events = column(|r| r.event.to_owned());
    let also = column(|r| r.also.to_owned());
    let base = json!({
        "type": "noteable",
        "action": f.action,
        "actor_id": f.actor,
        "project_id": f.project_id,
        "target_type": f.target_type,
        "target_id": f.target_id,
        "note_id": f.note_id,
    });
    let done = sqlx::query!(
        "INSERT INTO jobs(kind,payload,dedup_key)
        SELECT 'telegram_send',$1::jsonb||jsonb_build_object('user_id',r.u,'event',r.event,
                'also',r.also,'reason',r.reason),
            'telegram:'||$2::bigint||':'||r.u
        FROM unnest($3::bigint[],$4::text[],$5::text[],$6::text[]) AS r(u,reason,event,also)
        JOIN telegram_accounts a ON a.user_id=r.u AND a.unreachable_at IS NULL
            AND a.events && ARRAY[r.event,r.also]
        JOIN telegram_bot b ON b.bot_id=a.bot_id
        JOIN users usr ON usr.id=r.u AND usr.state='active'
        WHERE noteable_visible(r.u,$7,$8)
        ON CONFLICT (dedup_key) WHERE dedup_key IS NOT NULL DO NOTHING",
        base,
        source_job,
        &users,
        &reasons,
        &events,
        &also,
        f.target_type,
        f.target_id
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Queue the Telegram copy of a security email.
pub async fn alert(pool: &PgPool, source_job: i64, user: i64, alert: &str) -> Result<()> {
    sqlx::query!(
        "INSERT INTO jobs(kind,payload,dedup_key)
        SELECT 'telegram_send',jsonb_build_object('type','alert','event','security',
                'alert',$3::text,'user_id',a.user_id),
            'telegram:'||$1::bigint||':'||a.user_id
        FROM telegram_accounts a
        WHERE a.user_id=$2 AND a.events @> ARRAY['security'] AND a.unreachable_at IS NULL
        ON CONFLICT (dedup_key) WHERE dedup_key IS NOT NULL DO NOTHING",
        source_job,
        user,
        alert
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Queue a test message to the user's own chat.
pub async fn test(pool: &PgPool, user: i64) -> Result<()> {
    crate::enqueue(
        pool,
        "telegram_send",
        json!({"type": "test", "user_id": user}),
    )
    .await
    .map(drop)
}

// ---------------------------------------------------------------------------------------
// Sending.

pub struct Destination {
    pub chat_id: i64,
    pub token_enc: Vec<u8>,
}

/// Where to send a message, if the user is active, still connected, and still wants one of
/// `events` (always for an empty list).
pub async fn destination(
    pool: &PgPool,
    user: i64,
    events: &[String],
) -> Result<Option<Destination>> {
    sqlx::query_as!(
        Destination,
        "SELECT a.chat_id,b.token_enc FROM telegram_accounts a
        JOIN telegram_bot b ON b.bot_id=a.bot_id
        JOIN users u ON u.id=a.user_id AND u.state='active'
        WHERE a.user_id=$1 AND a.unreachable_at IS NULL
          AND (cardinality($2::text[])=0 OR a.events && $2::text[])",
        user,
        events
    )
    .fetch_optional(pool)
    .await
}

pub struct Pipeline {
    pub project_path: String,
    pub iid: i64,
    pub ref_name: String,
    pub commit_title: String,
    pub actor: Option<String>,
    pub duration_s: Option<i32>,
}

/// A pipeline the viewer can see.
pub async fn pipeline(pool: &PgPool, viewer: i64, id: i64) -> Result<Option<Pipeline>> {
    sqlx::query_as!(
        Pipeline,
        r#"SELECT p.full_path::text AS "project_path!",c.iid,c.ref AS ref_name,
            split_part(coalesce(c.info->'commit'->>'message',''),E'\n',1) AS "commit_title!",
            (SELECT u.name FROM users u WHERE u.id=c.user_id) AS actor,c.duration_s
        FROM ci_pipelines c JOIN projects p ON p.id=c.project_id
        WHERE c.id=$2 AND ci_target_visible($1,'pipeline',c.id)"#,
        viewer,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct CiJob {
    pub project_path: String,
    pub name: String,
    pub stage: String,
    pub pipeline_iid: i64,
    pub ref_name: String,
    pub allow_failure: bool,
    pub duration_s: Option<i32>,
}

/// A job the viewer can see.
pub async fn ci_job(pool: &PgPool, viewer: i64, id: i64) -> Result<Option<CiJob>> {
    sqlx::query_as!(
        CiJob,
        r#"SELECT p.full_path::text AS "project_path!",j.name,s.name AS stage,
            c.iid AS pipeline_iid,c.ref AS ref_name,j.allow_failure,
            extract(epoch FROM j.finished_at-j.started_at)::int AS duration_s
        FROM ci_jobs j JOIN ci_pipelines c ON c.id=j.pipeline_id
        JOIN ci_stages s ON s.id=j.stage_id JOIN projects p ON p.id=j.project_id
        WHERE j.id=$2 AND ci_target_visible($1,'job',j.id)"#,
        viewer,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct Push {
    pub project_path: String,
    pub actor: Option<String>,
    /// `[{old_sha, new_sha, ref_name}]`
    pub updates: Value,
}

/// A push to a repository the viewer can read.
pub async fn push(pool: &PgPool, viewer: i64, id: i64) -> Result<Option<Push>> {
    sqlx::query_as!(
        Push,
        r#"SELECT p.full_path::text AS "project_path!",
            (SELECT u.name FROM users u WHERE u.id=e.actor_id) AS actor,
            coalesce(e.data->'updates','[]'::jsonb) AS "updates!"
        FROM events e JOIN projects p ON p.id=e.project_id AND p.deleted_at IS NULL
        WHERE e.id=$2 AND e.action='push'
          AND (p.visibility='internal' OR effective_level($1,p.namespace_id,p.id)>=20)"#,
        viewer,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Whether an issue is confidential (a missing one counts as confidential).
pub async fn confidential(pool: &PgPool, issue: i64) -> Result<bool> {
    Ok(
        sqlx::query_scalar!("SELECT confidential FROM issues WHERE id=$1", issue)
            .fetch_optional(pool)
            .await?
            .unwrap_or(true),
    )
}

/// Delete finished Telegram jobs older than `days`, and expired links.
pub async fn prune(pool: &PgPool, days: i32) -> Result<u64> {
    sqlx::query!("DELETE FROM telegram_links WHERE expires_at<now()")
        .execute(pool)
        .await?;
    Ok(sqlx::query!(
        "DELETE FROM jobs WHERE kind IN ('telegram_event','telegram_send')
        AND state IN ('completed','dead') AND updated_at<now()-make_interval(days=>$1)",
        days
    )
    .execute(pool)
    .await?
    .rows_affected())
}

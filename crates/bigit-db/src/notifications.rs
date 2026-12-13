//! Notification outbox and delivery data, issue and merge request subscriptions, and
//! notification-setting overrides.
//!
//! A change enqueues one `notify` job in its own transaction (outbox: nothing is sent if
//! it rolls back). The worker turns it into one `send_email` job per recipient with a
//! de-duplication key, so retrying the fan-out never queues a recipient twice. Payloads
//! hold ids only; addresses and text are read when the email is sent, after access,
//! account state and preferences are checked again.
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Result};

/// One notification-worthy change. Arrays name users the event is directly about.
#[derive(Clone, Copy, Debug)]
pub struct Notice<'a> {
    pub action: &'a str,
    pub actor: i64,
    pub project_id: i64,
    /// `issue` or `mr`.
    pub target_type: &'a str,
    pub target_id: i64,
    pub note_id: Option<i64>,
    /// Usernames newly mentioned by the text of this change.
    pub mentioned: &'a [String],
    /// Current assignees, for new targets and reassignment.
    pub assigned: &'a [i64],
    /// Current reviewers, for new merge requests and reviewer changes.
    pub reviewers: &'a [i64],
    /// Assignees or reviewers before the change.
    pub previous: &'a [i64],
}

/// Queue the fan-out for `n` inside the caller's transaction.
pub async fn enqueue(db: &mut PgConnection, n: &Notice<'_>) -> Result<()> {
    sqlx::query!(
        r#"INSERT INTO jobs(kind,payload)
        SELECT 'notify',jsonb_build_object('action',$1::text,'actor_id',$2::bigint,
            'project_id',$3::bigint,'target_type',$4::text,'target_id',$5::bigint,'note_id',$6::bigint,
            'mentioned',coalesce((SELECT jsonb_agg(u.id ORDER BY u.id) FROM users u
                WHERE u.username=ANY($7::text[]::citext[])),'[]'::jsonb),
            'assigned',to_jsonb($8::bigint[]),'reviewers',to_jsonb($9::bigint[]),
            'previous',to_jsonb($10::bigint[]))"#,
        n.action,
        n.actor,
        n.project_id,
        n.target_type,
        n.target_id,
        n.note_id,
        n.mentioned,
        n.assigned,
        n.reviewers,
        n.previous
    )
    .execute(db)
    .await?;
    Ok(())
}

/// A queued fan-out, read back from its job payload.
#[derive(Clone, Debug)]
pub struct Fanout {
    pub action: String,
    pub actor: i64,
    pub project_id: i64,
    pub target_type: String,
    pub target_id: i64,
    pub note_id: Option<i64>,
    pub mentioned: Vec<i64>,
    pub assigned: Vec<i64>,
    pub reviewers: Vec<i64>,
    pub previous: Vec<i64>,
}

fn ids(value: &Value) -> Option<Vec<i64>> {
    match value {
        Value::Null => Some(Vec::new()),
        Value::Array(items) => items.iter().map(Value::as_i64).collect(),
        _ => None,
    }
}

impl Fanout {
    pub fn from_payload(data: &Value) -> Option<Self> {
        let target_type = data["target_type"].as_str()?;
        if !matches!(target_type, "issue" | "mr") {
            return None;
        }
        Some(Self {
            action: data["action"].as_str()?.to_owned(),
            actor: data["actor_id"].as_i64()?,
            project_id: data["project_id"].as_i64()?,
            target_type: target_type.to_owned(),
            target_id: data["target_id"].as_i64()?,
            note_id: data["note_id"].as_i64(),
            mentioned: ids(&data["mentioned"])?,
            assigned: ids(&data["assigned"])?,
            reviewers: ids(&data["reviewers"])?,
            previous: ids(&data["previous"])?,
        })
    }
}

/// A user who may need to hear about a change, with how they relate to it.
pub struct Candidate {
    pub user_id: i64,
    pub participant: bool,
    pub watcher: bool,
    pub subscribed: Option<bool>,
    /// The effective level (project → nearest group → account → participating).
    pub level: String,
}

/// Everyone who could be notified: participants, watchers (project members and explicit
/// project watchers, as in GitLab), explicit subscribers and the users named by the event.
/// The actor is never a candidate. One statement; levels resolve per candidate by index.
pub async fn candidates(
    pool: &PgPool,
    f: &Fanout,
    participants: bool,
    watchers: bool,
) -> Result<Vec<Candidate>> {
    let mut direct: Vec<i64> = f.mentioned.clone();
    direct.extend(&f.assigned);
    direct.extend(&f.reviewers);
    direct.extend(&f.previous);
    direct.sort_unstable();
    direct.dedup();
    sqlx::query_as!(
        Candidate,
        r#"WITH p AS (
            SELECT id,ancestor_group_ids(namespace_id) AS groups FROM projects
            WHERE id=$1 AND deleted_at IS NULL
        ), part AS (
            SELECT user_id FROM noteable_participants($2,$3)
        ), watch AS (
            SELECT m.user_id FROM p JOIN members m
                ON (m.source_type='project' AND m.source_id=p.id)
                OR (m.source_type='group' AND m.source_id=ANY(p.groups))
            WHERE m.expires_at IS NULL OR m.expires_at>now()
            UNION
            SELECT s.user_id FROM notification_settings s
            WHERE s.source_type='project' AND s.source_id=$1 AND s.level='watch'
        ), subs AS (
            SELECT user_id,subscribed FROM subscriptions WHERE target_type=$2 AND target_id=$3
        ), cand AS (
            SELECT user_id FROM part WHERE $5
            UNION SELECT user_id FROM watch WHERE $6
            UNION SELECT user_id FROM subs
            UNION SELECT unnest($7::bigint[])
        )
        SELECT c.user_id AS "user_id!",
            EXISTS(SELECT 1 FROM part WHERE part.user_id=c.user_id) AS "participant!",
            EXISTS(SELECT 1 FROM watch WHERE watch.user_id=c.user_id) AS "watcher!",
            (SELECT subs.subscribed FROM subs WHERE subs.user_id=c.user_id) AS subscribed,
            notification_level(c.user_id,$1) AS "level!"
        FROM cand c CROSS JOIN p
        WHERE c.user_id IS NOT NULL AND c.user_id<>$4"#,
        f.project_id,
        f.target_type,
        f.target_id,
        f.actor,
        participants,
        watchers,
        &direct
    )
    .fetch_all(pool)
    .await
}

/// Queue one `send_email` job per chosen recipient who is an active, verified, human
/// account and can currently read the target. Returns the number of jobs created;
/// recipients already queued by an earlier attempt of the same fan-out are skipped.
pub async fn fan_out(
    pool: &PgPool,
    source_job: i64,
    f: &Fanout,
    recipients: &[(i64, &str)],
) -> Result<u64> {
    let (users, reasons): (Vec<i64>, Vec<String>) = recipients
        .iter()
        .map(|(u, r)| (*u, (*r).to_owned()))
        .unzip();
    let base = json!({
        "event": "notification",
        "source": source_job,
        "action": f.action,
        "actor_id": f.actor,
        "project_id": f.project_id,
        "target_type": f.target_type,
        "target_id": f.target_id,
        "note_id": f.note_id,
    });
    let done = sqlx::query!(
        r#"INSERT INTO jobs(kind,payload,dedup_key)
        SELECT 'send_email',$1::jsonb||jsonb_build_object('user_id',r.u,'reason',r.reason),
            'notify:'||$2::bigint||':'||r.u
        FROM unnest($3::bigint[],$4::text[]) AS r(u,reason)
        JOIN users usr ON usr.id=r.u AND usr.state='active' AND NOT usr.is_bot
            AND usr.email_verified_at IS NOT NULL
        WHERE noteable_visible(r.u,$5,$6)
        ON CONFLICT (dedup_key) WHERE dedup_key IS NOT NULL DO NOTHING"#,
        base,
        source_job,
        &users,
        &reasons,
        f.target_type,
        f.target_id
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Everything one notification email needs, read at send time. `None` when the recipient
/// can no longer read the target, is no longer an active verified account, or the target
/// is gone.
pub struct Delivery {
    pub email: String,
    pub level: String,
    pub subscribed: Option<bool>,
    pub actor_name: String,
    pub actor_username: String,
    pub project_name: String,
    pub project_path: String,
    pub iid: i64,
    pub title: String,
    pub description: String,
    pub source_branch: Option<String>,
    pub target_branch: Option<String>,
    /// The note body, when the event is about a user note that still exists.
    pub note: Option<String>,
}

pub struct Recipient<'a> {
    pub user_id: i64,
    pub actor: i64,
    pub project_id: i64,
    pub target_type: &'a str,
    pub target_id: i64,
    pub note_id: Option<i64>,
}

pub async fn delivery(pool: &PgPool, r: &Recipient<'_>) -> Result<Option<Delivery>> {
    sqlx::query_as!(
        Delivery,
        r#"SELECT u.email::text AS "email!",notification_level(u.id,p.id) AS "level!",
            (SELECT s.subscribed FROM subscriptions s
             WHERE s.target_type=$4 AND s.target_id=$5 AND s.user_id=u.id) AS subscribed,
            a.name AS actor_name,a.username::text AS "actor_username!",
            p.name AS project_name,p.full_path::text AS "project_path!",
            coalesce(i.iid,m.iid) AS "iid!",coalesce(i.title,m.title) AS "title!",
            coalesce(i.description_md,m.description_md) AS "description!",
            m.source_branch AS "source_branch?",m.target_branch AS "target_branch?",
            n.body_md AS "note?"
        FROM users u
        JOIN projects p ON p.id=$3 AND p.deleted_at IS NULL
        JOIN users a ON a.id=$2
        LEFT JOIN issues i ON $4='issue' AND i.id=$5 AND i.project_id=p.id
        LEFT JOIN merge_requests m ON $4='mr' AND m.id=$5 AND m.project_id=p.id
        LEFT JOIN LATERAL (
            SELECT n.body_md FROM notes n JOIN discussions d ON d.id=n.discussion_id
            WHERE n.id=$6 AND NOT n.system AND d.noteable_type=$4 AND d.noteable_id=$5
        ) n ON true
        WHERE u.id=$1 AND u.state='active' AND NOT u.is_bot AND u.email_verified_at IS NOT NULL
        AND (i.id IS NOT NULL OR m.id IS NOT NULL)
        AND noteable_visible(u.id,$4,$5)"#,
        r.user_id,
        r.actor,
        r.project_id,
        r.target_type,
        r.target_id,
        r.note_id
    )
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Subscriptions.

/// GitLab's `subscribed?`: the explicit choice if there is one, else whether the user
/// participates in the target.
pub async fn subscribed(pool: &PgPool, user: i64, kind: &str, target: i64) -> Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT coalesce(
            (SELECT subscribed FROM subscriptions WHERE target_type=$2 AND target_id=$3 AND user_id=$1),
            EXISTS(SELECT 1 FROM noteable_participants($2,$3) p WHERE p.user_id=$1)) AS "subscribed!""#,
        user,
        kind,
        target
    )
    .fetch_one(pool)
    .await
}

/// Record an explicit subscribe (`true`) or unsubscribe (`false`).
pub async fn set_subscription(
    pool: &PgPool,
    user: i64,
    project: i64,
    kind: &str,
    target: i64,
    on: bool,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO subscriptions(user_id,target_type,target_id,project_id,subscribed)
        VALUES($1,$2,$3,$4,$5)
        ON CONFLICT(target_type,target_id,user_id) DO UPDATE SET subscribed=excluded.subscribed,updated_at=now()",
        user,
        kind,
        target,
        project,
        on
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// One-click unsubscribe from an emailed link: opt the user out of the target if both
/// still exist. Reveals nothing either way.
pub async fn unsubscribe(pool: &PgPool, user: i64, kind: &str, target: i64) -> Result<()> {
    sqlx::query!(
        "INSERT INTO subscriptions(user_id,target_type,target_id,project_id,subscribed)
        SELECT u.id,$2,$3,coalesce(i.project_id,m.project_id),false FROM users u
        LEFT JOIN issues i ON $2='issue' AND i.id=$3
        LEFT JOIN merge_requests m ON $2='mr' AND m.id=$3
        WHERE u.id=$1 AND coalesce(i.project_id,m.project_id) IS NOT NULL
        ON CONFLICT(target_type,target_id,user_id) DO UPDATE SET subscribed=false,updated_at=now()",
        user,
        kind,
        target
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Overrides.

pub struct Override {
    pub source_type: String,
    pub source_id: i64,
    pub level: String,
    pub name: String,
    pub full_path: String,
}

/// The user's group and project levels other than `global`, for sources the user can
/// still read, in `(source_type, source_id)` order after the cursor.
pub async fn overrides(
    pool: &PgPool,
    user: i64,
    after: Option<(&str, i64)>,
    limit: i64,
) -> Result<Vec<Override>> {
    let (after_type, after_id) = after.unzip();
    sqlx::query_as!(
        Override,
        r#"SELECT s.source_type AS "source_type!",s.source_id AS "source_id!",s.level,
            coalesce(g.name,pr.name) AS "name!",coalesce(gn.full_path::text,pr.full_path::text) AS "full_path!"
        FROM notification_settings s
        LEFT JOIN groups g ON s.source_type='group' AND g.id=s.source_id AND g.deleted_at IS NULL
        LEFT JOIN namespaces gn ON gn.id=g.namespace_id
        LEFT JOIN projects pr ON s.source_type='project' AND pr.id=s.source_id AND pr.deleted_at IS NULL
        WHERE s.user_id=$1 AND s.source_type IS NOT NULL AND s.level<>'global'
        AND ($2::text IS NULL OR (s.source_type,s.source_id)>($2,$3::bigint))
        AND CASE WHEN s.source_type='group'
            THEN g.id IS NOT NULL AND effective_level($1,g.namespace_id,NULL)>=10
            ELSE pr.id IS NOT NULL AND (pr.visibility='internal' OR effective_level($1,pr.namespace_id,pr.id)>=10)
        END
        ORDER BY s.source_type,s.source_id LIMIT $4"#,
        user,
        after_type,
        after_id,
        limit
    )
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests;

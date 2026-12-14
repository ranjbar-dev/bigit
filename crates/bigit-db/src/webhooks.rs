//! Project and group webhooks (HOOK-1): hooks, the event outbox, payloads in GitLab's
//! shapes, and the delivery log.
//!
//! A change calls [`emit`] inside its own transaction; `webhook_enqueue` writes a
//! `webhook_event` job only when an active hook of the project or of an ancestor group
//! wants the event. The worker builds the payload once, writes one delivery row per hook
//! ([`queue_delivery`]) with a `deliver_webhook` job, and records each attempt with
//! [`finish`]. Secrets stay sealed in `secret_enc`; nothing here logs or returns them.
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};

/// URLs printed in payloads: the instance URL without a trailing slash and the SSH clone
/// prefix (`git@host:`).
#[derive(Clone, Debug)]
pub struct Urls {
    pub web: String,
    pub ssh: String,
}

impl Urls {
    /// From the external URL (`https://bigit.example`).
    pub fn from_origin(origin: &str) -> Self {
        let web = origin.trim_end_matches('/').to_owned();
        let host = web
            .split_once("://")
            .map_or(web.as_str(), |(_, rest)| rest)
            .split(['/', ':'])
            .next()
            .unwrap_or_default()
            .to_owned();
        Self {
            web,
            ssh: format!("git@{host}:"),
        }
    }
}

pub struct Hook {
    pub id: i64,
    pub scope_type: String,
    pub scope_id: i64,
    pub url: String,
    pub name: String,
    pub description: String,
    pub events: Vec<String>,
    pub branch_filter_strategy: String,
    pub push_events_branch_filter: String,
    pub active: bool,
    pub recent_failures: i32,
    pub disabled_until: Option<String>,
    /// `disabled_until` lies in the future.
    pub paused: bool,
    pub created_at: String,
    pub updated_at: String,
}

pub async fn hooks(
    pool: &PgPool,
    scope_type: &str,
    scope_id: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<Hook>> {
    sqlx::query_as!(
        Hook,
        r#"SELECT id,scope_type,scope_id,url,name,description,events,branch_filter_strategy,
        push_events_branch_filter,active,recent_failures,utc_time(disabled_until) AS disabled_until,
        coalesce(disabled_until>now(),false) AS "paused!",utc_time(created_at) AS "created_at!",
        utc_time(updated_at) AS "updated_at!"
        FROM webhooks WHERE scope_type=$1 AND scope_id=$2 AND id>$3 ORDER BY id LIMIT $4"#,
        scope_type,
        scope_id,
        after,
        limit
    )
    .fetch_all(pool)
    .await
}

pub async fn hook(pool: &PgPool, scope_type: &str, scope_id: i64, id: i64) -> Result<Option<Hook>> {
    sqlx::query_as!(
        Hook,
        r#"SELECT id,scope_type,scope_id,url,name,description,events,branch_filter_strategy,
        push_events_branch_filter,active,recent_failures,utc_time(disabled_until) AS disabled_until,
        coalesce(disabled_until>now(),false) AS "paused!",utc_time(created_at) AS "created_at!",
        utc_time(updated_at) AS "updated_at!"
        FROM webhooks WHERE scope_type=$1 AND scope_id=$2 AND id=$3"#,
        scope_type,
        scope_id,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Hooks of a scope, counted under a lock on the scope so concurrent creations cannot
/// exceed the limit.
pub async fn lock_count(conn: &mut PgConnection, scope_type: &str, scope_id: i64) -> Result<i64> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('webhooks:' || $1::text || ':' || $2::bigint, 0))",
        scope_type,
        scope_id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM webhooks WHERE scope_type=$1 AND scope_id=$2"#,
        scope_type,
        scope_id
    )
    .fetch_one(conn)
    .await
}

pub struct HookFields<'a> {
    pub url: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub events: &'a [String],
    pub branch_filter_strategy: &'a str,
    pub push_events_branch_filter: &'a str,
    pub active: bool,
}

pub async fn insert(
    conn: &mut PgConnection,
    scope_type: &str,
    scope_id: i64,
    actor: i64,
    f: &HookFields<'_>,
) -> Result<i64> {
    sqlx::query_scalar!(
        "INSERT INTO webhooks(scope_type,scope_id,url,name,description,events,branch_filter_strategy,
        push_events_branch_filter,active,created_by) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) RETURNING id",
        scope_type,
        scope_id,
        f.url,
        f.name,
        f.description,
        f.events,
        f.branch_filter_strategy,
        f.push_events_branch_filter,
        f.active,
        actor
    )
    .fetch_one(conn)
    .await
}

/// Locks a hook for an update in the caller's transaction.
pub async fn lock(
    conn: &mut PgConnection,
    scope_type: &str,
    scope_id: i64,
    id: i64,
) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM webhooks WHERE scope_type=$1 AND scope_id=$2 AND id=$3 FOR UPDATE",
        scope_type,
        scope_id,
        id
    )
    .fetch_optional(conn)
    .await?
    .is_some())
}

/// Saves every field and re-enables a hook that was disabled for failures (GitLab
/// re-enables a hook when it is saved).
pub async fn update(conn: &mut PgConnection, id: i64, f: &HookFields<'_>) -> Result<()> {
    sqlx::query!(
        "UPDATE webhooks SET url=$2,name=$3,description=$4,events=$5,branch_filter_strategy=$6,
        push_events_branch_filter=$7,active=$8,recent_failures=0,disabled_until=NULL,updated_at=now()
        WHERE id=$1",
        id,
        f.url,
        f.name,
        f.description,
        f.events,
        f.branch_filter_strategy,
        f.push_events_branch_filter,
        f.active
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn set_secret(conn: &mut PgConnection, id: i64, sealed: &[u8]) -> Result<()> {
    sqlx::query!("UPDATE webhooks SET secret_enc=$2 WHERE id=$1", id, sealed)
        .execute(conn)
        .await?;
    Ok(())
}

/// Deletes a hook (its log goes with it); returns its URL for the audit record.
pub async fn delete(
    conn: &mut PgConnection,
    scope_type: &str,
    scope_id: i64,
    id: i64,
) -> Result<Option<String>> {
    sqlx::query_scalar!(
        "DELETE FROM webhooks WHERE scope_type=$1 AND scope_id=$2 AND id=$3 RETURNING url",
        scope_type,
        scope_id,
        id
    )
    .fetch_optional(conn)
    .await
}

/// Queue the fan-out of an event inside the caller's transaction (only if a hook wants
/// it). `data` holds ids and facts; `project_id` and `event` are added.
pub async fn emit(conn: &mut PgConnection, project: i64, event: &str, data: Value) -> Result<()> {
    sqlx::query!("SELECT webhook_enqueue($1,$2,$3)", project, event, data)
        .execute(conn)
        .await?;
    Ok(())
}

/// Queue an issue event; confidential issues raise `confidential_issues_events` only.
pub async fn emit_issue(
    conn: &mut PgConnection,
    issue: i64,
    actor: i64,
    action: &str,
    changes: &Value,
) -> Result<()> {
    sqlx::query!(
        "SELECT webhook_enqueue(i.project_id,
            CASE WHEN i.confidential THEN 'confidential_issues_events' ELSE 'issues_events' END,
            jsonb_build_object('issue_id',i.id,'actor_id',$2::bigint,'action',$3::text,'changes',$4::jsonb))
        FROM issues i WHERE i.id=$1",
        issue,
        actor,
        action,
        changes
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Queue a merge request event (`oldrev`: the previous head after a push).
pub async fn emit_merge_request(
    conn: &mut PgConnection,
    mr: i64,
    actor: i64,
    action: &str,
    changes: &Value,
    oldrev: Option<&str>,
) -> Result<()> {
    sqlx::query!(
        "SELECT webhook_enqueue(m.project_id,'merge_requests_events',
            jsonb_build_object('mr_id',m.id,'actor_id',$2::bigint,'action',$3::text,'changes',$4::jsonb)
            || CASE WHEN $5::text IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('oldrev',$5::text) END)
        FROM merge_requests m WHERE m.id=$1",
        mr,
        actor,
        action,
        changes,
        oldrev
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Queue a comment event; comments on confidential issues raise
/// `confidential_note_events` only. System notes are never sent.
pub async fn emit_note(conn: &mut PgConnection, note: i64) -> Result<()> {
    sqlx::query!(
        "SELECT webhook_enqueue(d.project_id,
            CASE WHEN d.noteable_type='issue' AND coalesce(
                (SELECT i.confidential FROM issues i WHERE i.id=d.noteable_id),false)
            THEN 'confidential_note_events' ELSE 'note_events' END,
            jsonb_build_object('note_id',n.id))
        FROM notes n JOIN discussions d ON d.id=n.discussion_id
        WHERE n.id=$1 AND NOT n.system AND d.noteable_type IN ('issue','mr')",
        note
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Whether any active hook of the project (or its groups) wants `event`; lets callers
/// skip expensive payload work (reading commits for pushes).
pub async fn wanted(pool: &PgPool, project: i64, event: &str) -> Result<bool> {
    sqlx::query_scalar!(r#"SELECT webhook_wanted($1,$2) AS "w!""#, project, event)
        .fetch_one(pool)
        .await
}

/// A hook that should receive an event, as the fan-out sees it.
pub struct Target {
    pub id: i64,
    pub url: String,
    pub branch_filter_strategy: String,
    pub push_events_branch_filter: String,
    pub recent_failures: i32,
    pub paused: bool,
}

/// Executable hooks (active, not paused or disabled for failures) of the project and its
/// ancestor groups that subscribe to `event`.
pub async fn targets(pool: &PgPool, project: i64, event: &str) -> Result<Vec<Target>> {
    sqlx::query_as!(
        Target,
        r#"SELECT h.id,h.url,h.branch_filter_strategy,h.push_events_branch_filter,h.recent_failures,
        coalesce(h.disabled_until>now(),false) AS "paused!"
        FROM webhooks h WHERE h.active AND $2=ANY(h.events) AND h.recent_failures<40
        AND (h.disabled_until IS NULL OR h.disabled_until<=now()) AND (
            (h.scope_type='project' AND h.scope_id=$1)
            OR (h.scope_type='group' AND h.scope_id=ANY(ancestor_group_ids(
                (SELECT namespace_id FROM projects WHERE id=$1 AND deleted_at IS NULL)))))
        ORDER BY h.id"#,
        project,
        event
    )
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------------------
// Payloads (GitLab's webhook shapes). `None` when the object no longer exists.

pub async fn issue_payload(
    pool: &PgPool,
    urls: &Urls,
    issue: i64,
    actor: Option<i64>,
    action: &str,
    changes: &Value,
) -> Result<Option<Value>> {
    sqlx::query_scalar!(
        r#"SELECT jsonb_build_object('object_kind','issue',
            'event_type',CASE WHEN i.confidential THEN 'confidential_issue' ELSE 'issue' END,
            'user',hook_user($2,$3),'project',hook_project(i.project_id,$3,$4),
            'object_attributes',hook_issue(i.id,$3) || jsonb_build_object('action',$5::text),
            'labels',hook_labels('issue',i.id),'changes',$6::jsonb,
            'assignees',(SELECT coalesce(jsonb_agg(hook_user(a.user_id,$3) ORDER BY a.user_id),'[]'::jsonb)
                FROM issue_assignees a WHERE a.issue_id=i.id),
            'repository',hook_repository(i.project_id,$3,$4)) AS "payload!"
        FROM issues i WHERE i.id=$1"#,
        issue,
        actor,
        urls.web,
        urls.ssh,
        action,
        changes
    )
    .fetch_optional(pool)
    .await
}

pub async fn merge_request_payload(
    pool: &PgPool,
    urls: &Urls,
    mr: i64,
    actor: Option<i64>,
    action: &str,
    changes: &Value,
    oldrev: Option<&str>,
) -> Result<Option<Value>> {
    sqlx::query_scalar!(
        r#"SELECT jsonb_build_object('object_kind','merge_request','event_type','merge_request',
            'user',hook_user($2,$3),'project',hook_project(m.project_id,$3,$4),
            'object_attributes',hook_merge_request(m.id,$3,$4) || jsonb_build_object('action',$5::text)
                || CASE WHEN $7::text IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('oldrev',$7::text) END,
            'labels',hook_labels('mr',m.id),'changes',$6::jsonb,
            'assignees',(SELECT coalesce(jsonb_agg(hook_user(a.user_id,$3) ORDER BY a.user_id),'[]'::jsonb)
                FROM mr_assignees a WHERE a.mr_id=m.id),
            'reviewers',(SELECT coalesce(jsonb_agg(hook_user(r.user_id,$3) ORDER BY r.user_id),'[]'::jsonb)
                FROM mr_reviewers r WHERE r.mr_id=m.id),
            'repository',hook_repository(m.project_id,$3,$4)) AS "payload!"
        FROM merge_requests m WHERE m.id=$1"#,
        mr,
        actor,
        urls.web,
        urls.ssh,
        action,
        changes,
        oldrev
    )
    .fetch_optional(pool)
    .await
}

/// A comment on an issue or merge request (system notes are never sent).
pub async fn note_payload(pool: &PgPool, urls: &Urls, note: i64) -> Result<Option<Value>> {
    sqlx::query_scalar!(
        r#"SELECT jsonb_build_object('object_kind','note',
            'event_type',CASE WHEN d.noteable_type='issue' AND coalesce(
                (SELECT i.confidential FROM issues i WHERE i.id=d.noteable_id),false)
                THEN 'confidential_note' ELSE 'note' END,
            'user',hook_user(n.author_id,$2),'project_id',d.project_id,
            'project',hook_project(d.project_id,$2,$3),
            'object_attributes',jsonb_build_object('id',n.id,'note',n.body_md,
                'noteable_type',CASE d.noteable_type WHEN 'issue' THEN 'Issue' WHEN 'mr' THEN 'MergeRequest' ELSE 'Commit' END,
                'author_id',n.author_id,'created_at',utc_time(n.created_at),'updated_at',utc_time(n.updated_at),
                'project_id',d.project_id,'noteable_id',d.noteable_id,'system',n.system,
                'discussion_id',d.id::text,
                'type',CASE WHEN n.position IS NOT NULL THEN 'DiffNote'
                    WHEN NOT d.individual_note THEN 'DiscussionNote' END,
                'position',n.position,'action','create',
                'url',$2 || '/' || p.full_path || CASE d.noteable_type
                    WHEN 'issue' THEN '/-/issues/' || (SELECT i.iid FROM issues i WHERE i.id=d.noteable_id)
                    ELSE '/-/merge_requests/' || (SELECT m.iid FROM merge_requests m WHERE m.id=d.noteable_id) END
                    || '#note_' || n.id),
            'repository',hook_repository(d.project_id,$2,$3),
            'issue',CASE WHEN d.noteable_type='issue' THEN hook_issue(d.noteable_id,$2) END,
            'merge_request',CASE WHEN d.noteable_type='mr' THEN hook_merge_request(d.noteable_id,$2,$3) END)
            AS "payload!"
        FROM notes n JOIN discussions d ON d.id=n.discussion_id JOIN projects p ON p.id=d.project_id
        WHERE n.id=$1 AND NOT n.system AND d.noteable_type IN ('issue','mr')"#,
        note,
        urls.web,
        urls.ssh
    )
    .fetch_optional(pool)
    .await
}

/// `status` is the status the event was raised for (the row may have moved on).
pub async fn pipeline_payload(
    pool: &PgPool,
    urls: &Urls,
    pipeline: i64,
    status: &str,
) -> Result<Option<Value>> {
    sqlx::query_scalar!(
        r#"SELECT jsonb_build_object('object_kind','pipeline',
            'object_attributes',jsonb_build_object('id',c.id,'iid',c.iid,'name',c.name,'ref',c.ref,
                'tag',c.tag,'sha',c.sha,'before_sha',coalesce(c.before_sha,'0000000000000000000000000000000000000000'),
                'source',c.source,'status',$4::text,'detailed_status',$4::text,
                'stages',(SELECT coalesce(jsonb_agg(s.name ORDER BY s.position),'[]'::jsonb)
                    FROM ci_stages s WHERE s.pipeline_id=c.id),
                'created_at',utc_time(c.created_at),'finished_at',utc_time(c.finished_at),
                'duration',c.duration_s,'variables','[]'::jsonb,
                'url',$2 || '/' || p.full_path || '/-/pipelines/' || c.id),
            'merge_request',(SELECT jsonb_build_object('id',m.id,'iid',m.iid,'title',m.title,
                'source_branch',m.source_branch,'source_project_id',m.source_project_id,
                'target_branch',m.target_branch,'target_project_id',m.project_id,'state',m.state,
                'merge_status',m.merge_status,
                'url',$2 || '/' || p.full_path || '/-/merge_requests/' || m.iid)
                FROM merge_requests m WHERE m.id=c.mr_id),
            'user',hook_user(c.user_id,$2),'project',hook_project(c.project_id,$2,$3),
            'commit',jsonb_build_object('id',c.sha,'message',c.info->'commit'->>'message',
                'title',split_part(coalesce(c.info->'commit'->>'message',''),E'\n',1),
                'timestamp',c.info->'commit'->>'timestamp',
                'url',$2 || '/' || p.full_path || '/-/commit/' || c.sha,
                'author',jsonb_build_object(
                    'name',trim(split_part(coalesce(c.info->'commit'->>'author',''),'<',1)),
                    'email',nullif(rtrim(split_part(coalesce(c.info->'commit'->>'author',''),'<',2),'>'),''))),
            'builds',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',j.id,'stage',s.name,'name',j.name,
                'status',j.status,'created_at',utc_time(j.created_at),'started_at',utc_time(j.started_at),
                'finished_at',utc_time(j.finished_at),'duration',extract(epoch FROM j.finished_at-j.started_at),
                'queued_duration',extract(epoch FROM coalesce(j.started_at,now())-j.queued_at),
                'failure_reason',j.failure_reason,'when',j.when_,'manual',j.when_='manual',
                'allow_failure',j.allow_failure,'user',hook_user(j.user_id,$2),
                'runner',(SELECT jsonb_build_object('id',r.id,'description',r.description,
                    'active',NOT r.paused,'runner_type',r.runner_type,'is_shared',r.runner_type='instance',
                    'tags',to_jsonb(r.tags)) FROM ci_runners r WHERE r.id=j.runner_id),
                'artifacts_file',jsonb_build_object('filename',(SELECT 'artifacts.zip' FROM ci_job_artifacts a
                    WHERE a.job_id=j.id AND a.kind='archive'),'size',(SELECT a.size FROM ci_job_artifacts a
                    WHERE a.job_id=j.id AND a.kind='archive')),
                'environment',NULL) ORDER BY j.stage_position,j.id),'[]'::jsonb)
                FROM ci_jobs j JOIN ci_stages s ON s.id=j.stage_id WHERE j.pipeline_id=c.id AND NOT j.retried))
            AS "payload!"
        FROM ci_pipelines c JOIN projects p ON p.id=c.project_id WHERE c.id=$1"#,
        pipeline,
        urls.web,
        urls.ssh,
        status
    )
    .fetch_optional(pool)
    .await
}

/// A job ("build") event.
pub async fn job_payload(
    pool: &PgPool,
    urls: &Urls,
    job: i64,
    status: &str,
) -> Result<Option<Value>> {
    sqlx::query_scalar!(
        r#"SELECT jsonb_build_object('object_kind','build','ref',c.ref,'tag',c.tag,
            'before_sha',coalesce(c.before_sha,'0000000000000000000000000000000000000000'),'sha',c.sha,
            'retries_count',(SELECT count(*) FROM ci_jobs r WHERE r.pipeline_id=j.pipeline_id
                AND r.name=j.name AND r.retried),
            'build_id',j.id,'build_name',j.name,'build_stage',s.name,'build_status',$4::text,
            'build_created_at',utc_time(j.created_at),'build_started_at',utc_time(j.started_at),
            'build_finished_at',utc_time(j.finished_at),
            'build_duration',extract(epoch FROM j.finished_at-j.started_at),
            'build_queued_duration',extract(epoch FROM coalesce(j.started_at,now())-j.queued_at),
            'build_allow_failure',j.allow_failure,'build_failure_reason',coalesce(j.failure_reason,'unknown_failure'),
            'pipeline_id',j.pipeline_id,
            'runner',(SELECT jsonb_build_object('id',r.id,'description',r.description,
                'active',NOT r.paused,'runner_type',r.runner_type,'is_shared',r.runner_type='instance',
                'tags',to_jsonb(r.tags)) FROM ci_runners r WHERE r.id=j.runner_id),
            'project_id',j.project_id,'project_name',p.name,'user',hook_user(j.user_id,$2),
            'commit',jsonb_build_object('id',c.id,'name',c.name,'sha',c.sha,
                'message',c.info->'commit'->>'message',
                'author_name',trim(split_part(coalesce(c.info->'commit'->>'author',''),'<',1)),
                'author_email',nullif(rtrim(split_part(coalesce(c.info->'commit'->>'author',''),'<',2),'>'),''),
                'status',c.status,'duration',c.duration_s,'started_at',utc_time(c.started_at),
                'finished_at',utc_time(c.finished_at)),
            'repository',hook_repository(j.project_id,$2,$3),
            'project',hook_project(j.project_id,$2,$3),'environment',NULL) AS "payload!"
        FROM ci_jobs j JOIN ci_pipelines c ON c.id=j.pipeline_id JOIN ci_stages s ON s.id=j.stage_id
        JOIN projects p ON p.id=j.project_id WHERE j.id=$1"#,
        job,
        urls.web,
        urls.ssh,
        status
    )
    .fetch_optional(pool)
    .await
}

/// Completes a push or tag push payload whose git facts (`data`: before, after, ref,
/// checkout_sha, commits, total_commits_count, ...) were read by the server.
pub async fn push_payload(
    pool: &PgPool,
    urls: &Urls,
    project: i64,
    actor: i64,
    data: &Value,
) -> Result<Option<Value>> {
    sqlx::query_scalar!(
        r#"SELECT $5::jsonb || jsonb_build_object('user_id',u.id,'user_name',u.name,
            'user_username',u.username::text,'user_email','[REDACTED]',
            'user_avatar',CASE WHEN EXISTS (SELECT 1 FROM user_avatars a WHERE a.user_id=u.id)
                THEN $3 || '/-/avatars/' || u.id END,
            'project_id',p.id,'project',hook_project(p.id,$3,$4),
            'repository',hook_repository(p.id,$3,$4)) AS "payload!"
        FROM projects p CROSS JOIN users u WHERE p.id=$1 AND u.id=$2 AND p.deleted_at IS NULL"#,
        project,
        actor,
        urls.web,
        urls.ssh,
        data
    )
    .fetch_optional(pool)
    .await
}

/// The payload of an event queued by [`emit`] (`data` is the job payload). `None` when
/// the object is gone or the data is incomplete.
pub async fn event_payload(pool: &PgPool, urls: &Urls, data: &Value) -> Result<Option<Value>> {
    let id = |k: &str| data[k].as_i64();
    let empty = serde_json::json!({});
    let changes = if data["changes"].is_object() {
        &data["changes"]
    } else {
        &empty
    };
    let action = data["action"].as_str().unwrap_or("update");
    match data["event"].as_str().unwrap_or_default() {
        "issues_events" | "confidential_issues_events" => match id("issue_id") {
            Some(issue) => issue_payload(pool, urls, issue, id("actor_id"), action, changes).await,
            None => Ok(None),
        },
        "merge_requests_events" => match id("mr_id") {
            Some(mr) => {
                merge_request_payload(
                    pool,
                    urls,
                    mr,
                    id("actor_id"),
                    action,
                    changes,
                    data["oldrev"].as_str(),
                )
                .await
            }
            None => Ok(None),
        },
        "note_events" | "confidential_note_events" => match id("note_id") {
            Some(note) => note_payload(pool, urls, note).await,
            None => Ok(None),
        },
        "pipeline_events" => match (id("object_id"), data["status"].as_str()) {
            (Some(p), Some(status)) => pipeline_payload(pool, urls, p, status).await,
            _ => Ok(None),
        },
        "job_events" => match (id("object_id"), data["status"].as_str()) {
            (Some(j), Some(status)) => job_payload(pool, urls, j, status).await,
            _ => Ok(None),
        },
        "push_events" | "tag_push_events" => match (id("project_id"), id("actor_id")) {
            (Some(project), Some(actor)) if data["push"].is_object() => {
                push_payload(pool, urls, project, actor, &data["push"]).await
            }
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

/// The newest object a test delivery can use for `event` (GitLab's test hooks use the
/// latest one): an issue, merge request, note, pipeline or job id.
pub async fn sample(pool: &PgPool, project: i64, event: &str) -> Result<Option<i64>> {
    let id = match event {
        "issues_events" | "confidential_issues_events" => {
            sqlx::query_scalar!(
                "SELECT id FROM issues WHERE project_id=$1 AND confidential=$2 ORDER BY id DESC LIMIT 1",
                project,
                event == "confidential_issues_events"
            )
            .fetch_optional(pool)
            .await?
        }
        "merge_requests_events" => {
            sqlx::query_scalar!(
                "SELECT id FROM merge_requests WHERE project_id=$1 ORDER BY id DESC LIMIT 1",
                project
            )
            .fetch_optional(pool)
            .await?
        }
        "note_events" | "confidential_note_events" => {
            sqlx::query_scalar!(
                r#"SELECT n.id FROM notes n JOIN discussions d ON d.id=n.discussion_id
                WHERE d.project_id=$1 AND NOT n.system AND d.noteable_type IN ('issue','mr')
                AND (d.noteable_type='issue' AND coalesce((SELECT i.confidential FROM issues i
                    WHERE i.id=d.noteable_id),false)) = $2
                ORDER BY n.id DESC LIMIT 1"#,
                project,
                event == "confidential_note_events"
            )
            .fetch_optional(pool)
            .await?
        }
        "pipeline_events" => {
            sqlx::query_scalar!(
                "SELECT id FROM ci_pipelines WHERE project_id=$1 AND source<>'ai' ORDER BY id DESC LIMIT 1",
                project
            )
            .fetch_optional(pool)
            .await?
        }
        "job_events" => {
            sqlx::query_scalar!(
                "SELECT id FROM ci_jobs WHERE project_id=$1 AND executor_kind<>'agent' ORDER BY id DESC LIMIT 1",
                project
            )
            .fetch_optional(pool)
            .await?
        }
        _ => None,
    };
    Ok(id)
}

/// The newest live project in a group or its subgroups (group hook tests use it).
pub async fn group_sample_project(pool: &PgPool, namespace: i64) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        r#"WITH RECURSIVE below(id) AS (
            SELECT $1::bigint UNION ALL SELECT n.id FROM namespaces n JOIN below b ON n.parent_id=b.id)
        SELECT p.id FROM projects p JOIN below b ON p.namespace_id=b.id
        WHERE p.deleted_at IS NULL ORDER BY p.id DESC LIMIT 1"#,
        namespace
    )
    .fetch_optional(pool)
    .await
}

/// The current status of a pipeline or job, for test payloads.
pub async fn ci_status(pool: &PgPool, kind: &str, id: i64) -> Result<Option<String>> {
    if kind == "pipeline" {
        sqlx::query_scalar!("SELECT status FROM ci_pipelines WHERE id=$1", id)
            .fetch_optional(pool)
            .await
    } else {
        sqlx::query_scalar!("SELECT status FROM ci_jobs WHERE id=$1", id)
            .fetch_optional(pool)
            .await
    }
}

// ---------------------------------------------------------------------------------------
// Deliveries.

pub struct NewDelivery<'a> {
    pub webhook_id: i64,
    pub delivery_uuid: &'a str,
    pub event: &'a str,
    /// `event`, `retry`, `redelivery` or `test`.
    pub trigger: &'a str,
    pub attempt: i32,
    pub source_job_id: Option<i64>,
    pub url: &'a str,
    pub body: &'a str,
    /// Seconds until the attempt runs.
    pub delay: i64,
}

/// Writes a pending delivery and its `deliver_webhook` job. `None` when the fan-out job
/// already delivered this event to this hook.
pub async fn queue_delivery(conn: &mut PgConnection, d: &NewDelivery<'_>) -> Result<Option<i64>> {
    let id = sqlx::query_scalar!(
        "INSERT INTO webhook_deliveries(webhook_id,delivery_uuid,event,trigger,attempt,source_job_id,
        request_url,request_body) VALUES($1,$2::text::uuid,$3,$4,$5,$6,$7,$8)
        ON CONFLICT (webhook_id,source_job_id) WHERE trigger='event' DO NOTHING RETURNING id",
        d.webhook_id,
        d.delivery_uuid,
        d.event,
        d.trigger,
        d.attempt,
        d.source_job_id,
        d.url,
        d.body
    )
    .fetch_optional(&mut *conn)
    .await?;
    let Some(id) = id else { return Ok(None) };
    sqlx::query!(
        "INSERT INTO jobs(kind,payload,run_at,max_attempts,dedup_key)
        VALUES('deliver_webhook',jsonb_build_object('delivery_id',$1::bigint),
        now()+make_interval(secs=>$2::bigint),3,'webhook-delivery:' || $1::bigint)",
        id,
        d.delay
    )
    .execute(conn)
    .await?;
    Ok(Some(id))
}

/// Records a delivery that was refused before any request (throttled): no job.
pub async fn record_refused(
    conn: &mut PgConnection,
    d: &NewDelivery<'_>,
    error_class: &str,
) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "INSERT INTO webhook_deliveries(webhook_id,delivery_uuid,event,trigger,attempt,source_job_id,
        request_url,request_body,status,error_class,delivered_at)
        VALUES($1,$2::text::uuid,$3,$4,$5,$6,$7,$8,'failed',$9,now())
        ON CONFLICT (webhook_id,source_job_id) WHERE trigger='event' DO NOTHING RETURNING id",
        d.webhook_id,
        d.delivery_uuid,
        d.event,
        d.trigger,
        d.attempt,
        d.source_job_id,
        d.url,
        d.body,
        error_class
    )
    .fetch_optional(conn)
    .await
}

/// A delivery to send, with its hook's current state.
pub struct Pending {
    pub id: i64,
    pub webhook_id: i64,
    pub delivery_uuid: String,
    pub event: String,
    pub trigger: String,
    pub attempt: i32,
    pub status: String,
    pub body: String,
    pub url: String,
    pub secret_enc: Option<Vec<u8>>,
    pub active: bool,
    pub recent_failures: i32,
    pub paused: bool,
}

pub async fn pending(pool: &PgPool, delivery: i64) -> Result<Option<Pending>> {
    sqlx::query_as!(
        Pending,
        r#"SELECT d.id,d.webhook_id,d.delivery_uuid::text AS "delivery_uuid!",d.event,d.trigger,d.attempt,
        d.status,d.request_body AS body,h.url,h.secret_enc,h.active,h.recent_failures,
        coalesce(h.disabled_until>now(),false) AS "paused!"
        FROM webhook_deliveries d JOIN webhooks h ON h.id=d.webhook_id WHERE d.id=$1"#,
        delivery
    )
    .fetch_optional(pool)
    .await
}

/// What happened to one attempt.
pub struct Outcome<'a> {
    pub url: &'a str,
    pub request_headers: &'a Value,
    pub success: bool,
    pub response_status: Option<i32>,
    pub response_headers: Option<&'a Value>,
    pub response_body_excerpt: Option<&'a str>,
    pub error_class: Option<&'a str>,
    pub duration_ms: Option<i32>,
    /// Count this attempt against the hook (not for test deliveries refused up front).
    pub counts: bool,
    /// Seconds the hook pauses after this failure (from `bigit_core::webhooks`).
    pub pause_after: Option<i64>,
}

/// Stores the result of a pending delivery and updates the hook's failure state, in one
/// transaction. Returns `false` if the delivery was not pending (already recorded).
pub async fn finish(pool: &PgPool, delivery: i64, o: &Outcome<'_>) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let hook = sqlx::query_scalar!(
        "UPDATE webhook_deliveries SET status=CASE WHEN $2 THEN 'succeeded' ELSE 'failed' END,
        request_url=$3,request_headers=$4,response_status=$5,response_headers=$6,
        response_body_excerpt=$7,error_class=$8,duration_ms=$9,delivered_at=now()
        WHERE id=$1 AND status='pending' RETURNING webhook_id",
        delivery,
        o.success,
        o.url,
        o.request_headers,
        o.response_status,
        o.response_headers,
        o.response_body_excerpt,
        o.error_class,
        o.duration_ms
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(hook) = hook else {
        return Ok(false);
    };
    if o.counts {
        if o.success {
            sqlx::query!(
                "UPDATE webhooks SET recent_failures=0,disabled_until=NULL WHERE id=$1",
                hook
            )
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query!(
                "UPDATE webhooks SET recent_failures=least(recent_failures+1,1000000),last_failure_at=now(),
                disabled_until=CASE WHEN $2::bigint IS NULL THEN disabled_until
                    ELSE now()+make_interval(secs=>$2::bigint) END WHERE id=$1",
                hook,
                o.pause_after
            )
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(true)
}

/// The hook's failure count after the last update (to compute the next pause).
pub async fn failures(pool: &PgPool, hook: i64) -> Result<Option<i32>> {
    sqlx::query_scalar!("SELECT recent_failures FROM webhooks WHERE id=$1", hook)
        .fetch_optional(pool)
        .await
}

pub struct DeliverySummary {
    pub id: i64,
    pub webhook_id: i64,
    pub delivery_uuid: String,
    pub event: String,
    pub trigger: String,
    pub attempt: i32,
    pub status: String,
    pub request_url: String,
    pub response_status: Option<i32>,
    pub error_class: Option<String>,
    pub duration_ms: Option<i32>,
    pub created_at: String,
    pub delivered_at: Option<String>,
}

/// Newest first; `before` is the keyset cursor.
pub async fn deliveries(
    pool: &PgPool,
    hook: i64,
    before: i64,
    limit: i64,
) -> Result<Vec<DeliverySummary>> {
    sqlx::query_as!(
        DeliverySummary,
        r#"SELECT id,webhook_id,delivery_uuid::text AS "delivery_uuid!",event,trigger,attempt,status,
        request_url,response_status,error_class,duration_ms,utc_time(created_at) AS "created_at!",
        utc_time(delivered_at) AS delivered_at
        FROM webhook_deliveries WHERE webhook_id=$1 AND id<$2 ORDER BY id DESC LIMIT $3"#,
        hook,
        before,
        limit
    )
    .fetch_all(pool)
    .await
}

pub struct Delivery {
    pub id: i64,
    pub webhook_id: i64,
    pub delivery_uuid: String,
    pub event: String,
    pub trigger: String,
    pub attempt: i32,
    pub status: String,
    pub request_url: String,
    pub request_headers: Value,
    pub request_body: String,
    pub response_status: Option<i32>,
    pub response_headers: Option<Value>,
    pub response_body_excerpt: Option<String>,
    pub error_class: Option<String>,
    pub duration_ms: Option<i32>,
    pub created_at: String,
    pub delivered_at: Option<String>,
}

pub async fn delivery(pool: &PgPool, hook: i64, id: i64) -> Result<Option<Delivery>> {
    sqlx::query_as!(
        Delivery,
        r#"SELECT id,webhook_id,delivery_uuid::text AS "delivery_uuid!",event,trigger,attempt,status,
        request_url,request_headers,request_body,response_status,response_headers,response_body_excerpt,
        error_class,duration_ms,utc_time(created_at) AS "created_at!",utc_time(delivered_at) AS delivered_at
        FROM webhook_deliveries WHERE webhook_id=$1 AND id=$2"#,
        hook,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Deletes up to `batch` deliveries older than `days`; returns how many went.
pub async fn prune(pool: &PgPool, days: i32, batch: i64) -> Result<u64> {
    Ok(sqlx::query!(
        "DELETE FROM webhook_deliveries WHERE id IN (SELECT id FROM webhook_deliveries
        WHERE created_at<now()-make_interval(days=>$1) ORDER BY created_at LIMIT $2)",
        days,
        batch
    )
    .execute(pool)
    .await?
    .rows_affected())
}

// ---------------------------------------------------------------------------------------
// Outbound request settings (Admin > Settings > Network > Outbound requests).

/// The administrator's allowlist entries (empty by default).
pub async fn outbound_allowlist(pool: &PgPool) -> Result<Vec<String>> {
    let value =
        sqlx::query_scalar!("SELECT value FROM instance_settings WHERE key='outbound_requests'")
            .fetch_optional(pool)
            .await?;
    Ok(value
        .and_then(|v| {
            v["allowlist"].as_array().map(|a| {
                a.iter()
                    .filter_map(|e| e.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default())
}

pub async fn set_outbound_allowlist(pool: &PgPool, actor: i64, entries: &[String]) -> Result<()> {
    let value = serde_json::json!({ "allowlist": entries });
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO instance_settings AS s(key,value,updated_by) VALUES('outbound_requests',$1,$2)
        ON CONFLICT(key) DO UPDATE SET value=EXCLUDED.value,updated_by=EXCLUDED.updated_by,updated_at=now()",
        value,
        actor
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,action,entity_type,entity_id,details)
        VALUES($1,'admin.outbound_requests','instance',NULL,$2)",
        actor,
        value
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

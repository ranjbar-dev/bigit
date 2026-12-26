//! AI assist (docs/AI_AGENTS.md): settings, tasks, quotas, and the AI job token.
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Result};

/// The `bigit-bot` user id.
pub async fn bot(pool: &PgPool) -> Result<i64> {
    sqlx::query_scalar!(r#"SELECT ai_bot_id() AS "id!""#)
        .fetch_one(pool)
        .await
}

// ------------------------------------------------------------------------- settings --

pub async fn instance_settings(pool: &PgPool) -> Result<Option<Value>> {
    Ok(
        sqlx::query!("SELECT value FROM instance_settings WHERE key='ai'")
            .fetch_optional(pool)
            .await?
            .map(|r| r.value),
    )
}

/// Saves the instance AI settings and audits the change (`ai.settings`).
pub async fn save_instance_settings(
    pool: &PgPool,
    actor: i64,
    ip: Option<&str>,
    value: Value,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO instance_settings(key,value,updated_by) VALUES('ai',$1,$2)
 ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_by=$2,updated_at=now()",
        value,
        actor
    )
    .execute(&mut *tx)
    .await?;
    audit(&mut tx, actor, ip, "ai.settings", "instance", None, value).await?;
    tx.commit().await
}

pub async fn audit(
    conn: &mut PgConnection,
    actor: i64,
    ip: Option<&str>,
    action: &str,
    entity_type: &str,
    entity_id: Option<i64>,
    details: Value,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO audit_events(actor_id,actor_ip,action,entity_type,entity_id,details)
 VALUES($1,$2::text::inet,$3,$4,$5,$6)",
        actor,
        ip,
        action,
        entity_type,
        entity_id,
        details
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// A project with its AI settings and the viewer's access level.
#[derive(Clone, Debug)]
pub struct Project {
    pub id: i64,
    pub namespace_id: i64,
    pub name: String,
    pub full_path: String,
    pub default_branch: String,
    pub visibility: String,
    pub archived: bool,
    pub issues_enabled: bool,
    pub mrs_enabled: bool,
    pub ci_enabled: bool,
    pub ai_enabled: bool,
    pub ai_backend: Option<String>,
    pub ai_auto_review: bool,
    pub ai_kinds: Vec<String>,
    pub ai_daily_limit: Option<i32>,
    pub ai_user_daily_limit: Option<i32>,
    pub ai_site_url: Option<String>,
    pub ai_deploy_jobs: Vec<String>,
    pub ai_deploy_default: bool,
    pub level: i16,
}

/// The project by id with `viewer`'s effective level (0 when `viewer` is not a member,
/// is inactive, or must still enroll in 2FA).
pub async fn project(pool: &PgPool, viewer: i64, id: i64) -> Result<Option<Project>> {
    sqlx::query_as!(
        Project,
        r#"SELECT p.id,p.namespace_id,p.name,p.full_path::text AS "full_path!",p.default_branch,p.visibility,
 (p.archived_at IS NOT NULL) AS "archived!",p.issues_enabled,p.mrs_enabled,p.ci_enabled,p.ai_enabled,
 p.ai_backend,p.ai_auto_review,p.ai_kinds,p.ai_daily_limit,p.ai_user_daily_limit,
 p.ai_site_url,p.ai_deploy_jobs,p.ai_deploy_default,
 coalesce((SELECT effective_level(u.id,p.namespace_id,p.id) FROM users u
   WHERE u.id=$1 AND u.state='active' AND NOT u.is_bot AND NOT enrollment_due(u.id)),0)::smallint AS "level!"
 FROM projects p WHERE p.id=$2 AND p.deleted_at IS NULL"#,
        viewer,
        id
    )
    .fetch_optional(pool)
    .await
}

pub struct ProjectSettings<'a> {
    pub enabled: bool,
    pub backend: Option<&'a str>,
    pub auto_review: bool,
    pub kinds: &'a [String],
    pub daily_limit: Option<i32>,
    pub user_daily_limit: Option<i32>,
    pub site_url: Option<&'a str>,
    pub deploy_jobs: &'a [String],
    pub deploy_default: bool,
}

/// Saves a project's AI settings and audits the change (`project.ai_settings`).
pub async fn save_project(
    pool: &PgPool,
    actor: i64,
    ip: Option<&str>,
    project: i64,
    s: &ProjectSettings<'_>,
    details: Value,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "UPDATE projects SET ai_enabled=$2,ai_backend=$3,ai_auto_review=$4,ai_kinds=$5,ai_daily_limit=$6,
 ai_user_daily_limit=$7,ai_site_url=$8,ai_deploy_jobs=$9,ai_deploy_default=$10,updated_at=now() WHERE id=$1",
        project,
        s.enabled,
        s.backend,
        s.auto_review,
        s.kinds,
        s.daily_limit,
        s.user_daily_limit,
        s.site_url,
        s.deploy_jobs,
        s.deploy_default
    )
    .execute(&mut *tx)
    .await?;
    audit(
        &mut tx,
        actor,
        ip,
        "project.ai_settings",
        "project",
        Some(project),
        details,
    )
    .await?;
    tx.commit().await
}

// ---------------------------------------------------------------------------- tasks --

pub struct NewTask<'a> {
    pub project_id: i64,
    pub kind: &'a str,
    pub backend: &'a str,
    pub requested_by: i64,
    pub trigger: &'a str,
    pub target_type: &'a str,
    pub target_id: i64,
    pub note_id: Option<i64>,
    pub discussion_id: Option<i64>,
    pub input: Value,
    pub prompt_text: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub retried_from_id: Option<i64>,
    /// Chat turns: the chat, the turn whose pipeline this one repairs, and which repair in
    /// a row it is.
    pub chat_id: Option<i64>,
    pub fix_of_id: Option<i64>,
    pub fix_attempt: i16,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    /// Chat turns: start the commit's deploy jobs.
    pub deploy: bool,
}

/// Limits checked when a task is created (`None`: unlimited).
#[derive(Clone, Copy, Debug)]
pub struct Quota {
    pub project_daily: Option<i64>,
    pub user_daily: Option<i64>,
    pub instance_daily: Option<i64>,
    pub project_concurrency: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    ProjectQuota,
    UserQuota,
    InstanceQuota,
    Busy,
    /// Another queued or running task uses the same `ai/` branch.
    BranchBusy,
    /// The chat still works on its last message, or the repair was already started.
    ChatBusy,
}

/// Inserts a task when the quotas allow it. Creation is serialized instance-wide with a
/// transaction-scoped advisory lock, so concurrent requests cannot exceed a limit.
pub async fn admit(
    conn: &mut PgConnection,
    t: &NewTask<'_>,
    q: &Quota,
) -> Result<std::result::Result<i64, Refused>> {
    sqlx::query!("SELECT pg_advisory_xact_lock(hashtext('bigit.ai_tasks'))")
        .execute(&mut *conn)
        .await?;
    let c = sqlx::query!(
        r#"SELECT
 (SELECT count(*) FROM ai_tasks WHERE project_id=$1 AND created_at>now()-interval '1 day') AS "project!",
 (SELECT count(*) FROM ai_tasks WHERE requested_by=$2 AND created_at>now()-interval '1 day') AS "user!",
 (SELECT count(*) FROM ai_tasks WHERE created_at>now()-interval '1 day') AS "instance!",
 (SELECT count(*) FROM ai_tasks WHERE project_id=$1 AND status IN ('queued','running')) AS "active!""#,
        t.project_id,
        t.requested_by
    )
    .fetch_one(&mut *conn)
    .await?;
    if q.instance_daily.is_some_and(|m| c.instance >= m) {
        return Ok(Err(Refused::InstanceQuota));
    }
    if q.project_daily.is_some_and(|m| c.project >= m) {
        return Ok(Err(Refused::ProjectQuota));
    }
    if q.user_daily.is_some_and(|m| c.user >= m) {
        return Ok(Err(Refused::UserQuota));
    }
    if c.active >= q.project_concurrency {
        return Ok(Err(Refused::Busy));
    }
    if let Some(branch) = t.branch
        && branch_busy(&mut *conn, t.project_id, branch).await?
    {
        return Ok(Err(Refused::BranchBusy));
    }
    if let Some(chat) = t.chat_id {
        let busy = sqlx::query_scalar!(
            r#"SELECT EXISTS(SELECT 1 FROM ai_tasks WHERE chat_id=$1 AND
 (status IN ('queued','running') OR ($2::bigint IS NOT NULL AND id>$2))) AS "b!""#,
            chat,
            t.fix_of_id
        )
        .fetch_one(&mut *conn)
        .await?;
        if busy {
            return Ok(Err(Refused::ChatBusy));
        }
    }
    let id = sqlx::query_scalar!(
        "INSERT INTO ai_tasks(project_id,kind,backend,requested_by,trigger,target_type,target_id,note_id,
 discussion_id,input,prompt_text,branch,retried_from_id,chat_id,fix_of_id,fix_attempt,
 model,effort,deploy)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19) RETURNING id",
        t.project_id,
        t.kind,
        t.backend,
        t.requested_by,
        t.trigger,
        t.target_type,
        t.target_id,
        t.note_id,
        t.discussion_id,
        t.input,
        t.prompt_text,
        t.branch,
        t.retried_from_id,
        t.chat_id,
        t.fix_of_id,
        t.fix_attempt,
        t.model,
        t.effort,
        t.deploy
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(Ok(id))
}

pub async fn attach(conn: &mut PgConnection, task: i64, pipeline: i64, job: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE ai_tasks SET pipeline_id=$2,ci_job_id=$3,updated_at=now() WHERE id=$1",
        task,
        pipeline,
        job
    )
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Task {
    pub id: i64,
    pub project_id: i64,
    pub kind: String,
    pub backend: String,
    pub requested_by: i64,
    pub trigger: String,
    pub target_type: String,
    pub target_id: i64,
    pub note_id: Option<i64>,
    pub discussion_id: Option<i64>,
    pub input: Value,
    pub prompt_text: Option<String>,
    pub status: String,
    pub error: Option<String>,
    pub pipeline_id: Option<i64>,
    pub ci_job_id: Option<i64>,
    pub branch: Option<String>,
    pub result: Option<Value>,
    pub links: Value,
    pub merge_request_id: Option<i64>,
    pub cost_usd: Option<f64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub duration_ms: Option<i64>,
    pub retried_from_id: Option<i64>,
    pub chat_id: Option<i64>,
    pub pushed_sha: Option<String>,
    pub fix_attempt: i16,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub deploy: bool,
    pub model_used: Option<String>,
    pub context_tokens: Option<i64>,
    pub context_window: Option<i64>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

macro_rules! task_query {
    ($tail:literal, $($arg:expr),*) => {
        sqlx::query_as!(
            Task,
            r#"SELECT id,project_id,kind,backend,requested_by,trigger,target_type,target_id,note_id,discussion_id,
 input,prompt_text,status,error,pipeline_id,ci_job_id,branch,result,links,merge_request_id,
 cost_usd::float8 AS cost_usd,tokens_in,tokens_out,duration_ms,retried_from_id,
 chat_id,pushed_sha,fix_attempt,model,effort,deploy,model_used,context_tokens,context_window,
 to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS "created_at!",
 to_char(started_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS started_at,
 to_char(finished_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS finished_at
 FROM ai_tasks "# + $tail,
            $($arg),*
        )
    };
}

pub async fn task(pool: &PgPool, project: i64, id: i64) -> Result<Option<Task>> {
    task_query!("WHERE project_id=$1 AND id=$2", project, id)
        .fetch_optional(pool)
        .await
}

pub async fn task_by_id(pool: &PgPool, id: i64) -> Result<Option<Task>> {
    task_query!("WHERE id=$1", id).fetch_optional(pool).await
}

pub async fn lock(conn: &mut PgConnection, id: i64) -> Result<Option<Task>> {
    task_query!("WHERE id=$1 FOR UPDATE", id)
        .fetch_optional(conn)
        .await
}

pub async fn task_for_job(pool: &PgPool, job: i64) -> Result<Option<Task>> {
    task_query!("WHERE ci_job_id=$1", job)
        .fetch_optional(pool)
        .await
}

pub async fn task_for_pipeline(pool: &PgPool, pipeline: i64) -> Result<Option<Task>> {
    task_query!("WHERE pipeline_id=$1", pipeline)
        .fetch_optional(pool)
        .await
}

/// The newest `limit` turns of a chat with an id below `before`, oldest first.
pub async fn chat_turns(
    pool: &PgPool,
    chat: i64,
    before: Option<i64>,
    limit: i64,
) -> Result<Vec<Task>> {
    let mut turns = task_query!(
        "WHERE chat_id=$1 AND ($2::bigint IS NULL OR id<$2) ORDER BY id DESC LIMIT $3",
        chat,
        before,
        limit
    )
    .fetch_all(pool)
    .await?;
    turns.reverse();
    Ok(turns)
}

/// Filters of the task list; `target` narrows to one target.
#[derive(Debug, Default, Clone, Copy)]
pub struct TaskFilter<'a> {
    pub status: Option<&'a str>,
    pub target: Option<(&'a str, i64)>,
    pub kind: Option<&'a str>,
}

/// A project's tasks `viewer` may see (the caller checked Reporter+; tasks on issues the
/// viewer cannot read are left out), newest first (keyset on id).
pub async fn tasks(
    pool: &PgPool,
    viewer: i64,
    project: i64,
    before: Option<i64>,
    limit: i64,
    filter: TaskFilter<'_>,
) -> Result<Vec<Task>> {
    let TaskFilter {
        status,
        target,
        kind,
    } = filter;
    let (target_type, target_id) = target.unzip();
    task_query!(
        "WHERE project_id=$1 AND ($2::bigint IS NULL OR id<$2) AND ($3::text IS NULL OR status=$3)
 AND ($4::text IS NULL OR (target_type=$4 AND target_id=$5)) AND ($8::text IS NULL OR kind=$8)
 AND (target_type<>'issue' OR issue_visible($7,target_id)) ORDER BY id DESC LIMIT $6",
        project,
        before,
        status,
        target_type,
        target_id,
        limit,
        viewer,
        kind
    )
    .fetch_all(pool)
    .await
}

/// Whether `viewer` may see the task (Reporter+ of its project; for an issue target, may
/// also read the issue).
pub async fn visible(pool: &PgPool, viewer: i64, task: i64) -> Result<bool> {
    sqlx::query_scalar!(r#"SELECT ai_task_visible($1,$2) AS "v!""#, viewer, task)
        .fetch_one(pool)
        .await
}

/// The job was handed to a runner.
pub async fn started(conn: &mut PgConnection, job: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE ai_tasks SET status='running',started_at=now(),updated_at=now() WHERE ci_job_id=$1 AND status='queued'",
        job
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub struct Finish<'a> {
    pub status: &'a str,
    pub error: Option<&'a str>,
    pub result: Option<Value>,
    pub links: Value,
    pub merge_request_id: Option<i64>,
    pub cost_usd: Option<f64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
    pub duration_ms: Option<i64>,
}

/// Finishes a queued or running task; `false` when it had already finished.
pub async fn finish(conn: &mut PgConnection, id: i64, f: &Finish<'_>) -> Result<bool> {
    Ok(sqlx::query!(
        "UPDATE ai_tasks SET status=$2,error=$3,result=$4,links=$5,merge_request_id=$6,cost_usd=$7::float8::numeric,
 tokens_in=$8,tokens_out=$9,duration_ms=$10,finished_at=now(),updated_at=now()
 WHERE id=$1 AND status IN ('queued','running')",
        id,
        f.status,
        f.error,
        f.result,
        f.links,
        f.merge_request_id,
        f.cost_usd,
        f.tokens_in,
        f.tokens_out,
        f.duration_ms
    )
    .execute(conn)
    .await?
    .rows_affected()
        == 1)
}

// ------------------------------------------------------------------------ the token --

/// Issues the AI job token: owned by bigit-bot, bound to the job and project, with
/// `read_repository` and, for the kinds that push, `write_repository` (narrowed to the
/// task's `ai/` branch by the push hook).
#[allow(clippy::too_many_arguments)]
pub async fn issue_token(
    conn: &mut PgConnection,
    job: i64,
    project: i64,
    hash: &[u8],
    prefix: &str,
    write: bool,
    valid_s: i64,
) -> Result<()> {
    let scopes: Vec<String> = if write {
        vec!["read_repository".into(), "write_repository".into()]
    } else {
        vec!["read_repository".into()]
    };
    sqlx::query!(
        "INSERT INTO repository_tokens(project_id,user_id,kind,name,token_hash,token_prefix,scopes,job_id,expires_at)
 VALUES($1,ai_bot_id(),'ai_job',$2,$3,$4,$5,$6,now()+make_interval(secs=>$7::bigint))",
        project,
        format!("AI job {job}"),
        hash,
        prefix,
        &scopes,
        job,
        valid_s
    )
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct TokenJob {
    pub job_id: i64,
    pub project_id: i64,
    pub status: String,
    /// The token is valid (not revoked or expired) and the job runs without a cancel.
    pub live: bool,
    /// The job is running and the token not expired (trace and state may still be sent
    /// while a cancel finishes).
    pub active: bool,
    pub canceling: bool,
}

/// The agent job an AI job token belongs to.
pub async fn job_for_token(pool: &PgPool, hash: &[u8]) -> Result<Option<TokenJob>> {
    sqlx::query_as!(
        TokenJob,
        r#"SELECT j.id AS job_id,j.project_id,j.status,
 (t.revoked_at IS NULL AND t.expires_at>now() AND j.status='running' AND j.cancel_requested_at IS NULL) AS "live!",
 (t.expires_at>now() AND j.status='running') AS "active!",(j.cancel_requested_at IS NOT NULL) AS "canceling!"
 FROM repository_tokens t JOIN ci_jobs j ON j.id=t.job_id
 WHERE t.token_hash=$1 AND t.kind='ai_job' AND j.executor_kind='agent'"#,
        hash
    )
    .fetch_optional(pool)
    .await
}

/// The `ai/` branch the agent job `job` may push to in `project` right now: the branch
/// of its own running write task, while the job runs and its write token is live. Other
/// tasks' branches are never returned (one task cannot write another's branch).
pub async fn push_branch(pool: &PgPool, project: i64, job: i64) -> Result<Option<String>> {
    sqlx::query_scalar!(
        r#"SELECT a.branch AS "branch!" FROM ai_tasks a
 JOIN ci_jobs j ON j.id=a.ci_job_id AND j.status='running' AND j.cancel_requested_at IS NULL
 WHERE a.project_id=$1 AND a.ci_job_id=$2 AND a.status='running' AND a.branch IS NOT NULL
 AND EXISTS(SELECT 1 FROM repository_tokens t WHERE t.job_id=j.id AND t.kind='ai_job'
   AND t.revoked_at IS NULL AND t.expires_at>now() AND 'write_repository'=ANY(t.scopes))"#,
        project,
        job
    )
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------- usage --

pub struct Usage {
    pub day: String,
    pub project_id: i64,
    pub project_path: String,
    pub user_id: i64,
    pub username: String,
    pub kind: String,
    pub tasks: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub cost_usd: Option<f64>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
}

/// Tasks per day, project, user and kind over the last `days` days.
pub async fn usage(pool: &PgPool, days: i32) -> Result<Vec<Usage>> {
    sqlx::query_as!(
        Usage,
        r#"SELECT to_char(date_trunc('day',a.created_at AT TIME ZONE 'UTC'),'YYYY-MM-DD') AS "day!",
 a.project_id,(SELECT p.full_path::text FROM projects p WHERE p.id=a.project_id) AS "project_path!",
 a.requested_by AS user_id,(SELECT u.username::text FROM users u WHERE u.id=a.requested_by) AS "username!",a.kind,
 count(*) AS "tasks!",count(*) FILTER (WHERE a.status='succeeded') AS "succeeded!",
 count(*) FILTER (WHERE a.status='failed') AS "failed!",
 sum(a.cost_usd)::float8 AS cost_usd,sum(a.tokens_in)::bigint AS tokens_in,sum(a.tokens_out)::bigint AS tokens_out
 FROM ai_tasks a WHERE a.created_at>now()-make_interval(days=>$1)
 GROUP BY 1,2,4,6 ORDER BY 1 DESC,2,4,6 LIMIT 1000"#,
        days
    )
    .fetch_all(pool)
    .await
}

/// Agent runners: registered runners offering the `agent` executor.
pub struct AgentRunner {
    pub id: i64,
    pub description: String,
    pub tags: Vec<String>,
    pub paused: bool,
    pub online: bool,
    pub contacted_at: Option<String>,
}

pub async fn agent_runners(pool: &PgPool) -> Result<Vec<AgentRunner>> {
    sqlx::query_as!(
        AgentRunner,
        r#"SELECT id,description,tags,paused,coalesce(contacted_at>now()-interval '2 hours',false) AS "online!",
 to_char(contacted_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS contacted_at
 FROM ci_runners WHERE 'agent'=ANY(executors) ORDER BY id LIMIT 200"#
    )
    .fetch_all(pool)
    .await
}

// ------------------------------------------------------------ context and results --

/// Whether a branch is already used by a queued or running task of the project.
pub async fn branch_busy(conn: &mut PgConnection, project: i64, branch: &str) -> Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM ai_tasks WHERE project_id=$1 AND branch=$2 AND status IN ('queued','running')) AS "b!""#,
        project,
        branch
    )
    .fetch_one(conn)
    .await
}

pub struct Issue {
    pub id: i64,
    pub iid: i64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub confidential: bool,
}

/// An issue `viewer` can read.
pub async fn issue(pool: &PgPool, viewer: i64, project: i64, iid: i64) -> Result<Option<Issue>> {
    sqlx::query_as!(
        Issue,
        "SELECT id,iid,title,description_md AS description,state,confidential FROM issues
 WHERE project_id=$1 AND iid=$2 AND issue_visible($3,id)",
        project,
        iid,
        viewer
    )
    .fetch_optional(pool)
    .await
}

pub async fn issue_by_id(pool: &PgPool, id: i64) -> Result<Option<Issue>> {
    sqlx::query_as!(
        Issue,
        "SELECT id,iid,title,description_md AS description,state,confidential FROM issues WHERE id=$1",
        id
    )
    .fetch_optional(pool)
    .await
}

/// Whether `viewer` may read the merge request.
pub async fn mr_visible(pool: &PgPool, viewer: i64, mr: i64) -> Result<bool> {
    sqlx::query_scalar!(r#"SELECT mr_visible($1,$2) AS "v!""#, viewer, mr)
        .fetch_one(pool)
        .await
}

pub struct Comment {
    pub id: i64,
    pub discussion_id: i64,
    pub author: String,
    pub body: String,
    pub created_at: String,
}

/// The newest user comments (no system notes) of an issue or merge request, oldest first.
pub async fn comments(pool: &PgPool, kind: &str, target: i64, limit: i64) -> Result<Vec<Comment>> {
    let mut rows = sqlx::query_as!(
        Comment,
        r#"SELECT n.id,n.discussion_id,(SELECT u.username::text FROM users u WHERE u.id=n.author_id) AS "author!",
 n.body_md AS body,to_char(n.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!"
 FROM discussions d JOIN notes n ON n.discussion_id=d.id
 WHERE d.noteable_type=$1 AND d.noteable_id=$2 AND NOT n.system ORDER BY n.id DESC LIMIT $3"#,
        kind,
        target,
        limit
    )
    .fetch_all(pool)
    .await?;
    rows.reverse();
    Ok(rows)
}

/// The discussion of a note on an issue or merge request.
pub async fn note_discussion(conn: &mut PgConnection, note: i64) -> Result<Option<i64>> {
    sqlx::query_scalar!("SELECT discussion_id FROM notes WHERE id=$1", note)
        .fetch_optional(conn)
        .await
}

/// Label titles available to a project (its own and its groups'), at most `limit`.
pub async fn label_titles(pool: &PgPool, project: i64, limit: i64) -> Result<Vec<String>> {
    sqlx::query_scalar!(
        "SELECT DISTINCT title FROM labels WHERE project_id=$1
 OR group_id=ANY((SELECT ancestor_group_ids(p.namespace_id) FROM projects p WHERE p.id=$1)::bigint[])
 ORDER BY title LIMIT $2",
        project,
        limit
    )
    .fetch_all(pool)
    .await
}

pub struct IssueTitle {
    pub iid: i64,
    pub title: String,
}

/// Open, non-confidential issues of a project other than `exclude`, newest first.
pub async fn open_issues(
    pool: &PgPool,
    project: i64,
    exclude: i64,
    limit: i64,
) -> Result<Vec<IssueTitle>> {
    sqlx::query_as!(
        IssueTitle,
        "SELECT iid,title FROM issues WHERE project_id=$1 AND id<>$2 AND state='opened' AND NOT confidential
 ORDER BY id DESC LIMIT $3",
        project,
        exclude,
        limit
    )
    .fetch_all(pool)
    .await
}

/// Which of `iids` are open, non-confidential issues of the project.
pub async fn existing_issues(pool: &PgPool, project: i64, iids: &[i64]) -> Result<Vec<i64>> {
    sqlx::query_scalar!(
        "SELECT iid FROM issues WHERE project_id=$1 AND iid=ANY($2) AND NOT confidential",
        project,
        iids
    )
    .fetch_all(pool)
    .await
}

pub struct FailedJob {
    pub id: i64,
    pub name: String,
    pub stage: String,
    pub status: String,
    pub failure_reason: Option<String>,
    pub ref_name: String,
    pub tag: bool,
    pub sha: String,
    pub pipeline_id: i64,
}

/// A CI job of the project (never an agent job).
pub async fn ci_job(pool: &PgPool, project: i64, job: i64) -> Result<Option<FailedJob>> {
    sqlx::query_as!(
        FailedJob,
        r#"SELECT j.id,j.name,(SELECT s.name FROM ci_stages s WHERE s.id=j.stage_id) AS "stage!",j.status,
 j.failure_reason,p.ref AS ref_name,p.tag,p.sha,p.id AS pipeline_id
 FROM ci_jobs j JOIN ci_pipelines p ON p.id=j.pipeline_id
 WHERE j.project_id=$1 AND j.id=$2 AND j.executor_kind<>'agent' AND p.source<>'ai'"#,
        project,
        job
    )
    .fetch_optional(pool)
    .await
}

pub struct Finding {
    pub scan_id: i64,
    pub repository: String,
    pub manifest_digest: String,
    pub vulnerability_id: String,
    pub severity: String,
    pub package_name: String,
    pub installed_version: Option<String>,
    pub fixed_version: Option<String>,
    pub title: Option<String>,
    pub target: Option<String>,
}

/// A vulnerability of a scan of one of the project's images.
pub async fn finding(
    pool: &PgPool,
    project: i64,
    scan: i64,
    vulnerability: &str,
) -> Result<Option<Finding>> {
    sqlx::query_as!(
        Finding,
        "SELECT s.id AS scan_id,r.name AS repository,s.manifest_digest,v.vulnerability_id,v.severity,v.package_name,
 v.installed_version,v.fixed_version,v.title,v.target
 FROM image_scans s JOIN registry_repositories r ON r.id=s.repository_id
 JOIN image_vulnerabilities v ON v.scan_id=s.id
 WHERE r.project_id=$1 AND s.id=$2 AND v.vulnerability_id=$3 ORDER BY v.position LIMIT 1",
        project,
        scan,
        vulnerability
    )
    .fetch_optional(pool)
    .await
}

/// The open merge request from `source` to `target` in the project.
pub async fn open_mr(
    conn: &mut PgConnection,
    project: i64,
    source: &str,
    target: &str,
) -> Result<Option<(i64, i64, i64)>> {
    Ok(sqlx::query!(
        "SELECT id,iid,author_id FROM merge_requests WHERE project_id=$1 AND source_project_id=$1 AND source_branch=$2
 AND target_branch=$3 AND state IN ('opened','locked')",
        project,
        source,
        target
    )
    .fetch_optional(conn)
    .await?
    .map(|r| (r.id, r.iid, r.author_id)))
}

pub async fn mr_iid(pool: &PgPool, id: i64) -> Result<Option<i64>> {
    sqlx::query_scalar!("SELECT iid FROM merge_requests WHERE id=$1", id)
        .fetch_optional(pool)
        .await
}

/// The project's `ai-generated` label, created when missing.
pub async fn ai_label(conn: &mut PgConnection, project: i64) -> Result<i64> {
    sqlx::query!(
        "INSERT INTO labels(project_id,title,color,description) VALUES($1,'ai-generated','#6d28d9','Opened by bigit-bot')
 ON CONFLICT DO NOTHING",
        project
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query_scalar!(
        "SELECT id FROM labels WHERE project_id=$1 AND title='ai-generated'",
        project
    )
    .fetch_one(conn)
    .await
}

pub struct User {
    pub id: i64,
    pub username: String,
    pub name: String,
    pub avatar_path: Option<String>,
}

pub async fn users(pool: &PgPool, ids: &[i64]) -> Result<Vec<User>> {
    sqlx::query_as!(
        User,
        r#"SELECT id,username::text AS "username!",name,avatar_path FROM users WHERE id=ANY($1)"#,
        ids
    )
    .fetch_all(pool)
    .await
}

pub struct PipelineRef {
    pub iid: i64,
    pub ref_name: String,
    pub tag: bool,
    pub sha: String,
}

pub async fn pipeline_ref(pool: &PgPool, pipeline: i64) -> Result<Option<PipelineRef>> {
    sqlx::query_as!(
        PipelineRef,
        "SELECT iid,ref AS ref_name,tag,sha FROM ci_pipelines WHERE id=$1 AND source='ai'",
        pipeline
    )
    .fetch_optional(pool)
    .await
}

/// Ends the Git access of a job's AI token (trace and job state stay possible until the
/// job finishes).
pub async fn revoke_git(conn: &mut PgConnection, job: i64) -> Result<()> {
    sqlx::query!(
        "UPDATE repository_tokens SET revoked_at=now(),updated_at=now() WHERE job_id=$1 AND kind='ai_job' AND revoked_at IS NULL",
        job
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// How a job ended.
pub struct JobOutcome {
    pub status: String,
    pub failure_reason: Option<String>,
    pub exit_code: Option<i32>,
}

/// The status, failure reason and exit code of a job.
pub async fn job_outcome(pool: &PgPool, job: i64) -> Result<Option<JobOutcome>> {
    sqlx::query_as!(
        JobOutcome,
        "SELECT status,failure_reason,exit_code FROM ci_jobs WHERE id=$1",
        job
    )
    .fetch_optional(pool)
    .await
}

/// The live project with `id` or `path`.
pub async fn project_key(
    pool: &PgPool,
    id: Option<i64>,
    path: Option<&str>,
) -> Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT id FROM projects WHERE deleted_at IS NULL AND (id=$1 OR full_path=$2::text::citext)",
        id,
        path
    )
    .fetch_optional(pool)
    .await
}

/// The log size of a job.
pub async fn trace_size(pool: &PgPool, job: i64) -> Result<i64> {
    Ok(
        sqlx::query_scalar!("SELECT trace_size FROM ci_jobs WHERE id=$1", job)
            .fetch_optional(pool)
            .await?
            .unwrap_or(0),
    )
}

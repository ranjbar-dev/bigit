//! Starting AI tasks: who may, on what, within which quotas, and the AI pipeline with its
//! single `agent` job. The same path serves the API, `@bigit-bot` mentions and automatic
//! merge request reviews.
use super::*;
use crate::refs::storage;
use bigit_ci::{
    PlannedJob, When,
    config::{Executor, RetryPolicy},
};
use bigit_core::ai as rules;
use bigit_db::{PgConnection, ci as ci_db};
use serde_json::{Value, json};

/// Largest `instructions` (the question of a mention answer).
pub(crate) const MAX_INSTRUCTIONS: usize = 4000;
/// Largest `ci_convert` input.
pub(crate) const MAX_CONTENT: usize = 128 * 1024;
/// AI task requests per user per hour (all triggers but automatic reviews).
const REQUESTS_PER_HOUR: u32 = 60;

/// What to start.
#[derive(Clone, Debug, Default)]
pub(crate) struct Request {
    pub kind: Option<Kind>,
    pub target_type: String,
    pub target_id: Option<i64>,
    pub backend: Option<String>,
    pub instructions: Option<String>,
    pub apply: bool,
    pub source_branch: Option<String>,
    pub target_branch: Option<String>,
    pub from_ref: Option<String>,
    pub to_ref: Option<String>,
    pub content: Option<String>,
    pub from: Option<String>,
    pub vulnerability_id: Option<String>,
    /// Chat: the model alias and effort level.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Chat: start the commit's deploy jobs.
    pub deploy: bool,
}

/// The trigger and its origin.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Origin {
    pub trigger: &'static str,
    /// The comment that mentioned the bot and its discussion.
    pub note: Option<(i64, i64)>,
    pub retried_from: Option<i64>,
}

/// A resolved target: where the agent's checkout comes from and what it is about.
pub(super) struct Target {
    pub target_type: &'static str,
    pub target_id: i64,
    pub ref_name: String,
    pub tag: bool,
    pub sha: String,
    pub branch: Option<String>,
    pub input: Value,
}

pub(super) fn text_ok(s: &str, max: usize) -> bool {
    s.len() <= max
        && !s
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
}

async fn branch_head(project: i64, branch: &str) -> Result<Option<String>> {
    if !bigit_core::refs::valid(branch, false) {
        return Ok(None);
    }
    let r = format!("refs/heads/{branch}");
    match storage::run(move || storage::resolve(project, &r)).await {
        Ok(sha) => Ok(Some(sha)),
        Err(HIDDEN) => Ok(None),
        Err(e) => Err(e),
    }
}

/// A branch or tag of the project: `(sha)`.
async fn any_ref(project: i64, name: &str) -> Result<Option<String>> {
    if !bigit_core::refs::valid(name, false) {
        return Ok(None);
    }
    for full in [format!("refs/tags/{name}"), format!("refs/heads/{name}")] {
        match storage::run(move || storage::resolve(project, &full)).await {
            Ok(sha) => return Ok(Some(sha)),
            Err(HIDDEN) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

pub(super) async fn default_head(p: &db::Project) -> Result<(String, String)> {
    let sha = branch_head(p.id, &p.default_branch)
        .await?
        .ok_or(UNPROCESSABLE)?;
    Ok((p.default_branch.clone(), sha))
}

fn ai_branch(prefix: &str, words: &str) -> String {
    let slug = rules::slug(words, 40);
    let name = if slug.is_empty() {
        format!("ai/{prefix}")
    } else {
        format!("ai/{prefix}-{slug}")
    };
    if rules::valid_branch(&name) {
        name
    } else {
        format!("ai/{prefix}")
    }
}

async fn merge_request(
    pool: &PgPool,
    user: i64,
    p: &db::Project,
    iid: Option<i64>,
) -> Result<bigit_db::merge_requests::MergeRequest> {
    if !p.mrs_enabled {
        return Err(HIDDEN);
    }
    let m = bigit_db::merge_requests::get(pool, p.id, iid.ok_or(BAD)?)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !db::mr_visible(pool, user, m.id).await.map_err(internal)? {
        return Err(HIDDEN);
    }
    Ok(m)
}

async fn issue(pool: &PgPool, user: i64, p: &db::Project, iid: Option<i64>) -> Result<db::Issue> {
    if !p.issues_enabled {
        return Err(HIDDEN);
    }
    db::issue(pool, user, p.id, iid.ok_or(BAD)?)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)
}

/// Checks the request against the kind and resolves its target as `user`.
async fn resolve(
    pool: &PgPool,
    user: i64,
    p: &db::Project,
    kind: Kind,
    r: &Request,
) -> Result<Target> {
    let t = r.target_type.as_str();
    if r.instructions
        .as_deref()
        .is_some_and(|s| !text_ok(s, MAX_INSTRUCTIONS))
    {
        return Err(BAD);
    }
    match (kind, t) {
        (Kind::MrReview | Kind::MrDescription, "merge_request") => {
            let m = merge_request(pool, user, p, r.target_id).await?;
            if m.state != "opened" || m.source_project_id != p.id {
                return Err(UNPROCESSABLE);
            }
            let versions = bigit_db::merge_requests::versions(pool, m.id)
                .await
                .map_err(internal)?;
            let v = versions.first().ok_or(UNPROCESSABLE)?;
            Ok(Target {
                target_type: "merge_request",
                target_id: m.id,
                ref_name: m.source_branch.clone(),
                tag: false,
                sha: v.head_sha.clone(),
                branch: None,
                input: json!({"iid": m.iid, "apply": kind == Kind::MrDescription && r.apply,
                    "version": {"base_sha": v.base_sha, "start_sha": v.start_sha, "head_sha": v.head_sha}}),
            })
        }
        (Kind::MrDescription, "project") => {
            let (source, target) = (
                r.source_branch.as_deref().ok_or(BAD)?,
                r.target_branch.as_deref().ok_or(BAD)?,
            );
            if source == target {
                return Err(BAD);
            }
            let head = branch_head(p.id, source).await?.ok_or(UNPROCESSABLE)?;
            let base = branch_head(p.id, target).await?.ok_or(UNPROCESSABLE)?;
            Ok(Target {
                target_type: "project",
                target_id: p.id,
                ref_name: source.to_owned(),
                tag: false,
                sha: head.clone(),
                branch: None,
                input: json!({"source_branch": source, "target_branch": target,
                    "source_sha": head, "target_sha": base}),
            })
        }
        (Kind::MentionAnswer, "merge_request") => {
            let m = merge_request(pool, user, p, r.target_id).await?;
            if r.instructions
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            {
                return Err(BAD);
            }
            let sha = branch_head(p.id, &m.source_branch)
                .await?
                .unwrap_or_else(|| m.head_sha.clone());
            Ok(Target {
                target_type: "merge_request",
                target_id: m.id,
                ref_name: m.source_branch.clone(),
                tag: false,
                sha,
                branch: None,
                input: json!({"iid": m.iid}),
            })
        }
        (Kind::MentionAnswer | Kind::ImplementIssue | Kind::Triage, "issue") => {
            let i = issue(pool, user, p, r.target_id).await?;
            if kind == Kind::MentionAnswer
                && r.instructions
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
            {
                return Err(BAD);
            }
            // A draft merge request is visible to everyone who can read merge requests:
            // confidential issues are never implemented by the bot.
            if kind == Kind::ImplementIssue && (i.confidential || i.state != "opened") {
                return Err(UNPROCESSABLE);
            }
            let (ref_name, sha) = default_head(p).await?;
            let branch = (kind == Kind::ImplementIssue)
                .then(|| ai_branch(&format!("issue-{}", i.iid), &i.title));
            Ok(Target {
                target_type: "issue",
                target_id: i.id,
                ref_name,
                tag: false,
                sha,
                branch,
                input: json!({"iid": i.iid}),
            })
        }
        (Kind::FixPipeline, "ci_job") => {
            let job = db::ci_job(pool, p.id, r.target_id.ok_or(BAD)?)
                .await
                .map_err(internal)?
                .ok_or(HIDDEN)?;
            if !p.ci_enabled {
                return Err(HIDDEN);
            }
            if job.status != "failed" || job.tag {
                return Err(UNPROCESSABLE);
            }
            Ok(Target {
                target_type: "ci_job",
                target_id: job.id,
                ref_name: job.ref_name.clone(),
                tag: false,
                sha: job.sha.clone(),
                branch: Some(format!("ai/fix-{}", job.id)),
                input: json!({"job_id": job.id, "pipeline_id": job.pipeline_id, "ref": job.ref_name}),
            })
        }
        (Kind::ReleaseNotes, "project") => {
            let (from, to) = (
                r.from_ref.as_deref().ok_or(BAD)?,
                r.to_ref.as_deref().ok_or(BAD)?,
            );
            let from_sha = any_ref(p.id, from).await?.ok_or(UNPROCESSABLE)?;
            let (to_sha, tag) = match any_ref(p.id, to).await? {
                Some(sha) => (sha, branch_head(p.id, to).await?.is_none()),
                None => return Err(UNPROCESSABLE),
            };
            Ok(Target {
                target_type: "project",
                target_id: p.id,
                ref_name: to.to_owned(),
                tag,
                sha: to_sha.clone(),
                branch: None,
                input: json!({"from_ref": from, "to_ref": to, "from_sha": from_sha, "to_sha": to_sha}),
            })
        }
        (Kind::CiConvert, "project") => {
            let content = r.content.as_deref().ok_or(BAD)?;
            let from = r.from.as_deref().ok_or(BAD)?;
            if content.trim().is_empty()
                || !text_ok(content, MAX_CONTENT)
                || !matches!(from, "gitlab" | "github")
            {
                return Err(BAD);
            }
            let (ref_name, sha) = default_head(p).await?;
            Ok(Target {
                target_type: "project",
                target_id: p.id,
                ref_name,
                tag: false,
                sha,
                branch: None,
                input: json!({"from": from, "content": content}),
            })
        }
        (Kind::CveFix, "image_scan") => {
            let vuln = r.vulnerability_id.as_deref().ok_or(BAD)?;
            if vuln.is_empty() || vuln.len() > 255 {
                return Err(BAD);
            }
            let f = db::finding(pool, p.id, r.target_id.ok_or(BAD)?, vuln)
                .await
                .map_err(internal)?
                .ok_or(HIDDEN)?;
            let (ref_name, sha) = default_head(p).await?;
            Ok(Target {
                target_type: "image_scan",
                target_id: f.scan_id,
                ref_name,
                tag: false,
                sha,
                branch: Some(ai_branch(
                    &format!("cve-{}", f.scan_id),
                    &f.vulnerability_id,
                )),
                input: json!({"vulnerability_id": f.vulnerability_id}),
            })
        }
        _ => Err(BAD),
    }
}

/// The agent job's spec (stored in `ci_jobs.spec`; nothing in it is secret).
fn job_spec(kind: Kind, settings: &Settings) -> PlannedJob {
    PlannedJob {
        name: format!("ai:{}", kind.as_str()),
        stage: "ai".into(),
        stage_position: 0,
        when: When::OnSuccess,
        start_in: None,
        allow_failure: false,
        allow_failure_exit_codes: Vec::new(),
        needs: None,
        dependencies: Vec::new(),
        tags: settings.runner_tag.clone().into_iter().collect(),
        retry: RetryPolicy {
            max: 0,
            when: Vec::new(),
        },
        timeout: u64::try_from(settings.timeout_minutes * 60).ok(),
        interruptible: false,
        resource_group: None,
        environment: None,
        coverage: None,
        executor: Executor::Agent,
        node: None,
        image: None,
        services: Vec::new(),
        before_script: Vec::new(),
        script: Vec::new(),
        after_script: Vec::new(),
        variables: Vec::new(),
        artifacts: None,
        cache: Vec::new(),
    }
}

/// The task's one-job pipeline, processed so the job is pending. Runs in `conn`'s
/// transaction; the caller calls `ci::process::after` once it committed.
async fn pipeline(
    conn: &mut PgConnection,
    project: i64,
    user: i64,
    kind: Kind,
    settings: &Settings,
    t: &Target,
) -> Result<(i64, i64, crate::ci::process::Processed)> {
    let name = format!("AI {}", kind.as_str());
    let created = ci_db::insert_pipeline(
        conn,
        &ci_db::NewPipeline {
            project_id: project,
            ref_name: &t.ref_name,
            tag: t.tag,
            sha: &t.sha,
            before_sha: None,
            source: "ai",
            mr_id: None,
            schedule_id: None,
            user_id: user,
            protected: false,
            name: Some(&name),
        },
        "created",
        None,
    )
    .await
    .map_err(internal)?;
    let stages = ci_db::insert_stages(conn, created.id, &["ai".to_owned()], &[0])
        .await
        .map_err(internal)?;
    let stage = stages.first().map(|(_, id)| *id).ok_or(ERROR)?;
    let spec = job_spec(kind, settings);
    let jobs = ci_db::insert_jobs(
        conn,
        created.id,
        project,
        user,
        false,
        json!([{
            "name": spec.name, "stage_id": stage, "stage_position": 0, "when": "on_success",
            "start_in_s": null, "allow_failure": false, "needs": null, "tags": spec.tags,
            "resource_group": null, "interruptible": false, "executor_kind": "agent", "spec": spec,
        }]),
    )
    .await
    .map_err(internal)?;
    let job = jobs.first().map(|(_, id)| *id).ok_or(ERROR)?;
    ci_db::lock_pipeline(conn, created.id)
        .await
        .map_err(internal)?
        .ok_or(ERROR)?;
    let done = crate::ci::process::process_locked(conn, created.id).await?;
    Ok((created.id, job, done))
}

fn refused(r: db::Refused) -> Status {
    match r {
        db::Refused::BranchBusy | db::Refused::ChatBusy => CONFLICT,
        _ => Status::TOO_MANY_REQUESTS,
    }
}

/// Whether AI may run in the project for `user` and `kind` (no quota check).
pub(crate) fn permitted(settings: &Settings, p: &db::Project, kind: Kind) -> Result<()> {
    // AI tasks are not shown below Reporter: hidden there, refused for Reporters.
    if p.level < REPORTER {
        return Err(HIDDEN);
    }
    if p.level < DEVELOPER {
        return Err(DENIED);
    }
    if p.archived {
        return Err(CONFLICT);
    }
    if !settings.active() || !p.ai_enabled || !kind_allowed(p, kind) {
        return Err(DENIED);
    }
    Ok(())
}

pub(super) async fn throttle(pool: &PgPool, user: i64) -> Result<()> {
    let key = bigit_crypto::digest(&format!("ai-task|user|{user}"));
    let window = bigit_db::identity::throttle(
        pool,
        &format!("{key:x?}"),
        bigit_db::identity::Limit {
            max: REQUESTS_PER_HOUR,
            window_seconds: 3600,
        },
    )
    .await
    .map_err(internal)?;
    if window.allowed {
        Ok(())
    } else {
        Err(Status::TOO_MANY_REQUESTS)
    }
}

fn quota(settings: &Settings, p: &db::Project) -> db::Quota {
    db::Quota {
        project_daily: p
            .ai_daily_limit
            .map(i64::from)
            .or(settings.project_daily_limit),
        user_daily: p
            .ai_user_daily_limit
            .map(i64::from)
            .or(settings.user_daily_limit),
        instance_daily: settings.instance_daily_limit,
        project_concurrency: settings.project_concurrency,
    }
}

/// Creates the task, its pipeline and agent job inside `conn`'s transaction.
#[allow(clippy::too_many_arguments)]
pub(super) async fn insert(
    conn: &mut PgConnection,
    settings: &Settings,
    p: &db::Project,
    user: i64,
    kind: Kind,
    backend: Backend,
    r: &Request,
    origin: Origin,
    t: &Target,
    turn: Option<chat::Turn>,
) -> Result<(i64, crate::ci::process::Processed)> {
    let id = db::admit(
        conn,
        &db::NewTask {
            project_id: p.id,
            kind: kind.as_str(),
            backend: backend.as_str(),
            requested_by: user,
            trigger: origin.trigger,
            target_type: t.target_type,
            target_id: t.target_id,
            note_id: origin.note.map(|n| n.0),
            discussion_id: origin.note.map(|n| n.1),
            input: t.input.clone(),
            prompt_text: r.instructions.as_deref().filter(|s| !s.trim().is_empty()),
            branch: t.branch.as_deref(),
            retried_from_id: origin.retried_from,
            chat_id: turn.map(|t| t.chat),
            fix_of_id: turn.and_then(|t| t.fix_of),
            fix_attempt: turn.map_or(0, |t| t.fix_attempt),
            model: r.model.as_deref(),
            effort: r.effort.as_deref(),
            deploy: r.deploy,
        },
        &quota(settings, p),
    )
    .await
    .map_err(internal)?
    .map_err(refused)?;
    let (pipeline_id, job, done) = pipeline(conn, p.id, user, kind, settings, t).await?;
    db::attach(conn, id, pipeline_id, job)
        .await
        .map_err(internal)?;
    db::audit(
        conn,
        user,
        None,
        "ai.task_create",
        "project",
        Some(p.id),
        json!({"task_id": id, "kind": kind.as_str(), "backend": backend.as_str(),
            "trigger": origin.trigger, "target_type": t.target_type, "target_id": t.target_id}),
    )
    .await
    .map_err(internal)?;
    Ok((id, done))
}

/// Starts a task for `user` (API and retries). Returns the task id.
pub(crate) async fn create(
    pool: &PgPool,
    user: i64,
    project: i64,
    r: &Request,
    origin: Origin,
) -> Result<i64> {
    let kind = r.kind.ok_or(BAD)?;
    let settings = Settings::load(pool).await?;
    let p = db::project(pool, user, project)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    permitted(&settings, &p, kind)?;
    let backend = backend(&settings, &p, r.backend.as_deref())?;
    let target = resolve(pool, user, &p, kind, r).await?;
    throttle(pool, user).await?;
    let mut tx = pool.begin().await.map_err(internal)?;
    let (id, done) = insert(
        &mut tx, &settings, &p, user, kind, backend, r, origin, &target, None,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    queued(pool, id, done).await?;
    tracing::info!(task_id = id, kind = kind.as_str(), "ai task created");
    Ok(id)
}

/// After a new task was committed: its job is waiting for a runner.
pub(super) async fn queued(
    pool: &PgPool,
    id: i64,
    done: crate::ci::process::Processed,
) -> Result<()> {
    let pipeline = db::task_by_id(pool, id)
        .await
        .map_err(internal)?
        .and_then(|t| t.pipeline_id)
        .ok_or(ERROR)?;
    crate::ci::process::after(pool, pipeline, done).await;
    Ok(())
}

/// What a comment mentioning `@bigit-bot` asks for: the first word after the mention
/// selects `implement` (issues), `review` (merge requests) or `triage` (issues);
/// anything else is a question.
pub(crate) fn command(kind_of_target: &str, text: &str) -> (Kind, String) {
    let lower = text.to_ascii_lowercase();
    let rest = lower
        .find("@bigit-bot")
        .map(|at| &text[at + "@bigit-bot".len()..])
        .unwrap_or(text);
    let word: String = rest
        .trim_start()
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect::<String>()
        .to_ascii_lowercase();
    let question: String = rest.trim().chars().take(MAX_INSTRUCTIONS).collect();
    let kind = match (kind_of_target, word.as_str()) {
        ("issue", "implement") => Kind::ImplementIssue,
        ("issue", "triage") => Kind::Triage,
        ("mr", "review") => Kind::MrReview,
        _ => Kind::MentionAnswer,
    };
    let question = if question.trim().is_empty() {
        text.chars().take(MAX_INSTRUCTIONS).collect()
    } else {
        question
    };
    (kind, question)
}

/// The comment a mention came from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Comment<'a> {
    /// `issue` or `mr`.
    pub kind: &'a str,
    pub project_id: i64,
    pub target_id: i64,
    pub iid: i64,
    pub note_id: i64,
    pub discussion_id: i64,
}

/// Whether `text` mentions `@bigit-bot` outside code (a cheap check first).
pub(crate) async fn asks_bot(text: &str) -> bool {
    if !text.to_ascii_lowercase().contains("@bigit-bot") {
        return false;
    }
    crate::markdown::mentions(vec![text.to_owned()])
        .await
        .ok()
        .and_then(|mut m| m.pop())
        .is_some_and(|m| m.users.iter().any(|u| u.eq_ignore_ascii_case(BOT)))
}

/// The bot's username.
pub(crate) const BOT: &str = "bigit-bot";

/// A new comment by `actor` that mentions `@bigit-bot` was committed: start the task it
/// asks for when the actor may. Never fails the comment: refusals are logged, and a
/// quota refusal is answered with a fixed reply. The bot's own comments never trigger.
pub(crate) async fn mentioned(pool: &PgPool, c: Comment<'_>, actor: i64, text: &str) {
    match mention_task(pool, c, actor, text).await {
        Ok(Some(id)) => tracing::info!(task_id = id, "ai task created by mention"),
        Ok(None) => {}
        Err(status) => {
            tracing::info!(
                status = status.as_u16(),
                project_id = c.project_id,
                "bigit-bot mention ignored"
            );
            if status == Status::TOO_MANY_REQUESTS
                && let Err(e) = quota_reply(pool, c).await
            {
                tracing::warn!(status = e.as_u16(), "quota reply not posted");
            }
        }
    }
}

async fn quota_reply(pool: &PgPool, c: Comment<'_>) -> Result<()> {
    let bot = db::bot(pool).await.map_err(internal)?;
    let mut tx = pool.begin().await.map_err(internal)?;
    bigit_db::notes::add(
        &mut tx,
        &bigit_db::notes::Noteable {
            project_id: c.project_id,
            kind: c.kind,
            id: c.target_id,
        },
        bot,
        "The AI task limit was reached or too many AI tasks are running. Try again later.",
        bigit_db::notes::Thread::Reply(c.discussion_id),
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(())
}

async fn mention_task(
    pool: &PgPool,
    c: Comment<'_>,
    actor: i64,
    text: &str,
) -> Result<Option<i64>> {
    let bot = db::bot(pool).await.map_err(internal)?;
    if actor == bot {
        return Ok(None);
    }
    let settings = Settings::load(pool).await?;
    let p = db::project(pool, actor, c.project_id)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if !settings.active() || !p.ai_enabled {
        return Ok(None);
    }
    let (kind, question) = command(c.kind, text);
    let r = Request {
        kind: Some(kind),
        target_type: if c.kind == "mr" {
            "merge_request"
        } else {
            "issue"
        }
        .into(),
        target_id: Some(c.iid),
        instructions: Some(question),
        ..Default::default()
    };
    let origin = Origin {
        trigger: "mention",
        note: Some((c.note_id, c.discussion_id)),
        retried_from: None,
    };
    create(pool, actor, c.project_id, &r, origin)
        .await
        .map(Some)
}

/// A merge request was opened ready, or marked ready, by `actor`: review it when the
/// project enables automatic reviews. Never fails the caller.
pub(crate) async fn auto_review(pool: &PgPool, project: i64, iid: i64, actor: i64) {
    let run = async {
        let settings = Settings::load(pool).await?;
        let p = db::project(pool, actor, project)
            .await
            .map_err(internal)?
            .ok_or(HIDDEN)?;
        if !settings.active() || !p.ai_enabled || !p.ai_auto_review {
            return Ok(None);
        }
        let bot = db::bot(pool).await.map_err(internal)?;
        if actor == bot {
            return Ok(None);
        }
        permitted(&settings, &p, Kind::MrReview)?;
        let backend = backend(&settings, &p, None)?;
        let r = Request {
            kind: Some(Kind::MrReview),
            target_type: "merge_request".into(),
            target_id: Some(iid),
            ..Default::default()
        };
        let target = resolve(pool, actor, &p, Kind::MrReview, &r).await?;
        let mut tx = pool.begin().await.map_err(internal)?;
        let origin = Origin {
            trigger: "auto",
            note: None,
            retried_from: None,
        };
        let (id, done) = insert(
            &mut tx,
            &settings,
            &p,
            actor,
            Kind::MrReview,
            backend,
            &r,
            origin,
            &target,
            None,
        )
        .await?;
        tx.commit().await.map_err(internal)?;
        queued(pool, id, done).await?;
        Ok::<_, Status>(Some(id))
    };
    match run.await {
        Ok(Some(id)) => tracing::info!(task_id = id, "automatic ai review created"),
        Ok(None) => {}
        Err(status) => tracing::info!(
            status = status.as_u16(),
            project_id = project,
            "automatic ai review not started"
        ),
    }
}

/// A new task like `task` (same kind, target and request), started by `user`.
pub(crate) async fn retry(pool: &PgPool, user: i64, task: &db::Task) -> Result<i64> {
    if task.chat_id.is_some() {
        return chat::retry(pool, user, task).await;
    }
    let input = &task.input;
    let s = |k: &str| input.get(k).and_then(Value::as_str).map(str::to_owned);
    let target_id = match task.target_type.as_str() {
        "issue" | "merge_request" => input.get("iid").and_then(Value::as_i64),
        "project" => None,
        _ => Some(task.target_id),
    };
    let r = Request {
        kind: Kind::parse(&task.kind),
        target_type: task.target_type.clone(),
        target_id,
        backend: Some(task.backend.clone()),
        instructions: task.prompt_text.clone(),
        apply: input.get("apply").and_then(Value::as_bool).unwrap_or(false),
        source_branch: s("source_branch"),
        target_branch: s("target_branch"),
        from_ref: s("from_ref"),
        to_ref: s("to_ref"),
        content: s("content"),
        from: s("from"),
        vulnerability_id: s("vulnerability_id"),
        ..Default::default()
    };
    let origin = Origin {
        trigger: "api",
        note: task.note_id.zip(task.discussion_id),
        retried_from: Some(task.id),
    };
    create(pool, user, task.project_id, &r, origin).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_commands() {
        assert_eq!(
            command("issue", "@bigit-bot implement this").0,
            Kind::ImplementIssue
        );
        assert_eq!(
            command("issue", "Hey @BiGit-Bot Triage please").0,
            Kind::Triage
        );
        assert_eq!(command("mr", "@bigit-bot review").0, Kind::MrReview);
        assert_eq!(command("mr", "@bigit-bot implement").0, Kind::MentionAnswer);
        let (k, q) = command("issue", "@bigit-bot why does login fail?");
        assert_eq!(k, Kind::MentionAnswer);
        assert_eq!(q, "why does login fail?");
        let (_, q) = command("issue", "@bigit-bot");
        assert_eq!(q, "@bigit-bot");
    }

    #[test]
    fn branch_names() {
        assert_eq!(
            ai_branch("issue-7", "Fix the Login page!"),
            "ai/issue-7-fix-the-login-page"
        );
        assert_eq!(ai_branch("issue-7", "日本語"), "ai/issue-7");
        assert!(rules::valid_branch(&ai_branch("cve-3", "CVE-2024-1234")));
    }
}

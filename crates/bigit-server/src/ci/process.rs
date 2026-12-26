//! Pipeline processing and job actions.
//!
//! Every change runs in one transaction holding the pipeline row lock: load the current
//! jobs, let `bigit_ci::process` compute transitions and statuses, persist them. Work that
//! must not hold the lock (waking runners, commit status, merge-when-pipeline-succeeds,
//! failure email) runs after commit.
use super::*;
use bigit_ci::{
    FailureReason, JobState, PlannedJob, Status as CiStatus, When,
    process::{self as engine, AutoCancelMode, Transition},
};
use bigit_db::PgConnection;

fn state(row: &db::JobRow) -> Result<JobState> {
    Ok(JobState {
        id: row.id,
        name: row.name.clone(),
        stage_position: u32::try_from(row.stage_position).map_err(|_| ERROR)?,
        status: CiStatus::parse(&row.status).ok_or(ERROR)?,
        allow_failure: row.allow_failure,
        when: serde_json::from_value::<When>(serde_json::Value::String(row.when_.clone()))
            .map_err(internal)?,
        needs: row.needs.clone(),
        start_in: row.start_in_s.and_then(|s| u64::try_from(s).ok()),
        interruptible: row.interruptible,
    })
}

async fn states(conn: &mut PgConnection, pipeline: i64) -> Result<Vec<JobState>> {
    db::current_jobs(conn, pipeline)
        .await
        .map_err(internal)?
        .iter()
        .map(state)
        .collect()
}

/// Persists transitions; running jobs asked to cancel stay running until their runner
/// reports (after_script still runs), everything else changes at once.
/// Writes engine transitions. A running job the engine cancels is only asked to stop: it
/// stays `running` until its runner reports (after `after_script`).
async fn persist(conn: &mut PgConnection, transitions: &[Transition]) -> Result<()> {
    persist_with(conn, transitions, false).await
}

/// `reported`: the transitions are the runner's final word and are written as they are.
async fn persist_with(
    conn: &mut PgConnection,
    transitions: &[Transition],
    reported: bool,
) -> Result<()> {
    let mut ids = Vec::new();
    let mut statuses = Vec::new();
    let mut run_in = Vec::new();
    for t in transitions {
        if !reported && t.from == CiStatus::Running && t.to == CiStatus::Canceled {
            db::request_cancel(conn, t.id, "canceled")
                .await
                .map_err(internal)?;
            continue;
        }
        ids.push(t.id);
        statuses.push(t.to.as_str().to_owned());
        run_in.push(t.run_in.map(|s| i64::try_from(s).unwrap_or(i64::MAX)));
    }
    if !ids.is_empty() {
        db::apply(conn, &ids, &statuses, &run_in)
            .await
            .map_err(internal)?;
        for (id, s) in ids.iter().zip(&statuses) {
            if matches!(s.as_str(), "canceled" | "skipped" | "failed" | "success") {
                db::release(conn, *id).await.map_err(internal)?;
            }
        }
    }
    Ok(())
}

/// What processing did, for the post-commit effects.
#[derive(Default)]
pub(crate) struct Processed {
    queued: bool,
    /// A job started to wait for a person.
    manual: bool,
    old: String,
    new: String,
}

/// Processes a locked pipeline inside `conn`'s transaction.
pub(crate) async fn process_locked(conn: &mut PgConnection, pipeline: i64) -> Result<Processed> {
    let jobs = states(conn, pipeline).await?;
    let result = engine::process(&jobs);
    persist(conn, &result.transitions).await?;
    let positions: Vec<i32> = result
        .stages
        .iter()
        .map(|(p, _, _)| i32::try_from(*p).unwrap_or(i32::MAX))
        .collect();
    let stage_statuses: Vec<String> = result
        .stages
        .iter()
        .map(|(_, s, _)| s.as_str().to_owned())
        .collect();
    let stage_warnings: Vec<bool> = result.stages.iter().map(|(_, _, w)| *w).collect();
    db::set_stages(conn, pipeline, &positions, &stage_statuses, &stage_warnings)
        .await
        .map_err(internal)?;
    let new = result.pipeline.as_str().to_owned();
    let old = db::set_pipeline_status(conn, pipeline, &new, result.warnings)
        .await
        .map_err(internal)?;
    Ok(Processed {
        queued: result.transitions.iter().any(|t| t.to == CiStatus::Pending),
        manual: result.transitions.iter().any(|t| t.to == CiStatus::Manual),
        old,
        new,
    })
}

/// Runs after the transaction committed.
pub(crate) async fn after(pool: &PgPool, pipeline: i64, done: Processed) {
    if done.queued {
        super::runner::wake();
    }
    if done.manual {
        // Maybe a commit of an AI chat that is to be deployed.
        tokio::spawn(crate::ai::chat::deploy_task(pool.clone(), pipeline));
    }
    let completed = CiStatus::parse(&done.new).is_some_and(CiStatus::is_completed);
    if completed && done.old != done.new {
        tokio::spawn(finished_task(pool.clone(), pipeline));
    }
}

/// Processes a pipeline in its own transaction.
pub(crate) async fn process(pool: &PgPool, pipeline: i64) -> Result<()> {
    let mut tx = pool.begin().await.map_err(internal)?;
    if db::lock_pipeline(&mut tx, pipeline)
        .await
        .map_err(internal)?
        .is_none()
    {
        return Ok(());
    }
    let done = process_locked(&mut tx, pipeline).await?;
    tx.commit().await.map_err(internal)?;
    after(pool, pipeline, done).await;
    Ok(())
}

fn action_error(e: engine::ActionError) -> Status {
    match e {
        engine::ActionError::UnknownJob => HIDDEN,
        engine::ActionError::InvalidStatus { .. } => CONFLICT,
    }
}

/// UI and API actions on a pipeline or job, under the pipeline lock.
pub(crate) enum Action {
    RetryJob(i64),
    PlayJob(i64),
    CancelJob(i64),
    RetryPipeline,
    CancelPipeline,
}

/// Runs an action as `user`; returns the id of the job the action produced (the retry
/// clone, or the job itself).
pub(crate) async fn act(
    pool: &PgPool,
    pipeline: i64,
    user: i64,
    action: Action,
) -> Result<Option<i64>> {
    let mut tx = pool.begin().await.map_err(internal)?;
    db::lock_pipeline(&mut tx, pipeline)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let jobs = states(&mut tx, pipeline).await?;
    let mut produced = None;
    let mut play_after = None;
    match action {
        Action::RetryJob(id) => {
            let effect = engine::retry_job(&jobs, id).map_err(action_error)?;
            let new = db::clone_job(&mut tx, id, user, false)
                .await
                .map_err(internal)?;
            db::reset(&mut tx, &effect.reset_to_created)
                .await
                .map_err(internal)?;
            if effect.play_after_processing {
                play_after = Some(new);
            }
            produced = Some(new);
        }
        Action::PlayJob(id) => {
            let effect = engine::play_job(&jobs, id).map_err(action_error)?;
            persist(&mut tx, &[effect.transition]).await?;
            db::reset(&mut tx, &effect.reset_to_created)
                .await
                .map_err(internal)?;
            db::set_job_user(&mut tx, id, user)
                .await
                .map_err(internal)?;
            produced = Some(id);
        }
        Action::CancelJob(id) => {
            let t = engine::cancel_job(&jobs, id).map_err(action_error)?;
            persist(&mut tx, &[t]).await?;
            produced = Some(id);
        }
        Action::RetryPipeline => {
            let effect = engine::retry_pipeline(&jobs).ok_or(CONFLICT)?;
            for id in effect.clone {
                db::clone_job(&mut tx, id, user, false)
                    .await
                    .map_err(internal)?;
            }
            db::reset(&mut tx, &effect.reset_to_created)
                .await
                .map_err(internal)?;
        }
        Action::CancelPipeline => {
            persist(&mut tx, &engine::cancel_pipeline(&jobs)).await?;
        }
    }
    let mut done = process_locked(&mut tx, pipeline).await?;
    if let Some(id) = play_after {
        let jobs = states(&mut tx, pipeline).await?;
        if let Ok(effect) = engine::play_job(&jobs, id) {
            persist(&mut tx, &[effect.transition]).await?;
            let again = process_locked(&mut tx, pipeline).await?;
            done = Processed {
                queued: true,
                manual: done.manual || again.manual,
                old: done.old,
                new: again.new,
            };
        }
    }
    tx.commit().await.map_err(internal)?;
    after(pool, pipeline, done).await;
    Ok(produced)
}

/// Auto-cancels older pipelines of the ref (GitLab's "auto-cancel redundant pipelines",
/// conservative mode: only pipelines whose started jobs are all interruptible).
pub(crate) async fn auto_cancel(pool: &PgPool, project: i64, ref_name: &str, newer: i64) {
    let ids = match db::superseded(pool, project, ref_name, newer).await {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!(error = %e, "auto-cancel lookup failed");
            return;
        }
    };
    for id in ids {
        let run = async {
            let mut tx = pool.begin().await.map_err(internal)?;
            db::lock_pipeline(&mut tx, id)
                .await
                .map_err(internal)?
                .ok_or(HIDDEN)?;
            let jobs = states(&mut tx, id).await?;
            let transitions = engine::auto_cancel_superseded(&jobs, AutoCancelMode::Conservative);
            persist(&mut tx, &transitions).await?;
            let done = process_locked(&mut tx, id).await?;
            tx.commit().await.map_err(internal)?;
            after(pool, id, done).await;
            Ok::<_, Status>(())
        };
        if let Err(status) = run.await {
            tracing::warn!(
                pipeline = id,
                status = status.as_u16(),
                "auto-cancel failed"
            );
        }
    }
}

/// The final state a runner reported, or the timeout task decided.
pub(crate) struct Final<'a> {
    pub(crate) state: &'a str,
    pub(crate) failure_reason: Option<FailureReason>,
    pub(crate) exit_code: Option<i32>,
    pub(crate) checksum: Option<&'a str>,
}

/// Finishes a running job and processes its pipeline. Returns the job's resulting status
/// (also when it had already finished). A job whose cancel was requested ends `canceled`;
/// one that timed out ends `failed` with `stuck_or_timeout_failure`.
pub(crate) async fn finish_job(pool: &PgPool, job: i64, f: Final<'_>) -> Result<String> {
    let pipeline = db::job_pipeline(pool, job)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let mut tx = pool.begin().await.map_err(internal)?;
    db::lock_pipeline(&mut tx, pipeline)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let row = db::job_for_update(&mut tx, job)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if row.status != "running" {
        return Ok(row.status);
    }
    let spec: PlannedJob = serde_json::from_value(row.spec.clone()).map_err(internal)?;
    let (status, reason) = match (row.cancel_reason.as_deref(), f.state) {
        (Some("canceled"), _) | (None, "canceled") => (CiStatus::Canceled, None),
        (Some(_), _) => (CiStatus::Failed, Some(FailureReason::StuckOrTimeoutFailure)),
        (None, "success") => (CiStatus::Success, None),
        (None, _) => (
            CiStatus::Failed,
            Some(f.failure_reason.unwrap_or(FailureReason::ScriptFailure)),
        ),
    };
    let allowed =
        status == CiStatus::Failed && (row.allow_failure || spec.failure_allowed(f.exit_code));
    db::set_result(
        &mut tx,
        job,
        reason.map(FailureReason::as_str),
        f.exit_code,
        allowed || row.allow_failure,
        f.checksum,
    )
    .await
    .map_err(internal)?;
    persist_with(
        &mut tx,
        &[Transition {
            id: job,
            from: CiStatus::Running,
            to: status,
            run_in: None,
        }],
        true,
    )
    .await?;
    if let (CiStatus::Failed, Some(r), false) = (status, reason, allowed) {
        let tries = u8::try_from(row.auto_retries).unwrap_or(u8::MAX);
        if engine::should_auto_retry(&spec.retry, tries, r) {
            let user = row.user_id.ok_or(ERROR)?;
            db::clone_job(&mut tx, job, user, true)
                .await
                .map_err(internal)?;
        }
    }
    let done = process_locked(&mut tx, pipeline).await?;
    tx.commit().await.map_err(internal)?;
    if let Some(pattern) = spec.coverage.filter(|_| status != CiStatus::Canceled) {
        record_coverage(pool, job, pattern).await;
    }
    after(pool, pipeline, done).await;
    Ok(status.as_str().to_owned())
}

/// Removes ANSI escape sequences (colors, cursor moves) from a log.
pub(crate) fn strip_ansi(log: &str) -> String {
    let mut out = String::with_capacity(log.len());
    let mut chars = log.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else {
            chars.next();
        }
    }
    out
}

/// GitLab's coverage parsing: the last match of the job's `coverage` regex in its log
/// (ANSI sequences removed); the first number of its first capture group, or of the whole
/// match. Values outside 0–100 are ignored.
pub(crate) fn coverage_of(pattern: &str, log: &str) -> Option<f64> {
    let p = bigit_ci::expr::Pattern::parse_literal(pattern).ok()?;
    let log = strip_ansi(log);
    let caps = p.regex().captures_iter(&log).last()?;
    let text = caps.get(1).or_else(|| caps.get(0))?.as_str();
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let number: String = text[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let value: f64 = number.trim_end_matches('.').parse().ok()?;
    (0.0..=100.0).contains(&value).then_some(value)
}

async fn record_coverage(pool: &PgPool, job: i64, pattern: String) {
    let log = match bigit_db::ci::files::trace(pool, job, 0, super::runner::TRACE_CAP).await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(error = %e, "coverage: trace unreadable");
            return;
        }
    };
    let found =
        tokio::task::spawn_blocking(move || coverage_of(&pattern, &String::from_utf8_lossy(&log)))
            .await
            .ok()
            .flatten();
    if let Some(value) = found
        && let Err(e) = db::set_coverage(pool, job, value).await
    {
        tracing::warn!(error = %e, "coverage not recorded");
    }
}

// ---------------------------------------------------------------------------------------
// When a pipeline finishes.

/// Boxed with an explicit `Send` type: merging re-enters push handling, which creates
/// pipelines, which can finish pipelines.
pub(crate) fn finished_task(
    pool: PgPool,
    pipeline: i64,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move { finished(&pool, pipeline).await })
}

/// GitLab's pipeline emails: `failed` for every failed pipeline, `fixed` when a pipeline
/// succeeds after the previous finished pipeline of the same ref (and merge request)
/// failed. The recipient is the user who started the pipeline; the worker re-checks the
/// account, access, notification level and pipeline status when it sends.
async fn pipeline_email(pool: &PgPool, pipeline: i64, row: &db::Basics) -> Result<()> {
    let Some(user) = row.user_id else {
        return Ok(());
    };
    let status = match row.status.as_str() {
        "failed" => "failed",
        "success" => {
            let previous =
                db::previous_finished(pool, row.project_id, &row.ref_name, row.mr_id, pipeline)
                    .await
                    .map_err(internal)?;
            if previous.as_deref() != Some("failed") {
                return Ok(());
            }
            "fixed"
        }
        _ => return Ok(()),
    };
    bigit_db::enqueue(
        pool,
        "send_email",
        serde_json::json!({"event": "pipeline", "status": status, "pipeline_id": pipeline, "user_id": user}),
    )
    .await
    .map_err(internal)?;
    Ok(())
}

/// The work done once a pipeline reaches a final status (including a pipeline that failed
/// at creation because of its configuration, and a skipped one): BGit's commit status,
/// the pipeline email and "merge when pipeline succeeds". Merge request widgets learn
/// about the change from the `mr:<id>:pipelines` event written by the database.
pub(crate) async fn finished(pool: &PgPool, pipeline: i64) {
    // An AI pipeline has no commit status, email or merge; its task ends instead.
    if crate::ai::pipeline_finished(pool, pipeline).await {
        return;
    }
    let row = match db::pipeline_basics(pool, pipeline).await {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(error = %e, "finished pipeline lookup failed");
            return;
        }
    };
    let status = bigit_db::ci::settings::NewStatus {
        sha: &row.sha,
        ref_name: &row.ref_name,
        name: "bigit-ci",
        status: &row.status,
        description: None,
        target_url: None,
        pipeline_id: Some(pipeline),
        user_id: row.user_id,
    };
    if let Err(e) = bigit_db::ci::settings::upsert_status(pool, row.project_id, &status).await {
        tracing::warn!(error = %e, "commit status not recorded");
    }
    if let Err(status) = pipeline_email(pool, pipeline, &row).await {
        tracing::warn!(status = status.as_u16(), "pipeline email not queued");
    }
    let built = bigit_db::todos::Pipeline {
        project_id: row.project_id,
        sha: &row.sha,
        ref_name: &row.ref_name,
        mr_id: row.mr_id,
    };
    let todos = match row.status.as_str() {
        "failed" => bigit_db::todos::build_failed(pool, &built).await,
        "success" => bigit_db::todos::build_fixed(pool, &built).await,
        _ => Ok(()),
    };
    if let Err(e) = todos {
        tracing::warn!(error = %e, "pipeline to-dos not updated");
    }
    // A commit from an AI chat: a failure starts the chat's next repair.
    if row.mr_id.is_none() {
        crate::ai::chat::pipeline_finished(pool, row.project_id, &row.sha).await;
    }
    // Merge requests waiting for this commit's pipeline.
    let waiting = match db::auto_merge_waiting(pool, row.project_id, &row.sha).await {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!(error = %e, "auto-merge lookup failed");
            return;
        }
    };
    if waiting.is_empty() {
        return;
    }
    let allow_skipped = match db::project(pool, row.project_id).await {
        Ok(p) => p.is_some_and(|p| p.allow_merge_on_skipped_pipeline),
        Err(e) => {
            tracing::warn!(error = %e, "auto-merge project lookup failed");
            return;
        }
    };
    let passes = bigit_core::merge_requests::pipeline_passes(&row.status, allow_skipped);
    for (mr, iid, user) in waiting {
        if passes {
            match crate::merge_requests::merge::merge_as(pool, user, row.project_id, iid, &row.sha)
                .await
            {
                Ok(()) => {}
                Err(status) => {
                    tracing::info!(
                        mr,
                        status = status.as_u16(),
                        "merge when pipeline succeeds failed"
                    );
                    cancel_auto_merge(pool, mr, user, "merge_failed").await;
                }
            }
        } else {
            cancel_auto_merge(pool, mr, user, "pipeline_failed").await;
        }
    }
}

/// Cancels "merge when pipeline succeeds" with a system note and an audit event.
pub(crate) async fn cancel_auto_merge(pool: &PgPool, mr: i64, actor: i64, reason: &str) {
    let run = async {
        let mut tx = pool.begin().await?;
        let Some((project, _)) = db::cancel_auto_merge(&mut tx, mr).await? else {
            return Ok(());
        };
        let body = match reason {
            "canceled_by_push" => "canceled the automatic merge because new commits were pushed",
            "pipeline_failed" => {
                "canceled the automatic merge because the pipeline did not succeed"
            }
            "merge_failed" => {
                "canceled the automatic merge because the merge request could not be merged"
            }
            _ => "canceled the automatic merge",
        };
        bigit_db::notes::system(
            &mut tx,
            &bigit_db::notes::Noteable {
                project_id: project,
                kind: "mr",
                id: mr,
            },
            actor,
            "merge_when_pipeline_succeeds",
            body,
        )
        .await?;
        if reason == "merge_failed" {
            bigit_db::todos::unmergeable(&mut tx, mr, actor).await?;
        }
        db::audit(
            &mut tx,
            actor,
            "merge_request.auto_merge_cancel",
            "project",
            project,
            serde_json::json!({"merge_request_id": mr, "reason": reason}),
        )
        .await?;
        tx.commit().await
    };
    if let Err(e) = run.await {
        tracing::warn!(error = %e, "auto-merge cancel failed");
    }
}

/// Facts for the merge request "pipeline must succeed" check: `(required, succeeded)`.
pub(crate) async fn merge_facts(
    pool: &PgPool,
    project: i64,
    mr: i64,
    source_branch: &str,
    head_sha: &str,
) -> Result<(bool, bool)> {
    let Some(p) = db::project(pool, project).await.map_err(internal)? else {
        return Ok((false, false));
    };
    if !p.only_merge_if_pipeline_succeeds {
        return Ok((false, true));
    }
    let latest = db::latest_for_sha(pool, project, head_sha, source_branch, mr)
        .await
        .map_err(internal)?;
    Ok((
        true,
        latest.is_some_and(|(_, s)| {
            bigit_core::merge_requests::pipeline_passes(&s, p.allow_merge_on_skipped_pipeline)
        }),
    ))
}

/// Fails a job that no runner picked up (`stuck_or_timeout_failure`).
pub(crate) async fn fail_pending(pool: &PgPool, job: i64, pipeline: i64) -> Result<()> {
    let mut tx = pool.begin().await.map_err(internal)?;
    db::lock_pipeline(&mut tx, pipeline)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let row = db::job_for_update(&mut tx, job)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    if row.status != "pending" {
        return Ok(());
    }
    db::set_result(
        &mut tx,
        job,
        Some(FailureReason::StuckOrTimeoutFailure.as_str()),
        None,
        row.allow_failure,
        None,
    )
    .await
    .map_err(internal)?;
    persist(
        &mut tx,
        &[Transition {
            id: job,
            from: CiStatus::Pending,
            to: CiStatus::Failed,
            run_in: None,
        }],
    )
    .await?;
    let done = process_locked(&mut tx, pipeline).await?;
    tx.commit().await.map_err(internal)?;
    after(pool, pipeline, done).await;
    Ok(())
}

#[cfg(test)]
mod coverage_tests {
    use super::coverage_of;

    #[test]
    fn coverage_is_the_last_match() {
        let log = "Coverage: 10%\nlines......: \u{1b}[32m87.50%\u{1b}[0m\nTOTAL 1 2 3 91.2%\n";
        assert_eq!(coverage_of(r"/TOTAL.+ (\d+\.\d+)%/", log), Some(91.2));
        assert_eq!(coverage_of(r"/lines\.+: (\d+\.\d+)%/", log), Some(87.5));
        assert_eq!(coverage_of(r"/Coverage: \d+%/", log), Some(10.0));
        assert_eq!(coverage_of(r"/nothing (\d+)/", log), None);
        assert_eq!(coverage_of(r"/Coverage: (\d+)/", "Coverage: 250"), None);
        assert_eq!(coverage_of("not a literal", log), None);
    }
}

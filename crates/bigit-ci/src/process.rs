//! The job state machine (pure functions the scheduler calls).
//!
//! This ports GitLab CE's `Ci::PipelineProcessing::AtomicProcessingService`,
//! `Ci::ProcessBuildService`, `Ci::ResetSkippedJobsService`, the retry/play/cancel services,
//! auto-cancel of redundant pipelines and resource-group gating. The server loads the
//! *current* jobs of a pipeline (retried clones replace their originals), calls these
//! functions and persists the returned transitions in one transaction.

use std::collections::{HashMap, HashSet};

use thiserror::Error;

use crate::config::{RetryPolicy, When};
use crate::plan::PlannedJob;
use crate::status::{FailureReason, Status, compose};

/// Database id of a job.
pub type JobId = i64;

/// The scheduling-relevant state of one job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobState {
    /// Job id.
    pub id: JobId,
    /// Job name (unique among current jobs of the pipeline).
    pub name: String,
    /// Stage position.
    pub stage_position: u32,
    /// Current status.
    pub status: Status,
    /// Failure allowed (already resolved for `exit_codes`).
    pub allow_failure: bool,
    /// `when`.
    pub when: When,
    /// `needs` job names (`None`: stage scheduling; `Some([])`: no prerequisites).
    pub needs: Option<Vec<String>>,
    /// `start_in` seconds for delayed jobs.
    pub start_in: Option<u64>,
    /// `interruptible`.
    pub interruptible: bool,
}

impl JobState {
    /// Builds the state of a freshly planned job.
    pub fn from_planned(id: JobId, job: &PlannedJob, status: Status) -> Self {
        JobState {
            id,
            name: job.name.clone(),
            stage_position: job.stage_position,
            status,
            allow_failure: job.allow_failure,
            when: job.when,
            needs: job
                .needs
                .as_ref()
                .map(|n| n.iter().map(|x| x.job.clone()).collect()),
            start_in: job.start_in,
            interruptible: job.interruptible,
        }
    }
}

/// A status change to persist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    /// Job id.
    pub id: JobId,
    /// Previous status.
    pub from: Status,
    /// New status.
    pub to: Status,
    /// For `scheduled`: run after this many seconds.
    pub run_in: Option<u64>,
}

/// The result of processing a pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessResult {
    /// Job status changes, in processing order.
    pub transitions: Vec<Transition>,
    /// Status of every stage that has jobs, by position, and whether an allowed
    /// failure happened in it (GitLab's stage "passed with warnings").
    pub stages: Vec<(u32, Status, bool)>,
    /// The pipeline status.
    pub pipeline: Status,
    /// Whether an allowed failure happened ("passed with warnings").
    pub warnings: bool,
}

fn valid_previous(when: When, dag: bool) -> &'static [Status] {
    match when {
        When::OnSuccess | When::Manual | When::Delayed => {
            if dag {
                &[Status::Success]
            } else {
                &[Status::Success, Status::Skipped]
            }
        }
        When::OnFailure => &[Status::Failed],
        When::Always => &[Status::Success, Status::Failed, Status::Skipped],
        When::Never => &[],
    }
}

/// Orders the created jobs of one stage so that a job comes after the jobs it needs
/// (GitLab's `YamlProcessor::Dag.order`); jobs in a cycle keep their order.
fn dag_order(indices: &[usize], jobs: &[JobState]) -> Vec<usize> {
    let in_stage: HashMap<&str, usize> = indices
        .iter()
        .map(|&i| (jobs[i].name.as_str(), i))
        .collect();
    let mut out = Vec::with_capacity(indices.len());
    let mut state: HashMap<usize, u8> = HashMap::new(); // 1 = visiting, 2 = done
    fn visit(
        i: usize,
        jobs: &[JobState],
        in_stage: &HashMap<&str, usize>,
        state: &mut HashMap<usize, u8>,
        out: &mut Vec<usize>,
        depth: usize,
    ) {
        if state.contains_key(&i) || depth > jobs.len() {
            return;
        }
        state.insert(i, 1);
        for n in jobs[i].needs.iter().flatten() {
            if let Some(&j) = in_stage.get(n.as_str()) {
                visit(j, jobs, in_stage, state, out, depth + 1);
            }
        }
        state.insert(i, 2);
        out.push(i);
    }
    for &i in indices {
        visit(i, jobs, &in_stage, &mut state, &mut out, 0);
    }
    out
}

/// Advances `created` jobs and recomputes stage and pipeline statuses.
///
/// A `created` job is processed once its prerequisites are complete: its `needs`
/// (DAG) or every job in earlier stages. It then becomes `pending`, `manual` or `scheduled`
/// when its `when` accepts the prerequisites' status, and `skipped` otherwise.
pub fn process(jobs: &[JobState]) -> ProcessResult {
    let mut status: Vec<Status> = jobs.iter().map(|j| j.status).collect();
    let by_name: HashMap<&str, usize> = jobs
        .iter()
        .enumerate()
        .map(|(i, j)| (j.name.as_str(), i))
        .collect();
    let mut positions: Vec<u32> = jobs.iter().map(|j| j.stage_position).collect();
    positions.sort_unstable();
    positions.dedup();
    let mut transitions = Vec::new();

    for &pos in &positions {
        let created: Vec<usize> = (0..jobs.len())
            .filter(|&i| jobs[i].stage_position == pos && status[i] == Status::Created)
            .collect();
        if created.is_empty() {
            continue;
        }
        let prior = compose(
            (0..jobs.len())
                .filter(|&i| jobs[i].stage_position < pos)
                .map(|i| (status[i], jobs[i].allow_failure)),
            false,
        )
        .status
        .unwrap_or(Status::Success);
        for idx in dag_order(&created, jobs) {
            let job = &jobs[idx];
            let (previous, dag) = match &job.needs {
                Some(needs) => (
                    compose(
                        needs
                            .iter()
                            .filter_map(|n| by_name.get(n.as_str()))
                            .map(|&i| (status[i], jobs[i].allow_failure)),
                        true,
                    )
                    .status
                    .unwrap_or(Status::Success),
                    true,
                ),
                None => (prior, false),
            };
            if !previous.is_completed() {
                continue;
            }
            let (to, run_in) = if valid_previous(job.when, dag).contains(&previous) {
                match job.when {
                    When::Delayed => (Status::Scheduled, job.start_in),
                    When::Manual => (Status::Manual, None),
                    _ => (Status::Pending, None),
                }
            } else {
                (Status::Skipped, None)
            };
            status[idx] = to;
            transitions.push(Transition {
                id: job.id,
                from: Status::Created,
                to,
                run_in,
            });
        }
    }

    let stages = positions
        .iter()
        .map(|&pos| {
            let st = compose(
                (0..jobs.len())
                    .filter(|&i| jobs[i].stage_position == pos)
                    .map(|i| (status[i], jobs[i].allow_failure)),
                false,
            );
            (pos, st.status.unwrap_or(Status::Success), st.warnings)
        })
        .collect();
    let all = compose(
        (0..jobs.len()).map(|i| (status[i], jobs[i].allow_failure)),
        false,
    );
    ProcessResult {
        transitions,
        stages,
        pipeline: all.status.unwrap_or(Status::Success),
        warnings: all.warnings,
    }
}

/// Why an action is not possible.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ActionError {
    /// No job with that id.
    #[error("job not found")]
    UnknownJob,
    /// The job's status does not allow the action.
    #[error("the job cannot be {action} while it is {status}")]
    InvalidStatus {
        /// The attempted action.
        action: &'static str,
        /// The job's status.
        status: Status,
    },
}

fn find(jobs: &[JobState], id: JobId) -> Result<&JobState, ActionError> {
    jobs.iter()
        .find(|j| j.id == id)
        .ok_or(ActionError::UnknownJob)
}

/// Skipped jobs that depend on any job in `ids`: every job in a later stage than the
/// earliest of them, plus everything that (transitively) `needs` them
/// (GitLab's `ResetSkippedJobsService`). These go back to `created`.
pub fn skipped_dependents(jobs: &[JobState], ids: &[JobId]) -> Vec<JobId> {
    let roots: Vec<&JobState> = jobs.iter().filter(|j| ids.contains(&j.id)).collect();
    let Some(min_stage) = roots.iter().map(|j| j.stage_position).min() else {
        return Vec::new();
    };
    let mut names: HashSet<&str> = roots.iter().map(|j| j.name.as_str()).collect();
    let mut dag_dependents: HashSet<JobId> = HashSet::new();
    loop {
        let mut grew = false;
        for j in jobs {
            if names.contains(j.name.as_str()) {
                continue;
            }
            if j.needs.iter().flatten().any(|n| names.contains(n.as_str())) {
                names.insert(&j.name);
                dag_dependents.insert(j.id);
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    jobs.iter()
        .filter(|j| !ids.contains(&j.id))
        .filter(|j| j.stage_position > min_stage || dag_dependents.contains(&j.id))
        .filter(|j| j.status == Status::Skipped)
        .map(|j| j.id)
        .collect()
}

/// The effect of retrying a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetryJobEffect {
    /// Clone this job (the clone starts `created`; mark the original as retried).
    pub clone_of: JobId,
    /// Reset these skipped dependents to `created`.
    pub reset_to_created: Vec<JobId>,
    /// The job is manual: after processing, play the clone at once (GitLab enqueues a
    /// retried manual job immediately).
    pub play_after_processing: bool,
}

/// Retries a finished job (`success`, `failed` or `canceled`).
pub fn retry_job(jobs: &[JobState], id: JobId) -> Result<RetryJobEffect, ActionError> {
    let job = find(jobs, id)?;
    if !matches!(
        job.status,
        Status::Success | Status::Failed | Status::Canceled
    ) {
        return Err(ActionError::InvalidStatus {
            action: "retried",
            status: job.status,
        });
    }
    Ok(RetryJobEffect {
        clone_of: id,
        reset_to_created: skipped_dependents(jobs, &[id]),
        play_after_processing: job.when == When::Manual,
    })
}

/// The effect of playing a manual (or running a scheduled) job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayEffect {
    /// The job's new status (`pending`).
    pub transition: Transition,
    /// Reset these skipped dependents to `created`.
    pub reset_to_created: Vec<JobId>,
}

/// Plays a `manual` job, or starts a `scheduled` job now.
pub fn play_job(jobs: &[JobState], id: JobId) -> Result<PlayEffect, ActionError> {
    let job = find(jobs, id)?;
    if !matches!(job.status, Status::Manual | Status::Scheduled) {
        return Err(ActionError::InvalidStatus {
            action: "played",
            status: job.status,
        });
    }
    Ok(PlayEffect {
        transition: Transition {
            id,
            from: job.status,
            to: Status::Pending,
            run_in: None,
        },
        reset_to_created: skipped_dependents(jobs, &[id]),
    })
}

/// Cancels one job. Running jobs become `canceled` too; the server reports
/// `Job-Status: canceled` to the runner on its next trace update.
pub fn cancel_job(jobs: &[JobState], id: JobId) -> Result<Transition, ActionError> {
    let job = find(jobs, id)?;
    if !job.status.is_cancelable() {
        return Err(ActionError::InvalidStatus {
            action: "canceled",
            status: job.status,
        });
    }
    Ok(Transition {
        id,
        from: job.status,
        to: Status::Canceled,
        run_in: None,
    })
}

/// Cancels every cancelable job of a pipeline.
pub fn cancel_pipeline(jobs: &[JobState]) -> Vec<Transition> {
    jobs.iter()
        .filter(|j| j.status.is_cancelable())
        .map(|j| Transition {
            id: j.id,
            from: j.status,
            to: Status::Canceled,
            run_in: None,
        })
        .collect()
}

/// The effect of retrying a pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetryPipelineEffect {
    /// Clone these failed or canceled jobs.
    pub clone: Vec<JobId>,
    /// Reset these skipped jobs to `created`.
    pub reset_to_created: Vec<JobId>,
}

/// Retries a pipeline: every failed or canceled job is cloned and every skipped job goes
/// back to `created` (GitLab's `RetryPipelineService`). `None` when nothing is retryable.
pub fn retry_pipeline(jobs: &[JobState]) -> Option<RetryPipelineEffect> {
    let clone: Vec<JobId> = jobs
        .iter()
        .filter(|j| matches!(j.status, Status::Failed | Status::Canceled))
        .map(|j| j.id)
        .collect();
    if clone.is_empty() {
        return None;
    }
    Some(RetryPipelineEffect {
        clone,
        reset_to_created: jobs
            .iter()
            .filter(|j| j.status == Status::Skipped)
            .map(|j| j.id)
            .collect(),
    })
}

/// Whether a failed job is retried automatically.
///
/// `retries_so_far` counts earlier automatic retries of this job. The default `when` is
/// `always`.
pub fn should_auto_retry(policy: &RetryPolicy, retries_so_far: u8, reason: FailureReason) -> bool {
    retries_so_far < policy.max && policy.when.iter().any(|w| w.covers(reason))
}

/// How a newer pipeline on the same ref cancels an older one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AutoCancelMode {
    /// GitLab's default: cancel the whole older pipeline unless a non-interruptible job
    /// already started.
    #[default]
    Conservative,
    /// Cancel only the interruptible jobs of the older pipeline.
    Interruptible,
}

/// Jobs of a superseded pipeline to cancel when a newer pipeline starts on the same ref.
pub fn auto_cancel_superseded(jobs: &[JobState], mode: AutoCancelMode) -> Vec<Transition> {
    match mode {
        AutoCancelMode::Conservative => {
            if jobs
                .iter()
                .any(|j| j.status.is_started() && !j.interruptible)
            {
                return Vec::new();
            }
            cancel_pipeline(jobs)
        }
        AutoCancelMode::Interruptible => jobs
            .iter()
            .filter(|j| j.interruptible && j.status.is_cancelable())
            .map(|j| Transition {
                id: j.id,
                from: j.status,
                to: Status::Canceled,
                run_in: None,
            })
            .collect(),
    }
}

/// Resource-group gating: one running job per group (CI_SPEC §2 `resource_group`).
///
/// `busy` lists the groups that currently hold a running (or already assigned) job;
/// `candidates` are pending jobs in queue order with their group. Returns the candidates
/// that may start now.
pub fn admit_resource_groups<'a, B>(busy: B, candidates: &[(JobId, Option<&str>)]) -> Vec<JobId>
where
    B: IntoIterator<Item = &'a str>,
{
    let mut taken: HashSet<&str> = busy.into_iter().collect();
    let mut out = Vec::with_capacity(candidates.len());
    for &(id, group) in candidates {
        match group {
            None => out.push(id),
            Some(g) => {
                if taken.insert(g) {
                    out.push(id);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RetryWhen;
    use Status::*;

    fn j(id: JobId, name: &str, stage: u32) -> JobState {
        JobState {
            id,
            name: name.into(),
            stage_position: stage,
            status: Created,
            allow_failure: false,
            when: When::OnSuccess,
            needs: None,
            start_in: None,
            interruptible: false,
        }
    }

    fn apply(jobs: &mut [JobState], r: &ProcessResult) {
        for t in &r.transitions {
            jobs.iter_mut().find(|j| j.id == t.id).unwrap().status = t.to;
        }
    }

    fn step(jobs: &mut [JobState]) -> ProcessResult {
        let r = process(jobs);
        apply(jobs, &r);
        r
    }

    fn set(jobs: &mut [JobState], id: JobId, s: Status) {
        jobs.iter_mut().find(|j| j.id == id).unwrap().status = s;
    }

    fn st(jobs: &[JobState], id: JobId) -> Status {
        jobs.iter().find(|j| j.id == id).unwrap().status
    }

    #[test]
    fn stage_pipeline_runs_in_order() {
        let mut jobs = vec![j(1, "build", 0), j(2, "test", 1), j(3, "deploy", 2)];
        let r = process(&jobs);
        apply(&mut jobs, &r);
        assert_eq!(
            [st(&jobs, 1), st(&jobs, 2), st(&jobs, 3)],
            [Pending, Created, Created]
        );
        assert_eq!(r.pipeline, Pending);
        set(&mut jobs, 1, Running);
        assert_eq!(process(&jobs).pipeline, Running);
        set(&mut jobs, 1, Success);
        let r = process(&jobs);
        apply(&mut jobs, &r);
        assert_eq!(st(&jobs, 2), Pending);
        assert_eq!(r.pipeline, Running);
        set(&mut jobs, 2, Failed);
        let r = process(&jobs);
        apply(&mut jobs, &r);
        assert_eq!(st(&jobs, 3), Skipped);
        assert_eq!(r.pipeline, Failed);
        assert_eq!(
            r.stages,
            vec![(0, Success, false), (1, Failed, false), (2, Skipped, false)]
        );
    }

    #[test]
    fn dag_jobs_start_early() {
        let mut jobs = vec![j(1, "a", 0), j(2, "b", 0), j(3, "c", 1), j(4, "d", 1)];
        jobs[2].needs = Some(vec!["a".into()]);
        jobs[3].needs = Some(vec![]);
        let r = process(&jobs);
        apply(&mut jobs, &r);
        assert_eq!(st(&jobs, 4), Pending, "needs: [] starts at once");
        assert_eq!(st(&jobs, 3), Created);
        set(&mut jobs, 1, Success);
        step(&mut jobs);
        assert_eq!(st(&jobs, 3), Pending, "c runs before b finishes");
        assert_eq!(st(&jobs, 2), Pending);
    }

    #[test]
    fn dag_need_skipped_skips_dependent() {
        let mut jobs = vec![j(1, "a", 0), j(2, "b", 1), j(3, "c", 2)];
        jobs[1].when = When::OnFailure;
        jobs[2].needs = Some(vec!["b".into()]);
        set(&mut jobs, 1, Success);
        step(&mut jobs);
        assert_eq!(st(&jobs, 2), Skipped);
        assert_eq!(st(&jobs, 3), Skipped);
    }

    #[test]
    fn same_stage_needs_processed_in_dag_order() {
        let mut jobs = vec![j(2, "b", 0), j(1, "a", 0)];
        jobs[0].needs = Some(vec!["a".into()]);
        jobs[1].needs = Some(vec![]);
        jobs[1].when = When::Never; // never processed -> treated as not satisfying
        // `a` with when never is skipped, so `b` (needs a) is skipped in the same pass.
        step(&mut jobs);
        assert_eq!(st(&jobs, 1), Skipped);
        assert_eq!(st(&jobs, 2), Skipped);
    }

    #[test]
    fn manual_gating_blocks_later_stages() {
        let mut jobs = vec![j(1, "build", 0), j(2, "approve", 1), j(3, "deploy", 2)];
        jobs[1].when = When::Manual;
        set(&mut jobs, 1, Success);
        let r = process(&jobs);
        apply(&mut jobs, &r);
        assert_eq!(st(&jobs, 2), Manual);
        assert_eq!(st(&jobs, 3), Created);
        assert_eq!(r.pipeline, Manual, "blocked");
        let play = play_job(&jobs, 2).unwrap();
        assert_eq!(play.transition.to, Pending);
        set(&mut jobs, 2, Success);
        step(&mut jobs);
        assert_eq!(st(&jobs, 3), Pending);
    }

    #[test]
    fn manual_allow_failure_does_not_block() {
        let mut jobs = vec![j(1, "build", 0), j(2, "optional", 1), j(3, "deploy", 2)];
        jobs[1].when = When::Manual;
        jobs[1].allow_failure = true;
        set(&mut jobs, 1, Success);
        let r = process(&jobs);
        apply(&mut jobs, &r);
        assert_eq!(st(&jobs, 2), Manual);
        assert_eq!(st(&jobs, 3), Pending);
        set(&mut jobs, 3, Success);
        let r = process(&jobs);
        assert_eq!(r.pipeline, Success);
        assert_eq!(r.stages[1], (1, Skipped, false));
    }

    #[test]
    fn allow_failure_gives_warnings() {
        let mut jobs = vec![j(1, "lint", 0), j(2, "test", 1)];
        jobs[0].allow_failure = true;
        set(&mut jobs, 1, Failed);
        let r = process(&jobs);
        apply(&mut jobs, &r);
        assert_eq!(st(&jobs, 2), Pending);
        set(&mut jobs, 2, Success);
        let r = process(&jobs);
        assert_eq!(r.pipeline, Success);
        assert!(r.warnings);
        assert_eq!(r.stages, vec![(0, Success, true), (1, Success, false)]);
    }

    #[test]
    fn stage_with_an_allowed_failure_and_manual_jobs_has_warnings() {
        let mut jobs = vec![
            j(1, "build", 0),
            j(2, "deploy_backend", 1),
            j(3, "deploy_gateway", 1),
            j(4, "deploy_admin", 1),
        ];
        jobs[1].allow_failure = true;
        jobs[3].when = When::Manual;
        set(&mut jobs, 1, Success);
        let r = process(&jobs);
        apply(&mut jobs, &r);
        set(&mut jobs, 2, Failed);
        set(&mut jobs, 3, Success);
        let r = process(&jobs);
        assert_eq!(st(&jobs, 4), Manual);
        assert!(r.stages[1].2, "the deploy stage passed with warnings");
        assert_ne!(r.stages[1].1, Failed);
        assert!(!r.stages[0].2);
    }

    #[test]
    fn on_failure_and_always() {
        let mut jobs = vec![
            j(1, "test", 0),
            j(2, "notify", 1),
            j(3, "cleanup", 1),
            j(4, "deploy", 1),
        ];
        jobs[1].when = When::OnFailure;
        jobs[2].when = When::Always;
        set(&mut jobs, 1, Failed);
        step(&mut jobs);
        assert_eq!(
            [st(&jobs, 2), st(&jobs, 3), st(&jobs, 4)],
            [Pending, Pending, Skipped]
        );

        let mut jobs = vec![j(1, "test", 0), j(2, "notify", 1), j(3, "cleanup", 1)];
        jobs[1].when = When::OnFailure;
        jobs[2].when = When::Always;
        set(&mut jobs, 1, Success);
        step(&mut jobs);
        assert_eq!([st(&jobs, 2), st(&jobs, 3)], [Skipped, Pending]);
    }

    #[test]
    fn delayed_jobs_are_scheduled() {
        let mut jobs = vec![j(1, "a", 0), j(2, "later", 1)];
        jobs[1].when = When::Delayed;
        jobs[1].start_in = Some(1800);
        set(&mut jobs, 1, Success);
        let r = process(&jobs);
        assert_eq!(
            r.transitions,
            vec![Transition {
                id: 2,
                from: Created,
                to: Scheduled,
                run_in: Some(1800)
            }]
        );
        assert_eq!(r.pipeline, Scheduled);
    }

    #[test]
    fn retry_resets_skipped_dependents() {
        let mut jobs = vec![
            j(1, "build", 0),
            j(2, "test", 1),
            j(3, "deploy", 2),
            j(4, "dag", 0),
        ];
        jobs[3].needs = Some(vec!["build".into()]);
        set(&mut jobs, 1, Failed);
        step(&mut jobs);
        assert_eq!(
            [st(&jobs, 2), st(&jobs, 3), st(&jobs, 4)],
            [Skipped, Skipped, Skipped]
        );
        let e = retry_job(&jobs, 1).unwrap();
        assert_eq!(e.clone_of, 1);
        let mut reset = e.reset_to_created.clone();
        reset.sort_unstable();
        assert_eq!(reset, vec![2, 3, 4]);
        assert!(!e.play_after_processing);
        assert!(
            retry_job(&jobs, 2).is_err(),
            "skipped jobs are not retryable"
        );
        assert_eq!(retry_job(&jobs, 99), Err(ActionError::UnknownJob));
    }

    #[test]
    fn retry_pipeline_and_cancel() {
        let mut jobs = vec![j(1, "a", 0), j(2, "b", 0), j(3, "c", 1)];
        set(&mut jobs, 1, Failed);
        set(&mut jobs, 2, Canceled);
        set(&mut jobs, 3, Skipped);
        let e = retry_pipeline(&jobs).unwrap();
        assert_eq!(e.clone, vec![1, 2]);
        assert_eq!(e.reset_to_created, vec![3]);
        set(&mut jobs, 1, Success);
        set(&mut jobs, 2, Success);
        set(&mut jobs, 3, Success);
        assert!(retry_pipeline(&jobs).is_none());

        let mut jobs = vec![j(1, "a", 0), j(2, "b", 1), j(3, "c", 1)];
        set(&mut jobs, 1, Running);
        set(&mut jobs, 3, Success);
        let t = cancel_pipeline(&jobs);
        assert_eq!(t.iter().map(|t| t.id).collect::<Vec<_>>(), vec![1, 2]);
        assert!(cancel_job(&jobs, 3).is_err());
        assert_eq!(cancel_job(&jobs, 1).unwrap().to, Canceled);
        for t in t {
            set(&mut jobs, t.id, t.to);
        }
        assert_eq!(process(&jobs).pipeline, Canceled);
    }

    #[test]
    fn auto_retry_rules() {
        let p = RetryPolicy {
            max: 2,
            when: vec![RetryWhen::Reason(FailureReason::RunnerSystemFailure)],
        };
        assert!(should_auto_retry(&p, 0, FailureReason::RunnerSystemFailure));
        assert!(should_auto_retry(&p, 1, FailureReason::RunnerSystemFailure));
        assert!(!should_auto_retry(
            &p,
            2,
            FailureReason::RunnerSystemFailure
        ));
        assert!(!should_auto_retry(&p, 0, FailureReason::ScriptFailure));
        let always = RetryPolicy {
            max: 1,
            when: vec![RetryWhen::Always],
        };
        assert!(should_auto_retry(&always, 0, FailureReason::ScriptFailure));
        assert!(!should_auto_retry(
            &RetryPolicy::default(),
            0,
            FailureReason::ScriptFailure
        ));
    }

    #[test]
    fn interruptible_auto_cancel() {
        let mut jobs = vec![j(1, "lint", 0), j(2, "deploy", 1)];
        jobs[0].interruptible = true;
        set(&mut jobs, 1, Running);
        assert_eq!(
            auto_cancel_superseded(&jobs, AutoCancelMode::Conservative).len(),
            2
        );
        jobs[0].interruptible = false;
        assert!(auto_cancel_superseded(&jobs, AutoCancelMode::Conservative).is_empty());
        jobs[1].interruptible = true;
        let t = auto_cancel_superseded(&jobs, AutoCancelMode::Interruptible);
        assert_eq!(t.iter().map(|t| t.id).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn resource_groups_are_mutexes() {
        let admitted = admit_resource_groups(
            ["prod"],
            &[
                (1, Some("prod")),
                (2, Some("staging")),
                (3, Some("staging")),
                (4, None),
            ],
        );
        assert_eq!(admitted, vec![2, 4]);
        let admitted =
            admit_resource_groups(std::iter::empty(), &[(1, Some("prod")), (2, Some("prod"))]);
        assert_eq!(admitted, vec![1]);
    }
}

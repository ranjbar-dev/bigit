//! Job, stage and pipeline statuses, failure reasons and GitLab's status composition.

use serde::{Deserialize, Serialize};

/// A job, stage or pipeline status (the `ci_jobs.status` values of DATA_MODEL.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Created, waiting for earlier jobs.
    Created,
    /// Ready for a runner.
    Pending,
    /// A runner is executing it.
    Running,
    /// Finished successfully.
    Success,
    /// Finished with an error.
    Failed,
    /// Canceled by a user, by auto-cancel or by a pipeline cancel.
    Canceled,
    /// Not run because of earlier results.
    Skipped,
    /// Waiting for a user to start it (pipelines in this status are "blocked").
    Manual,
    /// A delayed job waiting for its `start_in` time.
    Scheduled,
}

impl Status {
    /// The database / API value.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Created => "created",
            Status::Pending => "pending",
            Status::Running => "running",
            Status::Success => "success",
            Status::Failed => "failed",
            Status::Canceled => "canceled",
            Status::Skipped => "skipped",
            Status::Manual => "manual",
            Status::Scheduled => "scheduled",
        }
    }

    /// Parses a database / API value.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "created" => Status::Created,
            "pending" => Status::Pending,
            "running" => Status::Running,
            "success" => Status::Success,
            "failed" => Status::Failed,
            "canceled" => Status::Canceled,
            "skipped" => Status::Skipped,
            "manual" => Status::Manual,
            "scheduled" => Status::Scheduled,
            _ => return None,
        })
    }

    /// `success`, `failed`, `canceled` or `skipped`.
    pub fn is_completed(self) -> bool {
        matches!(
            self,
            Status::Success | Status::Failed | Status::Canceled | Status::Skipped
        )
    }

    /// `pending` or `running`.
    pub fn is_active(self) -> bool {
        matches!(self, Status::Pending | Status::Running)
    }

    /// Statuses a cancel moves to `canceled` (GitLab's `CANCELABLE_STATUSES`).
    pub fn is_cancelable(self) -> bool {
        matches!(
            self,
            Status::Created
                | Status::Pending
                | Status::Running
                | Status::Manual
                | Status::Scheduled
        )
    }

    /// `running`, `success` or `failed` (the job started executing).
    pub fn is_started(self) -> bool {
        matches!(self, Status::Running | Status::Success | Status::Failed)
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a job failed (sent by the runner in `PUT /runner/jobs/:id`, or set by the server).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
    /// Unknown.
    UnknownFailure,
    /// The script exited non-zero.
    ScriptFailure,
    /// The runner could not talk to the API.
    ApiFailure,
    /// No trace update for too long, or stuck in the queue.
    StuckOrTimeoutFailure,
    /// The runner or executor failed (image pull, container start, …).
    RunnerSystemFailure,
    /// An artifact dependency is missing or expired.
    MissingDependencyFailure,
    /// The runner cannot run this job.
    RunnerUnsupported,
    /// A delayed job was not started in time.
    StaleSchedule,
    /// The job exceeded its timeout.
    JobExecutionTimeout,
    /// The pipeline is archived.
    ArchivedFailure,
    /// A prerequisite (e.g. environment) is not met.
    UnmetPrerequisites,
    /// The scheduler could not assign the job.
    SchedulerFailure,
    /// Inconsistent job data.
    DataIntegrityFailure,
}

impl FailureReason {
    /// Every reason.
    pub const ALL: [FailureReason; 13] = [
        FailureReason::UnknownFailure,
        FailureReason::ScriptFailure,
        FailureReason::ApiFailure,
        FailureReason::StuckOrTimeoutFailure,
        FailureReason::RunnerSystemFailure,
        FailureReason::MissingDependencyFailure,
        FailureReason::RunnerUnsupported,
        FailureReason::StaleSchedule,
        FailureReason::JobExecutionTimeout,
        FailureReason::ArchivedFailure,
        FailureReason::UnmetPrerequisites,
        FailureReason::SchedulerFailure,
        FailureReason::DataIntegrityFailure,
    ];

    /// The database / API value.
    pub fn as_str(self) -> &'static str {
        match self {
            FailureReason::UnknownFailure => "unknown_failure",
            FailureReason::ScriptFailure => "script_failure",
            FailureReason::ApiFailure => "api_failure",
            FailureReason::StuckOrTimeoutFailure => "stuck_or_timeout_failure",
            FailureReason::RunnerSystemFailure => "runner_system_failure",
            FailureReason::MissingDependencyFailure => "missing_dependency_failure",
            FailureReason::RunnerUnsupported => "runner_unsupported",
            FailureReason::StaleSchedule => "stale_schedule",
            FailureReason::JobExecutionTimeout => "job_execution_timeout",
            FailureReason::ArchivedFailure => "archived_failure",
            FailureReason::UnmetPrerequisites => "unmet_prerequisites",
            FailureReason::SchedulerFailure => "scheduler_failure",
            FailureReason::DataIntegrityFailure => "data_integrity_failure",
        }
    }

    /// Parses a database / API value.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

/// The result of composing several statuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Composite {
    /// The composed status, `None` when there was nothing to compose.
    pub status: Option<Status>,
    /// Whether an allowed failure happened ("passed with warnings").
    pub warnings: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    S(Status),
    SuccessWithWarnings,
    Ignored,
}

/// Composes statuses exactly like GitLab's `Gitlab::Ci::Status::Composite`.
///
/// Each item is `(status, allow_failure)`. With `allow_failure`, `failed`/`canceled` count
/// as "success with warnings" and `manual` is ignored. `dag` is used when composing the
/// statuses of a job's `needs`: then any skipped or ignored need makes the result
/// `skipped`.
pub fn compose<I>(items: I, dag: bool) -> Composite
where
    I: IntoIterator<Item = (Status, bool)>,
{
    let mut set: Vec<Key> = Vec::with_capacity(8);
    for (status, allow_failure) in items {
        let key = if allow_failure && matches!(status, Status::Failed | Status::Canceled) {
            Key::SuccessWithWarnings
        } else if allow_failure && status == Status::Manual {
            Key::Ignored
        } else {
            Key::S(status)
        };
        if !set.contains(&key) {
            set.push(key);
        }
    }
    let warnings = set.contains(&Key::SuccessWithWarnings);
    if set.is_empty() {
        return Composite {
            status: None,
            warnings,
        };
    }
    let has = |k: Key| set.contains(&k);
    let has_s = |s: Status| set.contains(&Key::S(s));
    let only_of = |allowed: &[Key]| {
        let matching = allowed.iter().filter(|k| set.contains(k)).count();
        matching > 0 && matching == set.len()
    };
    use Key::{Ignored as I_, S, SuccessWithWarnings as W};
    // DAG: any skipped or ignored need makes the dependent skip.
    let status =
        if (dag && (has_s(Status::Skipped) || has(I_))) || only_of(&[S(Status::Skipped), I_]) {
            Status::Skipped
        } else if only_of(&[S(Status::Success), S(Status::Skipped), W, I_]) {
            Status::Success
        } else if only_of(&[S(Status::Created), W, I_]) {
            Status::Created
        } else if only_of(&[
            S(Status::Canceled),
            S(Status::Success),
            S(Status::Skipped),
            W,
            I_,
        ]) {
            Status::Canceled
        } else if only_of(&[
            S(Status::Pending),
            S(Status::Created),
            S(Status::Skipped),
            W,
            I_,
        ]) {
            Status::Pending
        } else if has_s(Status::Running) || has_s(Status::Pending) {
            Status::Running
        } else if has_s(Status::Manual) {
            Status::Manual
        } else if has_s(Status::Scheduled) {
            Status::Scheduled
        } else if has_s(Status::Created) {
            Status::Running
        } else {
            Status::Failed
        };
    Composite {
        status: Some(status),
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Status::*;

    fn c(items: &[(Status, bool)]) -> Option<Status> {
        compose(items.iter().copied(), false).status
    }

    #[test]
    fn composite_truth_table() {
        type Case<'a> = (&'a [(Status, bool)], Option<Status>);
        let cases: &[Case<'_>] = &[
            (&[], None),
            (&[(Success, false)], Some(Success)),
            (&[(Success, false), (Skipped, false)], Some(Success)),
            (&[(Skipped, false)], Some(Skipped)),
            (&[(Failed, false)], Some(Failed)),
            (&[(Failed, true)], Some(Success)),
            (&[(Failed, true), (Success, false)], Some(Success)),
            (&[(Canceled, true)], Some(Success)),
            (&[(Canceled, false)], Some(Canceled)),
            (&[(Canceled, false), (Success, false)], Some(Canceled)),
            (&[(Canceled, false), (Failed, false)], Some(Failed)),
            (&[(Created, false)], Some(Created)),
            (&[(Created, false), (Failed, true)], Some(Created)),
            (&[(Created, false), (Success, false)], Some(Running)),
            (&[(Pending, false)], Some(Pending)),
            (&[(Pending, false), (Created, false)], Some(Pending)),
            (&[(Pending, false), (Success, false)], Some(Running)),
            (&[(Running, false), (Failed, false)], Some(Running)),
            (&[(Manual, false)], Some(Manual)),
            (&[(Manual, false), (Success, false)], Some(Manual)),
            (&[(Manual, true)], Some(Skipped)),
            (&[(Manual, true), (Success, false)], Some(Success)),
            (&[(Manual, false), (Failed, false)], Some(Manual)),
            (&[(Scheduled, false), (Success, false)], Some(Scheduled)),
            (&[(Failed, false), (Success, false)], Some(Failed)),
            (&[(Failed, false), (Skipped, false)], Some(Failed)),
        ];
        for (items, want) in cases {
            assert_eq!(c(items), *want, "{items:?}");
        }
    }

    #[test]
    fn dag_mode_skips_on_skipped_or_ignored() {
        assert_eq!(
            compose([(Success, false), (Skipped, false)], true).status,
            Some(Skipped)
        );
        assert_eq!(compose([(Manual, true)], true).status, Some(Skipped));
        assert_eq!(compose([(Success, false)], true).status, Some(Success));
    }

    #[test]
    fn warnings_flag() {
        assert!(compose([(Failed, true), (Success, false)], false).warnings);
        assert!(!compose([(Success, false)], false).warnings);
    }

    #[test]
    fn round_trips() {
        for s in [
            Created, Pending, Running, Success, Failed, Canceled, Skipped, Manual, Scheduled,
        ] {
            assert_eq!(Status::parse(s.as_str()), Some(s));
        }
        for r in FailureReason::ALL {
            assert_eq!(FailureReason::parse(r.as_str()), Some(r));
        }
    }
}

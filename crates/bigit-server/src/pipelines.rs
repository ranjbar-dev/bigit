//! HTTP contract for CI/CD (M4): pipelines, jobs, traces, artifacts, runners, variables,
//! schedules, trigger tokens, commit statuses, the pipeline badge, CI lint, project CI
//! settings, merge request pipelines and "merge when pipeline succeeds", and the runner
//! protocol (docs/CI_SPEC.md §5). Field names follow GitLab's REST API where it has an
//! equivalent.
use axum::{
    Router,
    handler::Handler,
    routing::{delete, get, patch, post, put},
};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CiUser {
    pub id: i64,
    pub username: String,
    pub name: String,
    #[serde(default)]
    pub avatar_path: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub name: String,
    pub position: i32,
    pub status: String,
    /// GitLab's "passed with warnings": the stage passed, but a job allowed to
    /// fail (`allow_failure`) failed in it.
    #[serde(default)]
    pub warnings: bool,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Pipeline {
    pub id: i64,
    pub iid: i64,
    pub project_id: i64,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: String,
    pub tag: bool,
    pub sha: String,
    pub before_sha: Option<String>,
    /// `push`, `merge_request_event`, `web`, `schedule`, `api`, `trigger` or `ai`
    pub source: String,
    /// `created`, `pending`, `running`, `success`, `failed`, `canceled`, `skipped`,
    /// `manual` or `scheduled`
    pub status: String,
    /// Passed with allowed failures.
    pub warnings: bool,
    /// The ref was protected when the pipeline was created.
    pub protected: bool,
    pub name: Option<String>,
    /// Configuration errors of a pipeline that failed to be created.
    pub yaml_errors: Option<String>,
    pub user: Option<CiUser>,
    pub merge_request_iid: Option<i64>,
    pub schedule_id: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// Sum of the jobs' run time in seconds.
    pub duration: Option<i32>,
    /// Seconds from creation until the first job started.
    pub queued_duration: Option<i32>,
    /// Average `coverage` of the current jobs that report one.
    pub coverage: Option<f64>,
    /// The first line of the commit message.
    pub commit_title: Option<String>,
    /// Stages with their status (single-pipeline responses and the project pipeline list).
    pub stages: Option<Vec<Stage>>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PipelineVariableInput {
    pub key: String,
    pub value: String,
    /// `env_var` (default) or `file`
    pub variable_type: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreatePipeline {
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: String,
    #[serde(default)]
    pub variables: Vec<PipelineVariableInput>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JobRunner {
    pub id: i64,
    pub description: String,
    /// The runner's tags (empty when the runner is gone).
    #[serde(default)]
    pub tag_list: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JobPipeline {
    pub id: i64,
    pub iid: i64,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: String,
    pub sha: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactsFile {
    pub size: i64,
    pub expire_at: Option<String>,
}

/// One of a job's artifacts (GitLab's `artifacts` list).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JobArtifact {
    /// `archive` or `junit`
    pub file_type: String,
    /// `zip` or `gzip`
    pub file_format: String,
    /// Bytes as uploaded.
    pub size: i64,
    pub filename: String,
    /// `null`: kept until the job is erased.
    pub expire_at: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: i64,
    pub name: String,
    pub stage: String,
    pub stage_position: i32,
    pub status: String,
    /// `on_success`, `on_failure`, `always`, `manual` or `delayed`
    pub when: String,
    pub allow_failure: bool,
    /// Replaced by a newer attempt.
    pub retried: bool,
    pub retried_from_id: Option<i64>,
    /// `needs` job names (`null`: stage ordering).
    pub needs: Option<Vec<String>>,
    pub tag_list: Vec<String>,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: String,
    pub protected: bool,
    pub runner: Option<JobRunner>,
    pub user_id: Option<i64>,
    pub failure_reason: Option<String>,
    pub exit_code: Option<i32>,
    pub coverage: Option<f64>,
    pub created_at: String,
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// When a delayed job starts.
    pub scheduled_at: Option<String>,
    pub duration: Option<f64>,
    pub timeout: Option<i32>,
    pub pipeline: JobPipeline,
    pub artifacts_file: Option<ArtifactsFile>,
    /// The job's archive and report artifacts.
    #[serde(default)]
    pub artifacts: Vec<JobArtifact>,
    /// When the archive expires (`null`: no archive or kept).
    pub artifacts_expire_at: Option<String>,
    pub erased: bool,
    /// Bytes of trace received.
    pub trace_size: i64,
    /// Seconds between queueing and starting (so far, while pending).
    pub queued_duration: Option<f64>,
    /// Who created, retried or played the job.
    pub user: Option<CiUser>,
    /// A manual or delayed job that can be started now.
    #[serde(default)]
    pub playable: bool,
    /// A finished current attempt that can be retried.
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub cancelable: bool,
}

/// A slice of a job log. `content` holds whole UTF-8 characters only (invalid bytes are
/// replaced); continue from `next_offset`.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JobTrace {
    pub content: String,
    pub offset: i64,
    pub next_offset: i64,
    pub size: i64,
    /// The job finished and the log is complete.
    pub complete: bool,
    /// The log exceeded the size cap; the rest was dropped.
    pub truncated: bool,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactEntry {
    pub path: String,
    pub name: String,
    /// `file` or `directory`
    #[serde(rename = "type")]
    #[schema(rename = "type")]
    pub kind: String,
    pub size: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactTree {
    pub path: String,
    pub entries: Vec<ArtifactEntry>,
    /// The archive has more entries than were indexed.
    pub truncated: bool,
}

// ---------------------------------------------------------------------------------------
// Test reports (JUnit).

/// A failed or errored test case. Passing and skipped cases are counted, not listed.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestCase {
    /// `failed` or `error`
    pub status: String,
    pub name: String,
    pub classname: String,
    pub file: Option<String>,
    /// Seconds.
    pub execution_time: f64,
    /// The failure or error message attribute (at most 4 KiB).
    pub message: Option<String>,
    /// The failure text or the case's captured output (at most 16 KiB).
    pub system_output: Option<String>,
    /// The `<testsuite>` the case belongs to.
    pub suite_name: String,
    pub job_id: i64,
}

/// The tests of one job, or of the jobs sharing a name (parallel jobs).
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestSuite {
    /// The job name (parallel `name 1/3` jobs are grouped as `name`).
    pub name: String,
    pub total_time: f64,
    pub total_count: i64,
    pub success_count: i64,
    pub failed_count: i64,
    pub skipped_count: i64,
    pub error_count: i64,
    /// Set when a report of the suite could not be read.
    pub suite_error: Option<String>,
    /// More failed or errored cases exist than were kept.
    pub truncated: bool,
    pub build_ids: Vec<i64>,
    pub test_cases: Vec<TestCase>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestReport {
    pub total_time: f64,
    pub total_count: i64,
    pub success_count: i64,
    pub failed_count: i64,
    pub skipped_count: i64,
    pub error_count: i64,
    pub test_suites: Vec<TestSuite>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestTotals {
    pub time: f64,
    pub count: i64,
    pub success: i64,
    pub failed: i64,
    pub skipped: i64,
    pub error: i64,
    pub suite_error: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestSuiteSummary {
    pub name: String,
    pub total_time: f64,
    pub total_count: i64,
    pub success_count: i64,
    pub failed_count: i64,
    pub skipped_count: i64,
    pub error_count: i64,
    pub build_ids: Vec<i64>,
    pub suite_error: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestReportSummary {
    pub total: TestTotals,
    pub test_suites: Vec<TestSuiteSummary>,
}

/// The merge request's test results: the head pipeline's totals and the failures that
/// the target branch's latest finished pipeline did not have.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeRequestTestReport {
    /// `parsed`: the head pipeline has test reports; `not_found`: it has none (or there
    /// is no head pipeline).
    pub status: String,
    pub head_pipeline_id: Option<i64>,
    /// The target branch pipeline compared with (`null`: none, so every failure is new).
    pub base_pipeline_id: Option<i64>,
    pub total: TestTotals,
    /// Failed or errored in the head pipeline but not in the base (at most 100).
    pub new_failures: Vec<TestCase>,
    pub new_failures_count: i64,
    /// Failed or errored in both.
    pub existing_failures_count: i64,
    /// Failed or errored in the base but not in the head.
    pub resolved_failures_count: i64,
}

// ---------------------------------------------------------------------------------------
#[derive(Serialize, ToSchema)]
pub struct AdminCiPipeline {
    pub id: i64,
    pub project_path: String,
    pub can_read: bool,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: String,
    pub sha: String,
    pub status: String,
    pub warnings: bool,
    pub source: String,
    pub created_at: String,
    pub duration: Option<i32>,
}

#[derive(Serialize, ToSchema)]
pub struct AdminCiJob {
    pub id: i64,
    pub pipeline_id: i64,
    pub project_path: String,
    pub can_read: bool,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: String,
    pub sha: String,
    pub status: String,
    pub allow_failure: bool,
    pub name: String,
    pub stage: String,
    pub runner_id: Option<i64>,
    pub runner_description: Option<String>,
    pub created_at: String,
    pub duration: Option<f64>,
}

// Runners.

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Runner {
    pub id: i64,
    /// `instance_type`, `group_type` or `project_type`
    pub runner_type: String,
    pub description: String,
    pub token_prefix: String,
    pub tag_list: Vec<String>,
    pub run_untagged: bool,
    pub locked: bool,
    pub paused: bool,
    /// `not_protected` or `ref_protected`
    pub access_level: String,
    pub executors: Vec<String>,
    pub max_concurrent: i32,
    pub maximum_timeout: Option<i32>,
    pub version: Option<String>,
    pub platform: Option<String>,
    pub architecture: Option<String>,
    pub ip_address: Option<String>,
    pub contacted_at: Option<String>,
    pub created_at: String,
    pub online: bool,
    /// Occupied job slots, only on the administrator's runner list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_jobs: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateRunner {
    pub description: Option<String>,
    pub paused: Option<bool>,
    pub tag_list: Option<Vec<String>>,
    pub run_untagged: Option<bool>,
    /// `not_protected` or `ref_protected`
    pub access_level: Option<String>,
    /// Seconds (600–2592000); `0` removes the limit.
    pub maximum_timeout: Option<i32>,
}

/// A runner registration token, shown once.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistrationToken {
    pub token: String,
    pub expires_at: String,
}

// ---------------------------------------------------------------------------------------
// Variables, schedules, triggers, statuses, settings, lint.

/// A CI/CD variable, without its value: only a reveal request answers with that.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CiVariable {
    pub key: String,
    /// `env_var` or `file`
    pub variable_type: String,
    pub protected: bool,
    pub masked: bool,
    pub raw: bool,
    pub environment_scope: String,
    pub description: Option<String>,
}

/// A variable a project gets from one of its groups.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InheritedCiVariable {
    pub key: String,
    /// `env_var` or `file`
    pub variable_type: String,
    pub protected: bool,
    pub masked: bool,
    pub raw: bool,
    pub environment_scope: String,
    pub description: Option<String>,
    /// Full path of the group that defines it.
    pub group_path: String,
    /// The caller is a Maintainer of that group, so they can reveal the value there.
    /// Always present in responses.
    #[serde(default)]
    pub can_reveal: bool,
}

/// The value of one CI/CD variable, for the person who just confirmed their password.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RevealedCiVariable {
    pub value: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CiVariableInput {
    pub key: String,
    pub value: String,
    pub variable_type: Option<String>,
    pub protected: Option<bool>,
    pub masked: Option<bool>,
    pub raw: Option<bool>,
    pub environment_scope: Option<String>,
    pub description: Option<String>,
}

/// Fields left out keep their value; `value` replaces the stored value.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CiVariableUpdate {
    pub value: Option<String>,
    pub variable_type: Option<String>,
    pub protected: Option<bool>,
    pub masked: Option<bool>,
    pub raw: Option<bool>,
    pub environment_scope: Option<String>,
    pub description: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleVariable {
    pub key: String,
    pub variable_type: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PipelineSchedule {
    pub id: i64,
    pub description: String,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: String,
    pub cron: String,
    pub cron_timezone: String,
    pub active: bool,
    pub next_run_at: Option<String>,
    pub owner: Option<CiUser>,
    pub last_pipeline_id: Option<i64>,
    pub last_pipeline_status: Option<String>,
    /// Why the schedule was deactivated automatically.
    pub deactivated_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// Variable keys (values are write-only).
    pub variables: Vec<ScheduleVariable>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PipelineScheduleInput {
    pub description: Option<String>,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: Option<String>,
    pub cron: Option<String>,
    pub cron_timezone: Option<String>,
    pub active: Option<bool>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TriggerToken {
    pub id: i64,
    pub description: String,
    pub token_prefix: String,
    pub owner: CiUser,
    pub last_used: Option<String>,
    pub created_at: String,
    /// The full token, present only in the creation response.
    pub token: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateTrigger {
    pub description: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TriggerPipeline {
    pub token: String,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: String,
    #[serde(default)]
    pub variables: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CommitStatus {
    pub id: i64,
    pub sha: String,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: Option<String>,
    pub name: String,
    pub status: String,
    pub description: Option<String>,
    pub target_url: Option<String>,
    pub pipeline_id: Option<i64>,
    pub author: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateCommitStatus {
    /// `pending`, `running`, `success`, `failed`, `canceled` or `skipped`
    pub state: String,
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: Option<String>,
    /// Defaults to `default`.
    pub name: Option<String>,
    pub description: Option<String>,
    /// An `http(s)` URL.
    pub target_url: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CiSettings {
    pub ci_config_path: String,
    /// Default job timeout in seconds.
    pub build_timeout: i32,
    pub auto_cancel_pending_pipelines: bool,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateCiSettings {
    pub ci_config_path: Option<String>,
    pub build_timeout: Option<i32>,
    pub auto_cancel_pending_pipelines: Option<bool>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LintInput {
    /// YAML to check; when absent, the project's configuration at `ref` is checked.
    pub content: Option<String>,
    /// Defaults to the default branch.
    #[serde(rename = "ref")]
    #[schema(rename = "ref")]
    pub ref_name: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LintMessage {
    pub message: String,
    pub path: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LintInclude {
    /// `local` or `project`
    #[serde(rename = "type")]
    #[schema(rename = "type")]
    pub kind: String,
    pub location: String,
    pub included_from: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LintJob {
    pub name: String,
    pub stage: String,
    pub before_script: Vec<String>,
    pub script: Vec<String>,
    pub after_script: Vec<String>,
    pub tag_list: Vec<String>,
    pub environment: Option<String>,
    pub when: String,
    pub allow_failure: bool,
    pub needs: Option<Vec<String>>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LintResult {
    pub valid: bool,
    pub errors: Vec<LintMessage>,
    pub warnings: Vec<LintMessage>,
    pub merged_yaml: Option<String>,
    pub includes: Vec<LintInclude>,
    pub jobs: Vec<LintJob>,
}

// ---------------------------------------------------------------------------------------
// Runner protocol (docs/CI_SPEC.md §5). These endpoints authenticate with runner,
// registration or job tokens, never with a session.

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct RunnerRegister {
    pub registration_token: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub run_untagged: Option<bool>,
    #[serde(default)]
    pub executors: Vec<String>,
    pub max_concurrent: Option<i32>,
    pub version: Option<String>,
    pub platform: Option<String>,
    pub architecture: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct RunnerRegistered {
    pub id: i64,
    pub token: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct RunnerToken {
    pub token: String,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct RunnerVerified {
    pub id: i64,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct JobRequest {
    pub token: String,
    pub last_update: Option<String>,
    #[serde(default)]
    pub executors: Vec<String>,
    pub capacity: Option<u32>,
}

/// The job payload (`bigit_ci::payload::JobPayload`); see CI_SPEC.md §5.
#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct RunnerJob {
    pub id: i64,
    pub token: String,
    #[schema(value_type = Object)]
    pub pipeline: serde_json::Value,
    #[schema(value_type = Object)]
    pub project: serde_json::Value,
    #[schema(value_type = Object)]
    pub git: serde_json::Value,
    pub executor: String,
    #[schema(value_type = Object)]
    pub image: Option<serde_json::Value>,
    #[schema(value_type = Vec<Object>)]
    pub services: Vec<serde_json::Value>,
    #[schema(value_type = Vec<Object>)]
    pub steps: Vec<serde_json::Value>,
    #[schema(value_type = Vec<Object>)]
    pub variables: Vec<serde_json::Value>,
    #[schema(value_type = Vec<Object>)]
    pub artifacts: Vec<serde_json::Value>,
    #[schema(value_type = Vec<Object>)]
    pub cache: Vec<serde_json::Value>,
    #[schema(value_type = Vec<Object>)]
    pub dependencies: Vec<serde_json::Value>,
    pub timeout: u64,
    #[schema(value_type = Object)]
    pub features: serde_json::Value,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct JobUpdate {
    pub token: String,
    /// `running`, `success`, `failed` or `canceled`
    pub state: String,
    pub failure_reason: Option<String>,
    pub exit_code: Option<i32>,
    /// `crc32:<8 hex>` of the whole trace.
    pub checksum: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, ToSchema)]
pub struct JobUpdated {
    /// The job's state on the server (`running`, `canceled`, …).
    pub remote_state: String,
}

// Bind the documented path and verb to the same Axum registration.
macro_rules! endpoint {
    // A trailing wildcard: the document names it `{param}`, the router `{*param}`.
    ($name:ident,$method:ident,$path:literal,route=$route:literal,$($spec:tt)*)=>{
        #[utoipa::path($method,path=$path,$($spec)*)]
        pub fn $name<H,T>(router:Router,handler:H)->Router
        where H:Handler<T,()>,T:'static {
            router.route($route,$method(handler))
        }
    };
    ($name:ident,$method:ident,$path:literal,$($spec:tt)*)=>{
        #[utoipa::path($method,path=$path,$($spec)*)]
        pub fn $name<H,T>(router:Router,handler:H)->Router
        where H:Handler<T,()>,T:'static {
            router.route($path,$method(handler))
        }
    }
}

// ---------------------------------------------------------------------------------------
// Pipelines and jobs.

endpoint!(
    pipelines,
    get,
    "/api/v1/projects/{id}/pipelines",
    params(
        ("id" = String, Path),
        ("status" = Option<String>, Query),
        ("ref" = Option<String>, Query),
        ("sha" = Option<String>, Query),
        ("source" = Option<String>, Query),
        ("username" = Option<String>, Query, description = "Pipelines triggered by this user"),
        ("before" = Option<i64>, Query, description = "Pipelines with a smaller id (keyset)"),
        ("per_page" = Option<i64>, Query)
    ),
    responses(
        (status = 200, body = Vec<Pipeline>),
        (status = 400, description = "Invalid input"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    project_jobs,
    get,
    "/api/v1/projects/{id}/jobs",
    params(
        ("id" = String, Path),
        (
            "scope[]" = Option<Vec<String>>,
            Query,
            description = "Job statuses to include (repeatable); all when omitted"
        ),
        ("before" = Option<i64>, Query, description = "Jobs with a smaller id (keyset)"),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (
            status = 200,
            body = Vec<Job>,
            description = "Newest first, retried jobs included; `X-Next-Cursor` is the next `before`"
        ),
        (status = 400, description = "Invalid input"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    project_artifacts,
    get,
    "/api/v1/projects/{id}/artifacts",
    params(
        ("id" = String, Path),
        ("before" = Option<i64>, Query, description = "Jobs with a smaller id (keyset)"),
        ("per_page" = Option<i64>, Query, minimum = 1, maximum = 100)
    ),
    responses(
        (
            status = 200,
            body = Vec<Job>,
            description = "Jobs whose artifact archive exists (`artifact_size`, `artifact_expire_at`), newest first; `X-Next-Cursor` is the next `before`"
        ),
        (status = 400, description = "Invalid input"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_pipeline,
    post,
    "/api/v1/projects/{id}/pipeline",
    params(("id" = String, Path)),
    request_body = CreatePipeline,
    responses(
        (status = 201, body = Pipeline),
        (
            status = 400,
            description = "Invalid input or no pipeline for this ref (see detail)"
        ),
        (
            status = 403,
            description = "Developer role and access to the protected ref required"
        ),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    pipeline,
    get,
    "/api/v1/projects/{id}/pipelines/{pipeline_id}",
    params(("id" = String, Path), ("pipeline_id" = i64, Path)),
    responses(
        (status = 200, body = Pipeline),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_pipeline,
    delete,
    "/api/v1/projects/{id}/pipelines/{pipeline_id}",
    params(("id" = String, Path), ("pipeline_id" = i64, Path)),
    responses(
        (status = 204),
        (status = 403, description = "Owner role required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "The pipeline is still running")
    )
);
endpoint!(
    retry_pipeline,
    post,
    "/api/v1/projects/{id}/pipelines/{pipeline_id}/retry",
    params(("id" = String, Path), ("pipeline_id" = i64, Path)),
    responses(
        (status = 200, body = Pipeline),
        (
            status = 403,
            description = "Developer role and access to the protected ref required"
        ),
        (status = 404, description = "Not found"),
        (status = 409, description = "Nothing to retry")
    )
);
endpoint!(
    cancel_pipeline,
    post,
    "/api/v1/projects/{id}/pipelines/{pipeline_id}/cancel",
    params(("id" = String, Path), ("pipeline_id" = i64, Path)),
    responses(
        (status = 200, body = Pipeline),
        (status = 403, description = "Developer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    pipeline_jobs,
    get,
    "/api/v1/projects/{id}/pipelines/{pipeline_id}/jobs",
    params(
        ("id" = String, Path),
        ("pipeline_id" = i64, Path),
        ("include_retried" = Option<bool>, Query)
    ),
    responses((status = 200, body = Vec<Job>), (status = 404, description = "Not found"))
);
endpoint!(
    job,
    get,
    "/api/v1/projects/{id}/jobs/{job_id}",
    params(("id" = String, Path), ("job_id" = i64, Path)),
    responses(
        (status = 200, body = Job),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    retry_job,
    post,
    "/api/v1/projects/{id}/jobs/{job_id}/retry",
    params(("id" = String, Path), ("job_id" = i64, Path)),
    responses(
        (status = 201, body = Job),
        (
            status = 403,
            description = "Developer role and access to the protected ref required"
        ),
        (status = 404, description = "Not found"),
        (status = 409, description = "The job cannot be retried")
    )
);
endpoint!(
    cancel_job,
    post,
    "/api/v1/projects/{id}/jobs/{job_id}/cancel",
    params(("id" = String, Path), ("job_id" = i64, Path)),
    responses(
        (status = 200, body = Job),
        (status = 403, description = "Developer role required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "The job cannot be canceled")
    )
);
endpoint!(
    play_job,
    post,
    "/api/v1/projects/{id}/jobs/{job_id}/play",
    params(("id" = String, Path), ("job_id" = i64, Path)),
    responses(
        (status = 200, body = Job),
        (
            status = 403,
            description = "Developer role and access to the protected ref required"
        ),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The job is not manual or delayed"
        )
    )
);
endpoint!(
    erase_job,
    post,
    "/api/v1/projects/{id}/jobs/{job_id}/erase",
    params(("id" = String, Path), ("job_id" = i64, Path)),
    responses(
        (status = 200, body = Job),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "The job has not finished")
    )
);
endpoint!(
    job_trace,
    get,
    "/api/v1/projects/{id}/jobs/{job_id}/trace",
    params(
        ("id" = String, Path),
        ("job_id" = i64, Path),
        ("offset" = Option<i64>, Query, description = "Byte offset (default 0)"),
        ("limit" = Option<i64>, Query, description = "Bytes (default and maximum 1 MiB)")
    ),
    responses((status = 200, body = JobTrace), (status = 404, description = "Not found"))
);
endpoint!(
    job_artifacts,
    get,
    "/api/v1/projects/{id}/jobs/{job_id}/artifacts",
    params(("id" = String, Path), ("job_id" = i64, Path)),
    responses(
        (
            status = 200,
            description = "The artifacts archive (application/zip attachment)",
            content_type = "application/zip"
        ),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    job_artifacts_tree,
    get,
    "/api/v1/projects/{id}/jobs/{job_id}/artifacts/tree",
    params(
        ("id" = String, Path),
        ("job_id" = i64, Path),
        ("path" = Option<String>, Query, description = "Directory inside the archive")
    ),
    responses(
        (status = 200, body = ArtifactTree),
        (status = 404, description = "Not found"),
        (status = 422, description = "The archive cannot be read")
    )
);

endpoint!(
    job_artifact_file,
    get,
    "/api/v1/projects/{id}/jobs/{job_id}/artifacts/{artifact_path}",
    route = "/api/v1/projects/{id}/jobs/{job_id}/artifacts/{*artifact_path}",
    params(
        ("id" = String, Path),
        ("job_id" = i64, Path),
        (
            "artifact_path" = String,
            Path,
            description = "A file inside the archive"
        )
    ),
    responses(
        (
            status = 200,
            description =
                "The file, streamed from the archive (attachment unless a safe raster image)",
            content_type = "application/octet-stream"
        ),
        (status = 400, description = "Invalid path"),
        (status = 404, description = "Not found"),
        (
            status = 422,
            description = "The archive or entry cannot be read"
        )
    )
);
endpoint!(
    ref_artifact_file,
    get,
    "/api/v1/projects/{id}/jobs/artifacts/{ref_name}/raw/{artifact_path}",
    route = "/api/v1/projects/{id}/jobs/artifacts/{ref_name}/raw/{*artifact_path}",
    params(
        ("id" = String, Path),
        (
            "ref_name" = String,
            Path,
            description = "Branch or tag (URL-encoded)"
        ),
        (
            "artifact_path" = String,
            Path,
            description = "A file inside the archive"
        ),
        ("job" = String, Query, description = "Job name")
    ),
    responses(
        (
            status = 200,
            description = "The file from the job's archive in the ref's latest successful pipeline",
            content_type = "application/octet-stream"
        ),
        (status = 400, description = "Invalid path"),
        (status = 404, description = "Not found"),
        (
            status = 422,
            description = "The archive or entry cannot be read"
        )
    )
);
endpoint!(
    keep_job_artifacts,
    post,
    "/api/v1/projects/{id}/jobs/{job_id}/artifacts/keep",
    params(("id" = String, Path), ("job_id" = i64, Path)),
    responses(
        (status = 200, body = Job),
        (status = 403, description = "Developer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_job_artifacts,
    delete,
    "/api/v1/projects/{id}/jobs/{job_id}/artifacts",
    params(("id" = String, Path), ("job_id" = i64, Path)),
    responses(
        (status = 204),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    pipeline_test_report,
    get,
    "/api/v1/projects/{id}/pipelines/{pipeline_id}/test_report",
    params(("id" = String, Path), ("pipeline_id" = i64, Path)),
    responses(
        (status = 200, body = TestReport),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    pipeline_test_report_summary,
    get,
    "/api/v1/projects/{id}/pipelines/{pipeline_id}/test_report_summary",
    params(("id" = String, Path), ("pipeline_id" = i64, Path)),
    responses(
        (status = 200, body = TestReportSummary),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    job_test_report,
    get,
    "/api/v1/projects/{id}/jobs/{job_id}/test_report",
    params(("id" = String, Path), ("job_id" = i64, Path)),
    responses(
        (status = 200, body = TestSuite),
        (
            status = 404,
            description = "Not found, or the job has no test report"
        )
    )
);
endpoint!(
    merge_request_test_report,
    get,
    "/api/v1/projects/{id}/merge_requests/{iid}/test_report_summary",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 200, body = MergeRequestTestReport),
        (status = 404, description = "Not found")
    )
);

// ---------------------------------------------------------------------------------------
// Merge requests.

endpoint!(
    merge_request_pipelines,
    get,
    "/api/v1/projects/{id}/merge_requests/{iid}/pipelines",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses((status = 200, body = Vec<Pipeline>), (status = 404, description = "Not found"))
);
endpoint!(
    merge_when_pipeline_succeeds,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/merge_when_pipeline_succeeds",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 204),
        (status = 403, description = "Merge permission required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description =
                "No running pipeline for the head commit, or the merge request is not open"
        ),
        (
            status = 422,
            description = "The merge request cannot be merged apart from the pipeline"
        )
    )
);
endpoint!(
    cancel_merge_when_pipeline_succeeds,
    post,
    "/api/v1/projects/{id}/merge_requests/{iid}/cancel_merge_when_pipeline_succeeds",
    params(("id" = String, Path), ("iid" = i64, Path)),
    responses(
        (status = 204),
        (status = 403, description = "Merge permission required"),
        (status = 404, description = "Not found")
    )
);

// ---------------------------------------------------------------------------------------
// Runners.

endpoint!(
    project_runners,
    get,
    "/api/v1/projects/{id}/runners",
    params(("id" = String, Path), ("after" = Option<i64>, Query), ("per_page" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<Runner>),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    group_runners,
    get,
    "/api/v1/groups/{id}/runners",
    params(("id" = String, Path), ("after" = Option<i64>, Query), ("per_page" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<Runner>),
        (status = 403, description = "Owner role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    admin_ci_pipelines,
    get,
    "/api/v1/admin/ci/pipelines",
    params(("cursor" = Option<i64>, Query), ("per_page" = Option<i64>, Query), ("status" = Option<String>, Query)),
    responses(
        (status = 200, body = Vec<AdminCiPipeline>, description = "Newest first, X-Next-Cursor when more follow"),
        (status = 400, description = "Invalid filter or pagination"),
        (status = 403, description = "Sudo required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    admin_ci_jobs,
    get,
    "/api/v1/admin/ci/jobs",
    params(("cursor" = Option<i64>, Query), ("per_page" = Option<i64>, Query), ("status" = Option<String>, Query)),
    responses(
        (status = 200, body = Vec<AdminCiJob>, description = "Newest first, X-Next-Cursor when more follow"),
        (status = 400, description = "Invalid filter or pagination"),
        (status = 403, description = "Sudo required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    instance_runners,
    get,
    "/api/v1/runners/all",
    params(
        ("after" = Option<i64>, Query),
        ("per_page" = Option<i64>, Query),
        (
            "type" = Option<String>,
            Query,
            description = "instance_type, group_type or project_type"
        ),
        ("status" = Option<String>, Query, description = "online, offline or never_contacted"),
        ("paused" = Option<bool>, Query),
        (
            "tag_list" = Option<String>,
            Query,
            description = "Comma-separated tags the runner must all have"
        )
    ),
    responses(
        (status = 200, body = Vec<Runner>, description = "Every runner, by id"),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Administrator with sudo required")
    )
);
endpoint!(
    update_runner,
    put,
    "/api/v1/runners/{runner_id}",
    params(("runner_id" = i64, Path)),
    request_body = UpdateRunner,
    responses(
        (status = 200, body = Runner),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_runner,
    delete,
    "/api/v1/runners/{runner_id}",
    params(("runner_id" = i64, Path)),
    responses(
        (status = 204),
        (status = 403, description = "Forbidden"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    reset_project_registration_token,
    post,
    "/api/v1/projects/{id}/runners/reset_registration_token",
    params(("id" = String, Path)),
    responses(
        (status = 201, body = RegistrationToken),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    reset_group_registration_token,
    post,
    "/api/v1/groups/{id}/runners/reset_registration_token",
    params(("id" = String, Path)),
    responses(
        (status = 201, body = RegistrationToken),
        (status = 403, description = "Owner role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    reset_instance_registration_token,
    post,
    "/api/v1/runners/reset_registration_token",
    responses(
        (status = 201, body = RegistrationToken),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Administrator with sudo required"
        )
    )
);

// ---------------------------------------------------------------------------------------
// Variables.

endpoint!(
    project_variables,
    get,
    "/api/v1/projects/{id}/variables",
    params(("id" = String, Path), ("after" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<CiVariable>),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    inherited_variables,
    get,
    "/api/v1/projects/{id}/inherited_variables",
    params(("id" = String, Path), ("after" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<InheritedCiVariable>),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_project_variable,
    post,
    "/api/v1/projects/{id}/variables",
    params(("id" = String, Path)),
    request_body = CiVariableInput,
    responses(
        (status = 201, body = CiVariable),
        (
            status = 400,
            description = "Invalid input (key, masked value)"
        ),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (
            status = 409,
            description = "The key exists for this environment scope"
        )
    )
);
endpoint!(
    update_project_variable,
    put,
    "/api/v1/projects/{id}/variables/{key}",
    params(("id" = String, Path), ("key" = String, Path), ("environment_scope" = Option<String>, Query)),
    request_body = CiVariableUpdate,
    responses(
        (status = 200, body = CiVariable),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_project_variable,
    delete,
    "/api/v1/projects/{id}/variables/{key}",
    params(("id" = String, Path), ("key" = String, Path), ("environment_scope" = Option<String>, Query)),
    responses(
        (status = 204),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    reveal_project_variable,
    post,
    "/api/v1/projects/{id}/variables/{key}/reveal",
    params(("id" = String, Path), ("key" = String, Path), ("environment_scope" = Option<String>, Query)),
    request_body = crate::contract::Reauthenticate,
    responses(
        (status = 200, body = RevealedCiVariable),
        (
            status = 401,
            description = "`code`: `wrong_password` or `session_expired`"
        ),
        (
            status = 403,
            description = "Maintainer role and a browser session required"
        ),
        (status = 404, description = "Not found"),
        (
            status = 429,
            description = "`code`: `account_locked`, `rate_limited` or `busy`"
        )
    )
);
endpoint!(
    group_variables,
    get,
    "/api/v1/groups/{id}/variables",
    params(("id" = String, Path), ("after" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<CiVariable>),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_group_variable,
    post,
    "/api/v1/groups/{id}/variables",
    params(("id" = String, Path)),
    request_body = CiVariableInput,
    responses(
        (status = 201, body = CiVariable),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "The key exists")
    )
);
endpoint!(
    update_group_variable,
    put,
    "/api/v1/groups/{id}/variables/{key}",
    params(("id" = String, Path), ("key" = String, Path), ("environment_scope" = Option<String>, Query)),
    request_body = CiVariableUpdate,
    responses(
        (status = 200, body = CiVariable),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_group_variable,
    delete,
    "/api/v1/groups/{id}/variables/{key}",
    params(("id" = String, Path), ("key" = String, Path), ("environment_scope" = Option<String>, Query)),
    responses(
        (status = 204),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    reveal_group_variable,
    post,
    "/api/v1/groups/{id}/variables/{key}/reveal",
    params(("id" = String, Path), ("key" = String, Path), ("environment_scope" = Option<String>, Query)),
    request_body = crate::contract::Reauthenticate,
    responses(
        (status = 200, body = RevealedCiVariable),
        (
            status = 401,
            description = "`code`: `wrong_password` or `session_expired`"
        ),
        (
            status = 403,
            description = "Maintainer role and a browser session required"
        ),
        (status = 404, description = "Not found"),
        (
            status = 429,
            description = "`code`: `account_locked`, `rate_limited` or `busy`"
        )
    )
);
endpoint!(
    instance_variables,
    get,
    "/api/v1/admin/ci/variables",
    params(("after" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<CiVariable>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Administrator with sudo required")
    )
);
endpoint!(
    create_instance_variable,
    post,
    "/api/v1/admin/ci/variables",
    request_body = CiVariableInput,
    responses(
        (status = 201, body = CiVariable),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Administrator with sudo required"
        ),
        (status = 409, description = "The key exists")
    )
);
endpoint!(
    update_instance_variable,
    put,
    "/api/v1/admin/ci/variables/{key}",
    params(("key" = String, Path)),
    request_body = CiVariableUpdate,
    responses(
        (status = 200, body = CiVariable),
        (status = 400, description = "Invalid input"),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Administrator with sudo required"
        ),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_instance_variable,
    delete,
    "/api/v1/admin/ci/variables/{key}",
    params(("key" = String, Path)),
    responses(
        (status = 204),
        (status = 401, description = "Authentication required"),
        (
            status = 403,
            description = "Administrator with sudo required"
        ),
        (status = 404, description = "Not found")
    )
);

// ---------------------------------------------------------------------------------------
// Schedules and triggers.

endpoint!(
    pipeline_schedules,
    get,
    "/api/v1/projects/{id}/pipeline_schedules",
    params(("id" = String, Path), ("after" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<PipelineSchedule>),
        (status = 403, description = "Developer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_pipeline_schedule,
    post,
    "/api/v1/projects/{id}/pipeline_schedules",
    params(("id" = String, Path)),
    request_body = PipelineScheduleInput,
    responses(
        (status = 201, body = PipelineSchedule),
        (status = 400, description = "Invalid cron, time zone or ref"),
        (
            status = 403,
            description = "Developer role and access to the protected ref required"
        ),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    pipeline_schedule,
    get,
    "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}",
    params(("id" = String, Path), ("schedule_id" = i64, Path)),
    responses(
        (status = 200, body = PipelineSchedule),
        (status = 403, description = "Developer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_pipeline_schedule,
    put,
    "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}",
    params(("id" = String, Path), ("schedule_id" = i64, Path)),
    request_body = PipelineScheduleInput,
    responses(
        (status = 200, body = PipelineSchedule),
        (status = 400, description = "Invalid input"),
        (
            status = 403,
            description = "Only the owner or a Maintainer may edit"
        ),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_pipeline_schedule,
    delete,
    "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}",
    params(("id" = String, Path), ("schedule_id" = i64, Path)),
    responses(
        (status = 204),
        (
            status = 403,
            description = "Only the owner or a Maintainer may delete"
        ),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    take_pipeline_schedule_ownership,
    post,
    "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}/take_ownership",
    params(("id" = String, Path), ("schedule_id" = i64, Path)),
    responses(
        (status = 200, body = PipelineSchedule),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    play_pipeline_schedule,
    post,
    "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}/play",
    params(("id" = String, Path), ("schedule_id" = i64, Path)),
    responses(
        (status = 201, body = Pipeline),
        (status = 400, description = "No pipeline for this ref"),
        (
            status = 403,
            description = "Developer role and access to the protected ref required"
        ),
        (status = 404, description = "Not found"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    create_schedule_variable,
    post,
    "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}/variables",
    params(("id" = String, Path), ("schedule_id" = i64, Path)),
    request_body = PipelineVariableInput,
    responses(
        (status = 201, body = ScheduleVariable),
        (status = 400, description = "Invalid input"),
        (
            status = 403,
            description = "Only the owner or a Maintainer may edit"
        ),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_schedule_variable,
    delete,
    "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}/variables/{key}",
    params(
        ("id" = String, Path),
        ("schedule_id" = i64, Path),
        ("key" = String, Path)
    ),
    responses(
        (status = 204),
        (
            status = 403,
            description = "Only the owner or a Maintainer may edit"
        ),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    triggers,
    get,
    "/api/v1/projects/{id}/triggers",
    params(("id" = String, Path), ("after" = Option<i64>, Query)),
    responses(
        (status = 200, body = Vec<TriggerToken>),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    create_trigger,
    post,
    "/api/v1/projects/{id}/triggers",
    params(("id" = String, Path)),
    request_body = CreateTrigger,
    responses(
        (status = 201, body = TriggerToken),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    delete_trigger,
    delete,
    "/api/v1/projects/{id}/triggers/{trigger_id}",
    params(("id" = String, Path), ("trigger_id" = i64, Path)),
    responses(
        (status = 204),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    trigger_pipeline,
    post,
    "/api/v1/projects/{id}/trigger/pipeline",
    params(("id" = i64, Path)),
    request_body = TriggerPipeline,
    responses(
        (status = 201, body = Pipeline),
        (
            status = 400,
            description = "Invalid input or no pipeline for this ref"
        ),
        (status = 404, description = "Unknown project or token"),
        (status = 429, description = "Rate limited")
    )
);

// ---------------------------------------------------------------------------------------
// Commit statuses, badge, lint, settings.

endpoint!(
    commit_statuses,
    get,
    "/api/v1/projects/{id}/statuses/{sha}",
    params(("id" = String, Path), ("sha" = String, Path), ("after" = Option<i64>, Query)),
    responses((status = 200, body = Vec<CommitStatus>), (status = 404, description = "Not found"))
);
endpoint!(
    create_commit_status,
    post,
    "/api/v1/projects/{id}/statuses/{sha}",
    params(("id" = String, Path), ("sha" = String, Path)),
    request_body = CreateCommitStatus,
    responses(
        (status = 201, body = CommitStatus),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Developer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    pipeline_badge,
    get,
    "/api/v1/projects/{id}/badges/pipeline.svg",
    params(("id" = String, Path), ("ref" = Option<String>, Query)),
    responses(
        (status = 200, description = "SVG badge", content_type = "image/svg+xml"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    ci_lint,
    post,
    "/api/v1/projects/{id}/ci/lint",
    params(("id" = String, Path)),
    request_body = LintInput,
    responses(
        (status = 200, body = LintResult),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Developer role required"),
        (
            status = 404,
            description = "Not found or no configuration at the ref"
        ),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    ci_settings,
    get,
    "/api/v1/projects/{id}/ci/settings",
    params(("id" = String, Path)),
    responses(
        (status = 200, body = CiSettings),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    update_ci_settings,
    put,
    "/api/v1/projects/{id}/ci/settings",
    params(("id" = String, Path)),
    request_body = UpdateCiSettings,
    responses(
        (status = 200, body = CiSettings),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Maintainer role required"),
        (status = 404, description = "Not found"),
        (status = 409, description = "Archived project")
    )
);

// ---------------------------------------------------------------------------------------
// Runner protocol.

endpoint!(
    runner_register,
    post,
    "/api/v1/runner/register",
    request_body = RunnerRegister,
    responses(
        (status = 201, body = RunnerRegistered),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Invalid registration token"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    runner_verify,
    post,
    "/api/v1/runner/verify",
    request_body = RunnerToken,
    responses(
        (status = 200, body = RunnerVerified),
        (status = 403, description = "Invalid runner token"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    runner_unregister,
    delete,
    "/api/v1/runner",
    request_body = RunnerToken,
    responses(
        (status = 204),
        (status = 403, description = "Invalid runner token"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    runner_request_job,
    post,
    "/api/v1/runner/jobs/request",
    request_body = JobRequest,
    responses(
        (
            status = 201,
            body = RunnerJob,
            description = "A job; the `X-BiGit-Last-Update` header carries the queue cursor"
        ),
        (
            status = 204,
            description = "No job within the long-poll window (≤50 s); at once for a paused runner or `capacity: 0`"
        ),
        (status = 403, description = "Invalid runner token"),
        (status = 429, description = "Rate limited")
    )
);
endpoint!(
    runner_update_job,
    put,
    "/api/v1/runner/jobs/{job_id}",
    params(("job_id" = i64, Path)),
    request_body = JobUpdate,
    responses(
        (
            status = 200,
            body = JobUpdated,
            description = "`Job-Status` header: the server-side state"
        ),
        (status = 400, description = "Invalid input"),
        (
            status = 403,
            description = "Invalid job token or the job is no longer running (`Job-Status` header)"
        )
    )
);
endpoint!(
    runner_trace,
    patch,
    "/api/v1/runner/jobs/{job_id}/trace",
    params(
        ("job_id" = i64, Path),
        ("JOB-TOKEN" = String, Header),
        ("Content-Range" = String, Header, description = "`bytes <start>-<end>`, end inclusive")
    ),
    request_body(content = Vec<u8>, content_type = "text/plain"),
    responses(
        (status = 202, description = "Accepted; `Range: 0-<size>`, `Job-Status` and `X-BiGit-Trace-Update-Interval` headers"),
        (status = 400, description = "Invalid Content-Range"),
        (status = 403, description = "Invalid job token or the job is no longer running (`Job-Status` header)"),
        (status = 413, description = "Chunk too large"),
        (status = 416, description = "Offset mismatch; resend from `Range: 0-<size>`")
    )
);
endpoint!(
    runner_upload_artifacts,
    post,
    "/api/v1/runner/jobs/{job_id}/artifacts",
    params(
        ("job_id" = i64, Path),
        ("JOB-TOKEN" = String, Header),
        ("artifact_type" = Option<String>, Query, description = "`archive` (default) or `junit`"),
        ("artifact_format" = Option<String>, Query, description = "`zip` (archive) or `gzip` (junit)"),
        ("expire_in" = Option<String>, Query)
    ),
    request_body(content = Vec<u8>, content_type = "multipart/form-data", description = "One `file` part"),
    responses(
        (status = 201, description = "Stored"),
        (status = 400, description = "Invalid input"),
        (status = 403, description = "Invalid job token or the job is no longer running"),
        (status = 413, description = "Too large")
    )
);
endpoint!(
    runner_download_artifacts,
    get,
    "/api/v1/runner/jobs/{job_id}/artifacts",
    params(("job_id" = i64, Path), ("JOB-TOKEN" = String, Header)),
    responses(
        (
            status = 200,
            description = "The archive",
            content_type = "application/zip"
        ),
        (status = 403, description = "Invalid job token"),
        (status = 404, description = "Not found")
    )
);
endpoint!(
    runner_get_cache,
    get,
    "/api/v1/runner/cache/{project_id}/{key}",
    params(
        ("project_id" = i64, Path),
        ("key" = String, Path),
        ("JOB-TOKEN" = String, Header)
    ),
    responses(
        (
            status = 200,
            description = "The cache archive (zstd tar)",
            content_type = "application/zstd"
        ),
        (status = 403, description = "Invalid job token"),
        (status = 404, description = "No cache")
    )
);
endpoint!(
    runner_put_cache,
    put,
    "/api/v1/runner/cache/{project_id}/{key}",
    params(("project_id" = i64, Path), ("key" = String, Path), ("JOB-TOKEN" = String, Header)),
    request_body(content = Vec<u8>, content_type = "application/zstd"),
    responses(
        (status = 201, description = "Stored"),
        (status = 400, description = "Invalid key"),
        (status = 403, description = "Invalid job token"),
        (status = 413, description = "Too large")
    )
);

#[derive(OpenApi)]
#[openapi(
    paths(
        pipelines,
        create_pipeline,
        pipeline,
        delete_pipeline,
        retry_pipeline,
        cancel_pipeline,
        pipeline_jobs,
        project_jobs,
        project_artifacts,
        job,
        retry_job,
        cancel_job,
        play_job,
        erase_job,
        job_trace,
        job_artifacts,
        job_artifacts_tree,
        job_artifact_file,
        ref_artifact_file,
        keep_job_artifacts,
        delete_job_artifacts,
        pipeline_test_report,
        pipeline_test_report_summary,
        job_test_report,
        merge_request_test_report,
        merge_request_pipelines,
        merge_when_pipeline_succeeds,
        cancel_merge_when_pipeline_succeeds,
        project_runners,
        group_runners,
        admin_ci_pipelines,
        admin_ci_jobs,
        instance_runners,
        update_runner,
        delete_runner,
        reset_project_registration_token,
        reset_group_registration_token,
        reset_instance_registration_token,
        project_variables,
        inherited_variables,
        create_project_variable,
        update_project_variable,
        delete_project_variable,
        group_variables,
        create_group_variable,
        update_group_variable,
        reveal_project_variable,
        reveal_group_variable,
        delete_group_variable,
        instance_variables,
        create_instance_variable,
        update_instance_variable,
        delete_instance_variable,
        pipeline_schedules,
        create_pipeline_schedule,
        pipeline_schedule,
        update_pipeline_schedule,
        delete_pipeline_schedule,
        take_pipeline_schedule_ownership,
        play_pipeline_schedule,
        create_schedule_variable,
        delete_schedule_variable,
        triggers,
        create_trigger,
        delete_trigger,
        trigger_pipeline,
        commit_statuses,
        create_commit_status,
        pipeline_badge,
        ci_lint,
        ci_settings,
        update_ci_settings,
        runner_register,
        runner_verify,
        runner_unregister,
        runner_request_job,
        runner_update_job,
        runner_trace,
        runner_upload_artifacts,
        runner_download_artifacts,
        runner_get_cache,
        runner_put_cache
    ),
    components(schemas(
        CiUser,
        Stage,
        Pipeline,
        PipelineVariableInput,
        CreatePipeline,
        JobRunner,
        JobPipeline,
        ArtifactsFile,
        JobArtifact,
        Job,
        JobTrace,
        ArtifactEntry,
        ArtifactTree,
        TestCase,
        TestSuite,
        TestReport,
        TestTotals,
        TestSuiteSummary,
        TestReportSummary,
        MergeRequestTestReport,
        AdminCiPipeline,
        AdminCiJob,
        Runner,
        UpdateRunner,
        RegistrationToken,
        CiVariable,
        InheritedCiVariable,
        RevealedCiVariable,
        CiVariableInput,
        CiVariableUpdate,
        ScheduleVariable,
        PipelineSchedule,
        PipelineScheduleInput,
        TriggerToken,
        CreateTrigger,
        TriggerPipeline,
        CommitStatus,
        CreateCommitStatus,
        CiSettings,
        UpdateCiSettings,
        LintInput,
        LintMessage,
        LintInclude,
        LintJob,
        LintResult,
        RunnerRegister,
        RunnerRegistered,
        RunnerToken,
        RunnerVerified,
        JobRequest,
        RunnerJob,
        JobUpdate,
        JobUpdated
    ))
)]
pub struct CiApi;

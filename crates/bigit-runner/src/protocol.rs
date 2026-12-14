//! Wire types for the runner protocol (CI_SPEC.md §5).
//!
//! These types are the runner's side of the contract. Field names and JSON
//! shapes follow CI_SPEC.md §5 exactly; anything the spec leaves open is
//! documented on the item. Unknown fields are ignored so the server can add
//! fields without breaking older runners.

use crate::secret::Secret;
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

/// Header carrying the per-job token on trace, artifact and cache requests.
pub const JOB_TOKEN_HEADER: &str = "JOB-TOKEN";
/// Response header with the job's remote state (`running|canceling|canceled`).
pub const JOB_STATUS_HEADER: &str = "Job-Status";
/// Response header with the trace update interval the server wants, in seconds.
pub const TRACE_INTERVAL_HEADER: &str = "X-BiGit-Trace-Update-Interval";
/// Optional response header on `jobs/request` carrying the next `last_update` cursor.
pub const LAST_UPDATE_HEADER: &str = "X-BiGit-Last-Update";

pub const REGISTER_PATH: &str = "/api/v1/runner/register";
pub const VERIFY_PATH: &str = "/api/v1/runner/verify";
pub const UNREGISTER_PATH: &str = "/api/v1/runner";
pub const REQUEST_JOB_PATH: &str = "/api/v1/runner/jobs/request";

pub fn job_path(job_id: i64) -> String {
    format!("/api/v1/runner/jobs/{job_id}")
}

pub fn trace_path(job_id: i64) -> String {
    format!("/api/v1/runner/jobs/{job_id}/trace")
}

pub fn artifacts_path(job_id: i64) -> String {
    format!("/api/v1/runner/jobs/{job_id}/artifacts")
}

/// `/api/v1/runner/cache/:project_id/:key` with the key percent-encoded as one
/// path segment.
pub fn cache_path(project_id: i64, key: &str) -> String {
    let key = percent_encoding::utf8_percent_encode(key, PATH_SEGMENT);
    format!("/api/v1/runner/cache/{project_id}/{key}")
}

const PATH_SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// `Content-Range` value for a trace chunk: `bytes <start>-<end>` with an
/// inclusive end, as in HTTP. A chunk must not be empty.
pub fn content_range(start: u64, len: u64) -> String {
    debug_assert!(len > 0);
    format!("bytes {}-{}", start, start + len - 1)
}

/// Parses the server's trace length from a `Range` header of a trace response.
///
/// GitLab answers with `Range: 0-<size>` where `<size>` is the number of bytes
/// it holds, which is the offset the runner must continue from. `bytes=` and
/// `bytes ` prefixes are accepted as well.
pub fn parse_trace_range(value: &str) -> Option<u64> {
    let v = value.trim();
    let v = v
        .strip_prefix("bytes=")
        .or_else(|| v.strip_prefix("bytes "))
        .unwrap_or(v);
    let (start, end) = v.split_once('-')?;
    if start.trim() != "0" {
        return None;
    }
    end.trim().parse().ok()
}

// ---------------------------------------------------------------- register --

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegisterRequest {
    pub registration_token: Secret,
    pub description: String,
    pub tags: Vec<String>,
    pub run_untagged: bool,
    pub executors: Vec<String>,
    pub max_concurrent: u32,
    pub version: String,
    pub platform: String,
    pub architecture: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegisterResponse {
    pub id: i64,
    pub token: Secret,
}

/// Body of `POST /runner/verify` and `DELETE /runner` (API.md lists both
/// endpoints without a body; this follows GitLab's `{token}` shape).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunnerTokenRequest {
    pub token: Secret,
}

// ------------------------------------------------------------- request job --

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobRequest {
    pub token: Secret,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_update: Option<String>,
    pub executors: Vec<String>,
    pub capacity: u32,
}

/// The job payload returned with `201` by `POST /runner/jobs/request`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobPayload {
    pub id: i64,
    pub token: Secret,
    pub pipeline: PipelineInfo,
    pub project: ProjectInfo,
    pub git: GitInfo,
    pub executor: String,
    #[serde(default)]
    pub image: Option<Image>,
    #[serde(default)]
    pub services: Vec<Service>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
    #[serde(default)]
    pub cache: Vec<Cache>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    /// Job timeout in seconds (already the minimum of job, project and runner limits).
    pub timeout: u64,
    #[serde(default)]
    pub features: Features,
    /// AI tasks (`executor: agent`): what the agent does (AI_AGENTS.md §2).
    #[serde(default)]
    pub agent: Option<bigit_core::ai::AgentTask>,
}

impl JobPayload {
    pub fn step(&self, name: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.name == name)
    }

    pub fn variable(&self, key: &str) -> Option<&Variable> {
        self.variables.iter().rev().find(|v| v.key == key)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PipelineInfo {
    pub id: i64,
    pub iid: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectInfo {
    pub id: i64,
    pub full_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GitInfo {
    /// Clone URL. It embeds the job token as `gitlab-ci-token:<token>@`, so it is
    /// a secret. The runner strips the credentials before handing it to git.
    pub repo_url: Secret,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub sha: String,
    #[serde(default)]
    pub before_sha: Option<String>,
    #[serde(default)]
    pub refspecs: Vec<String>,
    /// `0` means a full clone.
    #[serde(default)]
    pub depth: u32,
    #[serde(default)]
    pub strategy: GitStrategy,
    #[serde(default)]
    pub submodule_strategy: SubmoduleStrategy,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GitStrategy {
    #[default]
    Fetch,
    Clone,
    None,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SubmoduleStrategy {
    #[default]
    None,
    Normal,
    Recursive,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum PullPolicy {
    #[serde(rename = "always")]
    Always,
    #[serde(rename = "if-not-present")]
    IfNotPresent,
    #[serde(rename = "never")]
    Never,
}

impl fmt::Display for PullPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PullPolicy::Always => "always",
            PullPolicy::IfNotPresent => "if-not-present",
            PullPolicy::Never => "never",
        })
    }
}

/// Accepts `"always"` as well as `["always", "if-not-present"]`.
pub fn one_or_many<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany<T> {
        One(T),
        Many(Vec<T>),
    }
    Ok(match Option::<OneOrMany<T>>::deserialize(deserializer)? {
        None => Vec::new(),
        Some(OneOrMany::One(v)) => vec![v],
        Some(OneOrMany::Many(v)) => v,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Image {
    pub name: String,
    #[serde(default)]
    pub entrypoint: Option<Vec<String>>,
    #[serde(default, deserialize_with = "one_or_many")]
    pub pull_policy: Vec<PullPolicy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Service {
    pub name: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub entrypoint: Option<Vec<String>>,
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub variables: Vec<Variable>,
}

/// Step names used by the server: `script` (before_script + script) and
/// `after_script`.
pub const STEP_SCRIPT: &str = "script";
pub const STEP_AFTER_SCRIPT: &str = "after_script";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Step {
    pub name: String,
    #[serde(default)]
    pub script: Vec<String>,
    #[serde(default)]
    pub when: When,
    /// Seconds.
    #[serde(default)]
    pub timeout: u64,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum When {
    #[default]
    OnSuccess,
    OnFailure,
    Always,
}

impl When {
    /// Whether something with this `when` runs after a job that succeeded or not.
    pub fn applies(self, job_succeeded: bool) -> bool {
        match self {
            When::OnSuccess => job_succeeded,
            When::OnFailure => !job_succeeded,
            When::Always => true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Variable {
    pub key: String,
    pub value: Secret,
    #[serde(default)]
    pub masked: bool,
    #[serde(default)]
    pub file: bool,
}

impl fmt::Debug for Variable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Variable")
            .field("key", &self.key)
            .field("masked", &self.masked)
            .field("file", &self.file)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Artifact {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub when: When,
    #[serde(default)]
    pub expire_in: Option<String>,
    #[serde(default)]
    pub reports: ArtifactReports,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ArtifactReports {
    #[serde(default)]
    pub junit: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Cache {
    pub key: String,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub policy: CachePolicy,
    #[serde(default)]
    pub when: When,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CachePolicy {
    Pull,
    Push,
    #[default]
    PullPush,
}

impl CachePolicy {
    pub fn pulls(self) -> bool {
        matches!(self, CachePolicy::Pull | CachePolicy::PullPush)
    }
    pub fn pushes(self) -> bool {
        matches!(self, CachePolicy::Push | CachePolicy::PullPush)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Dependency {
    pub job_id: i64,
    pub name: String,
    #[serde(default)]
    pub artifact_file: Option<ArtifactFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArtifactFile {
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Features {
    #[serde(default)]
    pub trace_sections: bool,
    #[serde(default)]
    pub masking: bool,
}

// ------------------------------------------------------------ update state --

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Running,
    Success,
    Failed,
    /// Sent after the server asked the runner to cancel the job (CI_SPEC lists
    /// only `success|failed`; `canceled` is the runner's acknowledgement).
    Canceled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
    ScriptFailure,
    RunnerSystemFailure,
    StuckOrTimeoutFailure,
    UnknownFailure,
}

/// Body of `PUT /api/v1/runner/jobs/:id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobUpdate {
    pub token: Secret,
    pub state: JobState,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub failure_reason: Option<FailureReason>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub exit_code: Option<i32>,
    /// `crc32:<8 lowercase hex digits>` over the complete (masked) trace.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub checksum: Option<String>,
}

pub fn trace_checksum(crc: u32) -> String {
    format!("crc32:{crc:08x}")
}

/// The job's state on the server, as reported on trace and state responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteState {
    Running,
    Canceling,
    Canceled,
    /// Anything else the server may report (for example `failed` after a
    /// stuck-job sweep). The runner stops the job in that case too.
    Other,
}

impl RemoteState {
    pub fn parse(value: &str) -> RemoteState {
        match value.trim() {
            "running" | "pending" => RemoteState::Running,
            "canceling" => RemoteState::Canceling,
            "canceled" => RemoteState::Canceled,
            _ => RemoteState::Other,
        }
    }

    pub fn should_stop(self) -> bool {
        !matches!(self, RemoteState::Running)
    }
}

/// Optional JSON body of a trace response (`{"remote_state": "..."}`, API.md).
#[derive(Debug, Clone, Deserialize)]
pub struct TraceResponseBody {
    #[serde(default)]
    pub remote_state: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The literal register example of CI_SPEC.md §5.
    const REGISTER_EXAMPLE: &str = r#"{"registration_token":"bgrt_...","description":"build-01","tags":["docker","linux"],
 "run_untagged":false,"executors":["docker","shell"],"max_concurrent":4,
 "version":"1.0.0","platform":"linux","architecture":"amd64"}"#;

    /// The literal job payload example of CI_SPEC.md §5.
    const JOB_EXAMPLE: &str = r#"{
  "id": 9876, "token": "bgj_...",
  "pipeline": {"id": 55, "iid": 12},
  "project": {"id": 7, "full_path": "team/api"},
  "git": {"repo_url": "https://gitlab-ci-token:bgj_...@bigit.nshub.net/team/api.git",
          "ref": "main", "sha": "abc...", "before_sha": "...", "refspecs": ["+refs/heads/main:refs/remotes/origin/main"],
          "depth": 20, "strategy": "fetch", "submodule_strategy": "none"},
  "executor": "docker",
  "image": {"name": "rust:1.83", "entrypoint": null, "pull_policy": ["always","if-not-present"]},
  "services": [{"name": "postgres:16", "alias": "db", "variables": []}],
  "steps": [{"name": "script", "script": ["cargo test"], "when": "on_success", "timeout": 3600},
            {"name": "after_script", "script": ["echo done"], "when": "always", "timeout": 300}],
  "variables": [{"key": "CI_JOB_ID", "value": "9876", "masked": false, "file": false}],
  "artifacts": [{"name": "default", "paths": ["target/release/app"], "exclude": [], "when": "on_success",
                 "expire_in": "1 week", "reports": {"junit": ["report.xml"]}}],
  "cache": [{"key": "cargo-abc123", "paths": ["target/", ".cargo/"], "policy": "pull-push", "when": "on_success"}],
  "dependencies": [{"job_id": 9870, "name": "build", "artifact_file": {"size": 1234}}],
  "timeout": 3600,
  "features": {"trace_sections": true, "masking": true}
}"#;

    #[test]
    fn register_example_round_trips() {
        let req: RegisterRequest = serde_json::from_str(REGISTER_EXAMPLE).unwrap();
        assert_eq!(req.registration_token.expose(), "bgrt_...");
        assert_eq!(req.tags, vec!["docker", "linux"]);
        assert_eq!(req.executors, vec!["docker", "shell"]);
        assert_eq!(req.max_concurrent, 4);
        let back: serde_json::Value = serde_json::to_value(&req).unwrap();
        let orig: serde_json::Value = serde_json::from_str(REGISTER_EXAMPLE).unwrap();
        assert_eq!(back, orig);
        let resp: RegisterResponse =
            serde_json::from_str(r#"{"id": 12, "token": "bgr_..."}"#).unwrap();
        assert_eq!(resp.id, 12);
        assert_eq!(resp.token.expose(), "bgr_...");
    }

    #[test]
    fn job_request_example_round_trips() {
        let text =
            r#"{"token":"bgr_...","last_update":"<cursor>","executors":["docker"],"capacity":3}"#;
        let req: JobRequest = serde_json::from_str(text).unwrap();
        assert_eq!(req.capacity, 3);
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            serde_json::from_str::<serde_json::Value>(text).unwrap()
        );
        let no_cursor = JobRequest {
            token: Secret::new("bgr_x"),
            last_update: None,
            executors: vec!["docker".into()],
            capacity: 1,
        };
        assert_eq!(
            serde_json::to_string(&no_cursor).unwrap(),
            r#"{"token":"bgr_x","executors":["docker"],"capacity":1}"#
        );
    }

    #[test]
    fn job_payload_example_parses() {
        let job: JobPayload = serde_json::from_str(JOB_EXAMPLE).unwrap();
        assert_eq!(job.id, 9876);
        assert_eq!(job.token.expose(), "bgj_...");
        assert_eq!(job.pipeline, PipelineInfo { id: 55, iid: 12 });
        assert_eq!(job.project.full_path, "team/api");
        assert_eq!(job.git.git_ref, "main");
        assert_eq!(job.git.depth, 20);
        assert_eq!(job.git.strategy, GitStrategy::Fetch);
        assert_eq!(job.git.submodule_strategy, SubmoduleStrategy::None);
        let image = job.image.as_ref().unwrap();
        assert_eq!(image.name, "rust:1.83");
        assert_eq!(image.entrypoint, None);
        assert_eq!(
            image.pull_policy,
            vec![PullPolicy::Always, PullPolicy::IfNotPresent]
        );
        assert_eq!(job.services[0].alias.as_deref(), Some("db"));
        let script = job.step(STEP_SCRIPT).unwrap();
        assert_eq!(script.script, vec!["cargo test"]);
        assert_eq!(script.when, When::OnSuccess);
        let after = job.step(STEP_AFTER_SCRIPT).unwrap();
        assert_eq!(after.when, When::Always);
        assert_eq!(after.timeout, 300);
        assert_eq!(job.variable("CI_JOB_ID").unwrap().value.expose(), "9876");
        let art = &job.artifacts[0];
        assert_eq!(art.expire_in.as_deref(), Some("1 week"));
        assert_eq!(art.reports.junit, vec!["report.xml"]);
        assert_eq!(job.cache[0].policy, CachePolicy::PullPush);
        assert_eq!(
            job.dependencies[0].artifact_file.as_ref().unwrap().size,
            1234
        );
        assert!(job.features.trace_sections && job.features.masking);
        // Serializing and parsing again is lossless.
        let again: JobPayload =
            serde_json::from_str(&serde_json::to_string(&job).unwrap()).unwrap();
        assert_eq!(again, job);
    }

    #[test]
    fn job_payload_debug_hides_secrets() {
        let job: JobPayload = serde_json::from_str(JOB_EXAMPLE).unwrap();
        let dbg = format!("{job:?}");
        assert!(!dbg.contains("bgj_"), "{dbg}");
    }

    #[test]
    fn pull_policy_accepts_a_single_string() {
        let image: Image =
            serde_json::from_str(r#"{"name":"alpine","pull_policy":"never"}"#).unwrap();
        assert_eq!(image.pull_policy, vec![PullPolicy::Never]);
        let image: Image = serde_json::from_str(r#"{"name":"alpine"}"#).unwrap();
        assert!(image.pull_policy.is_empty());
    }

    #[test]
    fn update_state_example_round_trips() {
        let text = r#"{"token":"bgj_...","state":"failed","failure_reason":"script_failure","exit_code":1,"checksum":"crc32:..."}"#;
        let upd: JobUpdate = serde_json::from_str(text).unwrap();
        assert_eq!(upd.state, JobState::Failed);
        assert_eq!(upd.failure_reason, Some(FailureReason::ScriptFailure));
        assert_eq!(
            serde_json::to_value(&upd).unwrap(),
            serde_json::from_str::<serde_json::Value>(text).unwrap()
        );
        let running = JobUpdate {
            token: Secret::new("t"),
            state: JobState::Running,
            failure_reason: None,
            exit_code: None,
            checksum: None,
        };
        assert_eq!(
            serde_json::to_string(&running).unwrap(),
            r#"{"token":"t","state":"running"}"#
        );
        assert_eq!(trace_checksum(0xab), "crc32:000000ab");
    }

    #[test]
    fn ranges() {
        assert_eq!(content_range(0, 100), "bytes 0-99");
        assert_eq!(content_range(100, 1), "bytes 100-100");
        assert_eq!(parse_trace_range("0-42"), Some(42));
        assert_eq!(parse_trace_range("bytes=0-42"), Some(42));
        assert_eq!(parse_trace_range("bytes 0-0"), Some(0));
        assert_eq!(parse_trace_range("5-42"), None);
        assert_eq!(parse_trace_range("garbage"), None);
    }

    #[test]
    fn paths() {
        assert_eq!(job_path(5), "/api/v1/runner/jobs/5");
        assert_eq!(trace_path(5), "/api/v1/runner/jobs/5/trace");
        assert_eq!(artifacts_path(5), "/api/v1/runner/jobs/5/artifacts");
        assert_eq!(
            cache_path(7, "cargo-abc123"),
            "/api/v1/runner/cache/7/cargo-abc123"
        );
        assert_eq!(
            cache_path(7, "a/../b c"),
            "/api/v1/runner/cache/7/a%2F..%2Fb%20c"
        );
    }

    #[test]
    fn remote_state() {
        assert!(!RemoteState::parse("running").should_stop());
        assert!(RemoteState::parse("canceling").should_stop());
        assert!(RemoteState::parse("canceled").should_stop());
        assert!(RemoteState::parse("failed").should_stop());
    }
}

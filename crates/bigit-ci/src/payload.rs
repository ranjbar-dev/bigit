//! The job payload of `POST /api/v1/runner/jobs/request` (CI_SPEC §5), shared by the
//! server (which builds it) and `bigit-runner` (which deserializes it).
//!
//! `Debug` implementations redact the job token, the clone URL credentials and masked
//! variable values.

use serde::{Deserialize, Serialize};

use crate::config::{CacheKey, Executor, PullPolicy, UploadWhen};
use crate::limits::AFTER_SCRIPT_TIMEOUT_SECS;
use crate::plan::PlannedJob;
use crate::predefined::{GitStrategy, SubmoduleStrategy};
use crate::vars::Variable;

/// `pipeline` field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineRef {
    /// Pipeline id.
    pub id: i64,
    /// Per-project pipeline number.
    pub iid: i64,
}

/// `project` field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRef {
    /// Project id.
    pub id: i64,
    /// Full path.
    pub full_path: String,
}

/// `git` field.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitInfo {
    /// Clone URL with `gitlab-ci-token:<job token>@` credentials.
    pub repo_url: String,
    /// Branch or tag name.
    #[serde(rename = "ref")]
    pub git_ref: String,
    /// Commit to check out.
    pub sha: String,
    /// Previous tip of the ref.
    pub before_sha: String,
    /// Refspecs to fetch.
    pub refspecs: Vec<String>,
    /// Fetch depth (0 = full).
    pub depth: u32,
    /// `fetch`, `clone` or `none`.
    pub strategy: GitStrategy,
    /// `none`, `normal` or `recursive`.
    pub submodule_strategy: SubmoduleStrategy,
}

impl std::fmt::Debug for GitInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitInfo")
            .field("repo_url", &redact_url(&self.repo_url))
            .field("ref", &self.git_ref)
            .field("sha", &self.sha)
            .field("before_sha", &self.before_sha)
            .field("refspecs", &self.refspecs)
            .field("depth", &self.depth)
            .field("strategy", &self.strategy)
            .field("submodule_strategy", &self.submodule_strategy)
            .finish()
    }
}

fn redact_url(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(s), Some(at)) if at > s => format!("{}[REDACTED]{}", &url[..s + 3], &url[at..]),
        _ => url.to_owned(),
    }
}

/// `image` field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImagePayload {
    /// Image reference.
    pub name: String,
    /// Entrypoint override (`null`: image default).
    pub entrypoint: Option<Vec<String>>,
    /// Allowed pull policies.
    pub pull_policy: Vec<PullPolicy>,
}

/// `services` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServicePayload {
    /// Image reference.
    pub name: String,
    /// Network alias.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Entrypoint override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<Vec<String>>,
    /// Command override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// Service variables.
    pub variables: Vec<RunnerVariable>,
}

/// `steps` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// `script` or `after_script`.
    pub name: String,
    /// Commands.
    pub script: Vec<String>,
    /// `on_success` or `always`.
    pub when: String,
    /// Step timeout in seconds.
    pub timeout: u64,
}

/// `variables` entry. `raw` (not expanded) is a BiGit extension of the CI_SPEC example.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerVariable {
    /// Name.
    pub key: String,
    /// Value (file content for file variables).
    pub value: String,
    /// Redact in logs.
    pub masked: bool,
    /// Write to a file and set the variable to its path.
    pub file: bool,
    /// Do not expand `$` references.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub raw: bool,
}

impl std::fmt::Debug for RunnerVariable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value: &dyn std::fmt::Debug = if self.masked {
            &"[REDACTED]"
        } else {
            &self.value
        };
        f.debug_struct("RunnerVariable")
            .field("key", &self.key)
            .field("value", value)
            .field("masked", &self.masked)
            .field("file", &self.file)
            .field("raw", &self.raw)
            .finish()
    }
}

impl From<&Variable> for RunnerVariable {
    fn from(v: &Variable) -> Self {
        RunnerVariable {
            key: v.key.clone(),
            value: v.value.clone(),
            masked: v.masked,
            file: v.file,
            raw: v.raw,
        }
    }
}

/// `artifacts:reports` in the payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ReportsPayload {
    /// JUnit report paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub junit: Vec<String>,
}

/// `artifacts` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactPayload {
    /// Archive name (runner-expanded; `default` when unset).
    pub name: String,
    /// Paths.
    pub paths: Vec<String>,
    /// Exclusions.
    pub exclude: Vec<String>,
    /// When to upload.
    pub when: UploadWhen,
    /// Expiry as written (`null`: instance default).
    pub expire_in: Option<String>,
    /// Include untracked files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untracked: bool,
    /// Reports.
    pub reports: ReportsPayload,
}

/// `cache` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachePayload {
    /// Resolved key.
    pub key: String,
    /// Paths.
    pub paths: Vec<String>,
    /// `pull`, `push`, `pull-push` (or a `$VARIABLE` the runner resolves).
    pub policy: String,
    /// When to save.
    pub when: UploadWhen,
    /// Cache untracked files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untracked: bool,
}

/// Size of a dependency's artifact archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactFile {
    /// Bytes.
    pub size: u64,
}

/// `dependencies` entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyPayload {
    /// Job id to download from.
    pub job_id: i64,
    /// Job name.
    pub name: String,
    /// The archive, when the job produced one.
    pub artifact_file: Option<ArtifactFile>,
}

/// `features` field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Features {
    /// The UI understands section markers.
    pub trace_sections: bool,
    /// The runner must mask masked variables.
    pub masking: bool,
}

/// The whole job payload.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobPayload {
    /// Job id.
    pub id: i64,
    /// Job token (`bgj_…`).
    pub token: String,
    /// Pipeline.
    pub pipeline: PipelineRef,
    /// Project.
    pub project: ProjectRef,
    /// Checkout instructions.
    pub git: GitInfo,
    /// `docker`, `shell` or `agent` (the executor the runner picked for this job).
    pub executor: String,
    /// Job image (`null`: the runner's default image).
    pub image: Option<ImagePayload>,
    /// Services.
    pub services: Vec<ServicePayload>,
    /// Steps: `script` (before_script + script) and `after_script`.
    pub steps: Vec<Step>,
    /// Final variables (see [`crate::vars::assemble_job_variables`]).
    pub variables: Vec<RunnerVariable>,
    /// Artifacts to upload.
    pub artifacts: Vec<ArtifactPayload>,
    /// Caches.
    pub cache: Vec<CachePayload>,
    /// Artifacts to download.
    pub dependencies: Vec<DependencyPayload>,
    /// Job timeout in seconds.
    pub timeout: u64,
    /// Feature flags.
    pub features: Features,
}

impl std::fmt::Debug for JobPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobPayload")
            .field("id", &self.id)
            .field("token", &"[REDACTED]")
            .field("pipeline", &self.pipeline)
            .field("project", &self.project)
            .field("git", &self.git)
            .field("executor", &self.executor)
            .field("image", &self.image)
            .field("services", &self.services)
            .field("steps", &self.steps)
            .field("variables", &self.variables)
            .field("artifacts", &self.artifacts)
            .field("cache", &self.cache)
            .field("dependencies", &self.dependencies)
            .field("timeout", &self.timeout)
            .field("features", &self.features)
            .finish()
    }
}

/// Dispatch-time data the server supplies to [`build_payload`].
pub struct DispatchInfo {
    /// Job id.
    pub job_id: i64,
    /// Job token.
    pub token: String,
    /// Pipeline.
    pub pipeline: PipelineRef,
    /// Project.
    pub project: ProjectRef,
    /// Checkout instructions.
    pub git: GitInfo,
    /// The runner's executor for this job (`docker`, `shell`; `agent` for agent jobs).
    pub executor: String,
    /// Effective timeout (see [`PlannedJob::effective_timeout`]).
    pub timeout: u64,
    /// Final variables.
    pub variables: Vec<Variable>,
    /// Resolved artifact dependencies.
    pub dependencies: Vec<DependencyPayload>,
    /// One key per entry of [`PlannedJob::cache`]; `None` uses the literal key (and is
    /// required to be `Some` for `CacheKey::Files`, which only the server can compute).
    pub cache_keys: Vec<Option<String>>,
}

/// Why a payload could not be built.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PayloadError {
    /// A `cache:key:files` key was not resolved by the server.
    #[error("cache {0} uses `key:files` but no key was resolved")]
    UnresolvedCacheKey(usize),
    /// The planned executor and the dispatch executor disagree.
    #[error("an agent job can only run on the agent executor")]
    ExecutorMismatch,
}

/// Builds the runner payload for a planned job.
pub fn build_payload(job: &PlannedJob, info: DispatchInfo) -> Result<JobPayload, PayloadError> {
    if (job.executor == Executor::Agent) != (info.executor == "agent") {
        return Err(PayloadError::ExecutorMismatch);
    }
    let mut cache = Vec::with_capacity(job.cache.len());
    for (i, c) in job.cache.iter().enumerate() {
        let key = match (info.cache_keys.get(i).cloned().flatten(), &c.key) {
            (Some(k), _) => k,
            (None, CacheKey::Literal(k)) => k.clone(),
            (None, CacheKey::Files { .. }) => return Err(PayloadError::UnresolvedCacheKey(i)),
        };
        cache.push(CachePayload {
            key,
            paths: c.paths.clone(),
            policy: c.policy.clone(),
            when: c.when,
            untracked: c.untracked,
        });
    }
    let mut script = job.before_script.clone();
    script.extend(job.script.iter().cloned());
    let mut steps = vec![Step {
        name: "script".into(),
        script,
        when: "on_success".into(),
        timeout: info.timeout,
    }];
    if !job.after_script.is_empty() {
        steps.push(Step {
            name: "after_script".into(),
            script: job.after_script.clone(),
            when: "always".into(),
            timeout: AFTER_SCRIPT_TIMEOUT_SECS,
        });
    }
    let artifacts = job
        .artifacts
        .iter()
        .map(|a| ArtifactPayload {
            name: a.name.clone().unwrap_or_else(|| "default".into()),
            paths: a.paths.clone(),
            exclude: a.exclude.clone(),
            when: a.when,
            expire_in: a.expire_in.clone(),
            untracked: a.untracked,
            reports: ReportsPayload {
                junit: a.reports.junit.clone(),
            },
        })
        .collect();
    Ok(JobPayload {
        id: info.job_id,
        token: info.token,
        pipeline: info.pipeline,
        project: info.project,
        git: info.git,
        executor: info.executor,
        image: job.image.as_ref().map(|i| ImagePayload {
            name: i.name.clone(),
            entrypoint: i.entrypoint.clone(),
            pull_policy: i.pull_policy.clone(),
        }),
        services: job
            .services
            .iter()
            .map(|s| ServicePayload {
                name: s.name.clone(),
                alias: s.alias.clone(),
                entrypoint: s.entrypoint.clone(),
                command: s.command.clone(),
                variables: s
                    .variables
                    .iter()
                    .map(|v| RunnerVariable::from(&v.to_variable()))
                    .collect(),
            })
            .collect(),
        steps,
        variables: info.variables.iter().map(RunnerVariable::from).collect(),
        artifacts,
        cache,
        dependencies: info.dependencies,
        timeout: info.timeout,
        features: Features {
            trace_sections: true,
            masking: true,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_redaction() {
        assert_eq!(
            redact_url("https://gitlab-ci-token:bgj_x@h/p.git"),
            "https://[REDACTED]@h/p.git"
        );
        assert_eq!(redact_url("https://h/p.git"), "https://h/p.git");
    }
}

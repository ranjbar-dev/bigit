//! Executors: where and how job steps run.

pub mod docker;
#[cfg(unix)]
pub mod shell;

use crate::helper::{GitRequest, HelperAction, HelperRequest};
use crate::job::JobCtx;
use crate::protocol::{JobPayload, Step};
use crate::script::ScriptVar;
use crate::secret::Secret;
use std::future::Future;
use std::time::Duration;

/// Result of running one step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepResult {
    Exit(i32),
    TimedOut,
    Aborted,
    System(String),
}

/// Failure of a non-script phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhaseError {
    /// The job was aborted (cancel, timeout, shutdown).
    Aborted,
    /// Infrastructure failure (`runner_system_failure`).
    Failed(String),
    /// Caused by the job's own configuration, e.g. a disallowed image
    /// (`script_failure`).
    User(String),
}

pub trait Executor: Send + Sync + 'static {
    type Env: JobEnv;
    fn kind(&self) -> &'static str;
    /// Sets up the job environment (network, volume, services, directories).
    fn create(&self, ctx: &JobCtx) -> impl Future<Output = Result<Self::Env, PhaseError>> + Send;
}

pub trait JobEnv: Send {
    /// Sources, cache restore and dependency artifacts.
    fn prepare(&mut self, ctx: &JobCtx) -> impl Future<Output = Result<(), PhaseError>> + Send;
    /// Runs one step with its own time limit.
    fn run_step(
        &mut self,
        ctx: &JobCtx,
        step: &Step,
        limit: Duration,
    ) -> impl Future<Output = StepResult> + Send;
    /// Cache save and artifact upload.
    fn finish(
        &mut self,
        ctx: &JobCtx,
        succeeded: bool,
    ) -> impl Future<Output = Result<(), PhaseError>> + Send;
    /// Removes everything the job created. Must not fail.
    fn cleanup(self, ctx: &JobCtx) -> impl Future<Output = ()> + Send;
}

/// A variable as the job sees it.
pub struct JobVar {
    pub key: String,
    pub value: Secret,
    pub file: bool,
    pub masked: bool,
}

/// Validates the project path and returns `<builds_dir>/<full_path>`.
pub fn project_dir(builds_dir: &str, full_path: &str) -> Result<String, PhaseError> {
    let segments: Vec<&str> = full_path.split('/').collect();
    let ok = !full_path.is_empty()
        && segments.len() <= 20
        && segments.iter().all(|s| {
            !s.is_empty()
                && *s != "."
                && *s != ".."
                && !s.starts_with('.')
                && s.len() <= 255
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        });
    if !ok {
        return Err(PhaseError::Failed(format!(
            "invalid project path `{full_path}`"
        )));
    }
    Ok(format!(
        "{}/{}",
        builds_dir.trim_end_matches('/'),
        full_path
    ))
}

/// Expands `$VAR`, `${VAR}` and `$$` once (CI_SPEC §2: not recursive).
pub fn expand(value: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(value.len());
    let b = value.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'$' {
            let start = i;
            while i < b.len() && b[i] != b'$' {
                i += 1;
            }
            out.push_str(&value[start..i]);
            continue;
        }
        if i + 1 < b.len() && b[i + 1] == b'$' {
            out.push('$');
            i += 2;
            continue;
        }
        if i + 1 < b.len() && b[i + 1] == b'{' {
            if let Some(end) = value[i + 2..].find('}') {
                let name = &value[i + 2..i + 2 + end];
                if crate::script::valid_key(name) {
                    out.push_str(&lookup(name).unwrap_or_default());
                    i += 3 + end;
                    continue;
                }
            }
            out.push('$');
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut j = start;
        while j < b.len() && (b[j] == b'_' || b[j].is_ascii_alphanumeric()) {
            j += 1;
        }
        if j > start && !b[start].is_ascii_digit() {
            out.push_str(&lookup(&value[start..j]).unwrap_or_default());
            i = j;
        } else {
            out.push('$');
            i += 1;
        }
    }
    out
}

/// The job's variables plus the runner-defined ones, with one level of
/// `$VAR` expansion for plain variables. Masked and file variables are never
/// expanded, so secrets containing `$` stay intact.
pub fn job_vars(job: &JobPayload, project_dir: &str, builds_dir: &str) -> Vec<JobVar> {
    let mut vars: Vec<JobVar> = job
        .variables
        .iter()
        .filter(|v| !matches!(v.key.as_str(), "CI_PROJECT_DIR" | "CI_BUILDS_DIR"))
        .map(|v| JobVar {
            key: v.key.clone(),
            value: v.value.clone(),
            file: v.file,
            masked: v.masked,
        })
        .collect();
    let runner_defined = [
        ("CI_PROJECT_DIR", project_dir.to_owned()),
        ("CI_BUILDS_DIR", builds_dir.to_owned()),
        ("CI_RUNNER_VERSION", env!("CARGO_PKG_VERSION").to_owned()),
        ("CI_RUNNER_EXECUTABLE_ARCH", runner_arch()),
    ];
    for (k, v) in runner_defined {
        vars.push(JobVar {
            key: k.to_owned(),
            value: Secret::new(v),
            file: false,
            masked: false,
        });
    }
    if !vars.iter().any(|v| v.key == "CI_JOB_TOKEN") {
        vars.push(JobVar {
            key: "CI_JOB_TOKEN".into(),
            value: job.token.clone(),
            file: false,
            masked: true,
        });
    }
    let raw: Vec<(String, String)> = vars
        .iter()
        .map(|v| (v.key.clone(), v.value.expose().to_owned()))
        .collect();
    let lookup = |name: &str| {
        raw.iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    for v in &mut vars {
        if !v.masked && !v.file && v.value.expose().contains('$') {
            v.value = Secret::new(expand(v.value.expose(), &lookup));
        }
    }
    vars
}

pub fn runner_arch() -> String {
    format!("{}/{}", platform(), architecture())
}

pub fn platform() -> &'static str {
    std::env::consts::OS
}

pub fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        "arm" => "arm",
        other => other,
    }
}

pub fn script_vars(vars: &[JobVar]) -> Vec<ScriptVar<'_>> {
    vars.iter()
        .map(|v| ScriptVar {
            key: &v.key,
            value: v.value.expose(),
            file: v.file,
        })
        .collect()
}

/// Clone URL without credentials; with `override_base`, scheme, host and port
/// are replaced by that base (the path is kept).
pub fn clone_url(job: &JobPayload, override_base: Option<&str>) -> Result<String, PhaseError> {
    let mut u = url::Url::parse(job.git.repo_url.expose())
        .map_err(|_| PhaseError::Failed("invalid repository URL in job payload".into()))?;
    let _ = u.set_username("");
    let _ = u.set_password(None);
    if let Some(base) = override_base {
        let b = url::Url::parse(base)
            .map_err(|_| PhaseError::Failed("invalid helper_server_url".into()))?;
        let _ = u.set_scheme(b.scheme());
        u.set_host(b.host_str())
            .map_err(|_| PhaseError::Failed("invalid helper_server_url".into()))?;
        let _ = u.set_port(b.port());
    }
    if !matches!(u.scheme(), "https" | "http") {
        return Err(PhaseError::Failed("repository URL must use http(s)".into()));
    }
    if u.scheme() == "http" && !crate::config::is_local_host(u.host_str().unwrap_or_default()) {
        return Err(PhaseError::Failed("repository URL must use https".into()));
    }
    Ok(u.to_string())
}

/// Builds a helper request for the current job.
pub fn helper_request(
    ctx: &JobCtx,
    action: HelperAction,
    server_url: &str,
    clone_url: Option<String>,
    project_dir: &str,
    tmp_dir: &str,
    succeeded: bool,
) -> HelperRequest {
    let job = &ctx.job;
    HelperRequest {
        action,
        server_url: server_url.to_owned(),
        ca_pem: ctx.settings.ca_pem.clone(),
        job_id: job.id,
        project_id: job.project.id,
        token: job.token.clone(),
        project_dir: project_dir.to_owned(),
        tmp_dir: tmp_dir.to_owned(),
        git: clone_url.map(|url| GitRequest {
            url,
            git_ref: job.git.git_ref.clone(),
            sha: job.git.sha.clone(),
            refspecs: job.git.refspecs.clone(),
            depth: job.git.depth,
            strategy: job.git.strategy,
            submodule_strategy: job.git.submodule_strategy,
        }),
        cache: job.cache.clone(),
        dependencies: job.dependencies.clone(),
        artifacts: job.artifacts.clone(),
        job_succeeded: succeeded,
        max_artifact_size: ctx.settings.max_artifact_size,
        max_extract_size: ctx.settings.max_extract_size,
        wait_for: Vec::new(),
        wait_timeout: 0,
        build_user: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_dirs() {
        assert_eq!(
            project_dir("/builds", "team/api").unwrap(),
            "/builds/team/api"
        );
        assert_eq!(project_dir("/builds/", "a/b/c").unwrap(), "/builds/a/b/c");
        for bad in [
            "", "../x", "a/../b", "a//b", "/abs", "a/.git", "a b", "a\0b",
        ] {
            assert!(project_dir("/builds", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn expansion() {
        let lookup = |k: &str| match k {
            "A" => Some("1".to_owned()),
            "B_C" => Some("$A".to_owned()),
            _ => None,
        };
        assert_eq!(expand("x$A-${A}y", &lookup), "x1-1y");
        assert_eq!(expand("$$A", &lookup), "$A");
        assert_eq!(expand("$B_C", &lookup), "$A", "not recursive");
        assert_eq!(expand("$MISSING!", &lookup), "!");
        assert_eq!(
            expand("cost $5 and ${bad-name}", &lookup),
            "cost $5 and ${bad-name}"
        );
        assert_eq!(expand("trailing $", &lookup), "trailing $");
    }

    fn job() -> JobPayload {
        serde_json::from_value(serde_json::json!({
            "id": 1, "token": "bgj_tok",
            "pipeline": {"id": 1, "iid": 1},
            "project": {"id": 1, "full_path": "g/p"},
            "git": {"repo_url": "https://gitlab-ci-token:bgj_tok@bigit.example/g/p.git", "ref": "main", "sha": "abcdef12"},
            "executor": "docker",
            "variables": [
                {"key": "CI_PROJECT_DIR", "value": "/server/guess"},
                {"key": "OUT", "value": "$CI_PROJECT_DIR/out"},
                {"key": "PASS", "value": "pa$$word$X", "masked": true}
            ],
            "timeout": 60
        }))
        .unwrap()
    }

    #[test]
    fn job_variables() {
        let vars = job_vars(&job(), "/builds/g/p", "/builds");
        let get = |k: &str| {
            vars.iter()
                .find(|v| v.key == k)
                .map(|v| v.value.expose().to_owned())
        };
        assert_eq!(get("CI_PROJECT_DIR").as_deref(), Some("/builds/g/p"));
        assert_eq!(get("OUT").as_deref(), Some("/builds/g/p/out"));
        assert_eq!(
            get("PASS").as_deref(),
            Some("pa$$word$X"),
            "masked values are literal"
        );
        assert_eq!(get("CI_JOB_TOKEN").as_deref(), Some("bgj_tok"));
        assert!(
            vars.iter()
                .find(|v| v.key == "CI_JOB_TOKEN")
                .unwrap()
                .masked
        );
    }

    #[test]
    fn clone_urls() {
        let j = job();
        assert_eq!(
            clone_url(&j, None).unwrap(),
            "https://bigit.example/g/p.git"
        );
        assert_eq!(
            clone_url(&j, Some("http://host.docker.internal:8080")).unwrap(),
            "http://host.docker.internal:8080/g/p.git"
        );
    }
}

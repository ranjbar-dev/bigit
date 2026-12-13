//! Predefined CI variables (CI_SPEC §3), built from plain context structs so the server,
//! the planner and the tests share one implementation.
//!
//! Variables are split by when they are known:
//! - [`pipeline_variables`]: at pipeline creation (used by `rules` and persisted);
//! - [`job_variables`]: per planned job (name, stage, parallel index, environment);
//! - [`runtime_variables`]: when a runner picks the job up (job id, token, runner).

use serde::{Deserialize, Serialize};

use crate::vars::Variable;

/// What started a pipeline (`CI_PIPELINE_SOURCE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineSource {
    /// A branch or tag push.
    Push,
    /// A merge request was opened or updated (merge request pipeline).
    MergeRequestEvent,
    /// "Run pipeline" in the web UI.
    Web,
    /// A pipeline schedule.
    Schedule,
    /// The REST API.
    Api,
    /// A trigger token.
    Trigger,
    /// An AI task (BiGit-only).
    Ai,
}

impl PipelineSource {
    /// The `CI_PIPELINE_SOURCE` value.
    pub fn as_str(self) -> &'static str {
        match self {
            PipelineSource::Push => "push",
            PipelineSource::MergeRequestEvent => "merge_request_event",
            PipelineSource::Web => "web",
            PipelineSource::Schedule => "schedule",
            PipelineSource::Api => "api",
            PipelineSource::Trigger => "trigger",
            PipelineSource::Ai => "ai",
        }
    }
}

/// Whether the pipeline runs for a branch or a tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    /// A branch (also the source branch of a merge request pipeline).
    Branch,
    /// A tag.
    Tag,
}

/// `GIT_STRATEGY`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitStrategy {
    /// Reuse the working copy and fetch.
    #[default]
    Fetch,
    /// Fresh clone.
    Clone,
    /// No checkout.
    None,
}

impl GitStrategy {
    /// The variable value.
    pub fn as_str(self) -> &'static str {
        match self {
            GitStrategy::Fetch => "fetch",
            GitStrategy::Clone => "clone",
            GitStrategy::None => "none",
        }
    }
}

/// `GIT_SUBMODULE_STRATEGY`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmoduleStrategy {
    /// No submodules.
    #[default]
    None,
    /// Top-level submodules.
    Normal,
    /// Recursive submodules.
    Recursive,
}

impl SubmoduleStrategy {
    /// The variable value.
    pub fn as_str(self) -> &'static str {
        match self {
            SubmoduleStrategy::None => "none",
            SubmoduleStrategy::Normal => "normal",
            SubmoduleStrategy::Recursive => "recursive",
        }
    }
}

/// The project a pipeline belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectInfo {
    /// `CI_PROJECT_ID`.
    pub id: i64,
    /// `CI_PROJECT_NAME` (the path segment, e.g. `api`).
    pub name: String,
    /// `CI_PROJECT_PATH` (full path, e.g. `team/api`).
    pub path: String,
    /// `CI_DEFAULT_BRANCH`.
    pub default_branch: Option<String>,
}

/// The commit a pipeline runs for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitInfo {
    /// Full SHA.
    pub sha: String,
    /// The previous tip of the ref (`CI_COMMIT_BEFORE_SHA`); zeros when unknown.
    pub before_sha: Option<String>,
    /// Full commit message.
    pub message: String,
    /// `Name <email>`.
    pub author: String,
    /// ISO 8601 commit timestamp.
    pub timestamp: String,
}

/// Merge request data for merge request pipelines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeRequestInfo {
    /// `CI_MERGE_REQUEST_IID`.
    pub iid: i64,
    /// `CI_MERGE_REQUEST_SOURCE_BRANCH_NAME`.
    pub source_branch: String,
    /// `CI_MERGE_REQUEST_TARGET_BRANCH_NAME`.
    pub target_branch: String,
    /// `CI_MERGE_REQUEST_DIFF_BASE_SHA`.
    pub diff_base_sha: Option<String>,
    /// `CI_MERGE_REQUEST_TITLE`.
    pub title: String,
    /// `CI_MERGE_REQUEST_LABELS` (joined with `,`).
    pub labels: Vec<String>,
}

/// Everything needed to build the pipeline-level predefined variables.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineInfo {
    /// External URL of the instance, e.g. `https://bigit.nshub.net` (no trailing slash).
    pub server_url: String,
    /// Registry host, e.g. `bigit-docker.nshub.net`.
    pub registry_host: String,
    /// The project.
    pub project: ProjectInfo,
    /// `CI_PROJECT_DIR` on the runner (e.g. `/builds/team/api`).
    pub project_dir: String,
    /// `CI_PIPELINE_ID`, when already allocated.
    pub pipeline_id: Option<i64>,
    /// `CI_PIPELINE_IID`, when already allocated.
    pub pipeline_iid: Option<i64>,
    /// What started the pipeline.
    pub source: PipelineSource,
    /// Branch or tag name (for merge request pipelines: the source branch).
    pub ref_name: String,
    /// Branch or tag.
    pub ref_kind: RefKind,
    /// Whether the ref is protected (`CI_COMMIT_REF_PROTECTED`).
    pub ref_protected: bool,
    /// The commit.
    pub commit: CommitInfo,
    /// Set for merge request pipelines.
    pub merge_request: Option<MergeRequestInfo>,
    /// `GIT_DEPTH` (CI_SPEC default 20).
    pub git_depth: u32,
    /// `GIT_STRATEGY`.
    pub git_strategy: GitStrategy,
    /// `GIT_SUBMODULE_STRATEGY`.
    pub git_submodule_strategy: SubmoduleStrategy,
}

/// GitLab's slugify: lowercase, every character outside `[a-z0-9]` becomes `-`, at most
/// 63 bytes, no leading or trailing `-`.
pub fn slugify(s: &str) -> String {
    let lower: String = s
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '-'
            }
        })
        .take(63)
        .collect();
    lower.trim_matches('-').to_owned()
}

/// The host part of a URL (`https://host:port/path` → `host`).
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or(rest);
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if authority.starts_with('[') {
        return authority
            .split(']')
            .next()
            .map_or(authority, |h| &authority[..=h.len()]);
    }
    authority.split(':').next().unwrap_or(authority)
}

const ZERO_SHA: &str = "0000000000000000000000000000000000000000";

/// The project URL (`<server>/<path>`).
pub fn project_url(info: &PipelineInfo) -> String {
    format!(
        "{}/{}",
        info.server_url.trim_end_matches('/'),
        info.project.path
    )
}

/// Pipeline-level predefined variables (CI_SPEC §3).
pub fn pipeline_variables(info: &PipelineInfo) -> Vec<Variable> {
    let server = info.server_url.trim_end_matches('/');
    let project_url = project_url(info);
    let mr_pipeline = info.merge_request.is_some();
    let mut v = Vec::with_capacity(64);
    let mut put = |k: &str, val: String| v.push(Variable::new(k, val));
    put("CI", "true".into());
    put("BIGIT_CI", "true".into());
    put("GITLAB_CI", "true".into());
    put("CI_SERVER_URL", server.to_owned());
    put("CI_SERVER_HOST", host_of(server).to_owned());
    put("CI_API_V4_URL", format!("{server}/api/v1"));
    put("CI_API_V1_URL", format!("{server}/api/v1"));
    put("CI_PROJECT_ID", info.project.id.to_string());
    put("CI_PROJECT_NAME", info.project.name.clone());
    put("CI_PROJECT_PATH", info.project.path.clone());
    put("CI_PROJECT_PATH_SLUG", slugify(&info.project.path));
    let namespace = info
        .project
        .path
        .rsplit_once('/')
        .map_or("", |(ns, _)| ns)
        .to_owned();
    put("CI_PROJECT_NAMESPACE", namespace);
    put("CI_PROJECT_URL", project_url.clone());
    put("CI_PROJECT_DIR", info.project_dir.clone());
    if let Some(b) = &info.project.default_branch {
        put("CI_DEFAULT_BRANCH", b.clone());
    }
    if let Some(id) = info.pipeline_id {
        put("CI_PIPELINE_ID", id.to_string());
        put("CI_PIPELINE_URL", format!("{project_url}/-/pipelines/{id}"));
    }
    if let Some(iid) = info.pipeline_iid {
        put("CI_PIPELINE_IID", iid.to_string());
    }
    put("CI_PIPELINE_SOURCE", info.source.as_str().to_owned());
    let sha = &info.commit.sha;
    put("CI_COMMIT_SHA", sha.clone());
    put("CI_COMMIT_SHORT_SHA", sha.chars().take(8).collect());
    put("CI_COMMIT_REF_NAME", info.ref_name.clone());
    put("CI_COMMIT_REF_SLUG", slugify(&info.ref_name));
    match info.ref_kind {
        RefKind::Branch if !mr_pipeline => put("CI_COMMIT_BRANCH", info.ref_name.clone()),
        RefKind::Tag => put("CI_COMMIT_TAG", info.ref_name.clone()),
        RefKind::Branch => {}
    }
    put("CI_COMMIT_MESSAGE", info.commit.message.clone());
    put(
        "CI_COMMIT_TITLE",
        info.commit.message.lines().next().unwrap_or("").to_owned(),
    );
    put(
        "CI_COMMIT_BEFORE_SHA",
        info.commit
            .before_sha
            .clone()
            .unwrap_or_else(|| ZERO_SHA.to_owned()),
    );
    put("CI_COMMIT_AUTHOR", info.commit.author.clone());
    put("CI_COMMIT_TIMESTAMP", info.commit.timestamp.clone());
    put("CI_COMMIT_REF_PROTECTED", info.ref_protected.to_string());
    if let Some(mr) = &info.merge_request {
        put("CI_MERGE_REQUEST_IID", mr.iid.to_string());
        put(
            "CI_MERGE_REQUEST_SOURCE_BRANCH_NAME",
            mr.source_branch.clone(),
        );
        put(
            "CI_MERGE_REQUEST_TARGET_BRANCH_NAME",
            mr.target_branch.clone(),
        );
        if let Some(b) = &mr.diff_base_sha {
            put("CI_MERGE_REQUEST_DIFF_BASE_SHA", b.clone());
        }
        put("CI_MERGE_REQUEST_TITLE", mr.title.clone());
        put("CI_MERGE_REQUEST_LABELS", mr.labels.join(","));
    }
    put("CI_REGISTRY", info.registry_host.clone());
    put(
        "CI_REGISTRY_IMAGE",
        format!(
            "{}/{}",
            info.registry_host,
            info.project.path.to_lowercase()
        ),
    );
    put("CI_REGISTRY_USER", "gitlab-ci-token".into());
    put("GIT_STRATEGY", info.git_strategy.as_str().into());
    put("GIT_DEPTH", info.git_depth.to_string());
    put(
        "GIT_SUBMODULE_STRATEGY",
        info.git_submodule_strategy.as_str().into(),
    );
    v
}

/// Job-level predefined variables known when the pipeline is planned.
pub fn job_variables(
    name: &str,
    stage: &str,
    node: Option<(u32, u32)>,
    environment: Option<&str>,
) -> Vec<Variable> {
    let mut v = vec![
        Variable::new("CI_JOB_NAME", name),
        Variable::new("CI_JOB_STAGE", stage),
    ];
    if let Some((index, total)) = node {
        v.push(Variable::new("CI_NODE_INDEX", index.to_string()));
        v.push(Variable::new("CI_NODE_TOTAL", total.to_string()));
    }
    if let Some(env) = environment {
        v.push(Variable::new("CI_ENVIRONMENT_NAME", env));
    }
    v
}

/// Runtime data known when a runner picks a job up.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRuntimeInfo {
    /// `CI_JOB_ID`.
    pub job_id: i64,
    /// `CI_JOB_TOKEN` (a `bgj_` token; masked).
    pub job_token: String,
    /// `CI_JOB_STARTED_AT` (ISO 8601).
    pub started_at: String,
    /// `CI_RUNNER_ID`.
    pub runner_id: i64,
    /// `CI_RUNNER_TAGS`.
    pub runner_tags: Vec<String>,
}

impl std::fmt::Debug for JobRuntimeInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobRuntimeInfo")
            .field("job_id", &self.job_id)
            .field("job_token", &"[REDACTED]")
            .field("started_at", &self.started_at)
            .field("runner_id", &self.runner_id)
            .field("runner_tags", &self.runner_tags)
            .finish()
    }
}

/// Variables known only at dispatch time. `CI_JOB_TOKEN` and `CI_REGISTRY_PASSWORD` are
/// masked.
pub fn runtime_variables(info: &PipelineInfo, rt: &JobRuntimeInfo) -> Vec<Variable> {
    let project_url = project_url(info);
    let tags = rt
        .runner_tags
        .iter()
        .map(|t| format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join(", ");
    vec![
        Variable::new("CI_JOB_ID", rt.job_id.to_string()),
        Variable::new("CI_JOB_URL", format!("{project_url}/-/jobs/{}", rt.job_id)),
        Variable::new("CI_JOB_TOKEN", rt.job_token.clone()).masked(),
        Variable::new("CI_REGISTRY_PASSWORD", rt.job_token.clone()).masked(),
        Variable::new("CI_JOB_STARTED_AT", rt.started_at.clone()),
        Variable::new("CI_RUNNER_ID", rt.runner_id.to_string()),
        Variable::new("CI_RUNNER_TAGS", format!("[{tags}]")),
    ]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn info() -> PipelineInfo {
        PipelineInfo {
            server_url: "https://bigit.nshub.net/".into(),
            registry_host: "bigit-docker.nshub.net".into(),
            project: ProjectInfo {
                id: 7,
                name: "api".into(),
                path: "Team/api".into(),
                default_branch: Some("main".into()),
            },
            project_dir: "/builds/Team/api".into(),
            pipeline_id: Some(55),
            pipeline_iid: Some(12),
            source: PipelineSource::Push,
            ref_name: "main".into(),
            ref_kind: RefKind::Branch,
            ref_protected: true,
            commit: CommitInfo {
                sha: "abcdef0123456789abcdef0123456789abcdef01".into(),
                before_sha: None,
                message: "feat: thing\n\nbody".into(),
                author: "A <a@example.com>".into(),
                timestamp: "2026-12-13T00:00:00+00:00".into(),
            },
            merge_request: None,
            git_depth: 20,
            git_strategy: GitStrategy::Fetch,
            git_submodule_strategy: SubmoduleStrategy::None,
        }
    }

    fn get<'a>(vars: &'a [Variable], k: &str) -> Option<&'a str> {
        vars.iter().find(|v| v.key == k).map(|v| v.value.as_str())
    }

    #[test]
    fn branch_pipeline() {
        let v = pipeline_variables(&info());
        assert_eq!(get(&v, "CI_SERVER_URL"), Some("https://bigit.nshub.net"));
        assert_eq!(get(&v, "CI_SERVER_HOST"), Some("bigit.nshub.net"));
        assert_eq!(
            get(&v, "CI_API_V4_URL"),
            Some("https://bigit.nshub.net/api/v1")
        );
        assert_eq!(get(&v, "CI_PROJECT_NAMESPACE"), Some("Team"));
        assert_eq!(get(&v, "CI_PROJECT_PATH_SLUG"), Some("team-api"));
        assert_eq!(get(&v, "CI_COMMIT_SHORT_SHA"), Some("abcdef01"));
        assert_eq!(get(&v, "CI_COMMIT_TITLE"), Some("feat: thing"));
        assert_eq!(get(&v, "CI_COMMIT_BRANCH"), Some("main"));
        assert_eq!(get(&v, "CI_COMMIT_TAG"), None);
        assert_eq!(get(&v, "CI_COMMIT_BEFORE_SHA"), Some(ZERO_SHA));
        assert_eq!(
            get(&v, "CI_REGISTRY_IMAGE"),
            Some("bigit-docker.nshub.net/team/api")
        );
        assert_eq!(
            get(&v, "CI_PIPELINE_URL"),
            Some("https://bigit.nshub.net/Team/api/-/pipelines/55")
        );
        assert_eq!(get(&v, "CI_COMMIT_REF_PROTECTED"), Some("true"));
        assert_eq!(get(&v, "GIT_DEPTH"), Some("20"));
        assert_eq!(get(&v, "CI_DEFAULT_BRANCH"), Some("main"));
        assert_eq!(get(&v, "GITLAB_CI"), Some("true"));
    }

    #[test]
    fn tag_and_mr_pipelines() {
        let mut i = info();
        i.ref_kind = RefKind::Tag;
        i.ref_name = "v1.0.0".into();
        let v = pipeline_variables(&i);
        assert_eq!(get(&v, "CI_COMMIT_TAG"), Some("v1.0.0"));
        assert_eq!(get(&v, "CI_COMMIT_BRANCH"), None);
        assert_eq!(get(&v, "CI_COMMIT_REF_SLUG"), Some("v1-0-0"));

        let mut i = info();
        i.source = PipelineSource::MergeRequestEvent;
        i.ref_name = "feature/X".into();
        i.merge_request = Some(MergeRequestInfo {
            iid: 3,
            source_branch: "feature/X".into(),
            target_branch: "main".into(),
            diff_base_sha: Some("1234".into()),
            title: "Add X".into(),
            labels: vec!["a".into(), "b".into()],
        });
        let v = pipeline_variables(&i);
        assert_eq!(get(&v, "CI_COMMIT_BRANCH"), None);
        assert_eq!(get(&v, "CI_PIPELINE_SOURCE"), Some("merge_request_event"));
        assert_eq!(get(&v, "CI_MERGE_REQUEST_LABELS"), Some("a,b"));
        assert_eq!(get(&v, "CI_COMMIT_REF_SLUG"), Some("feature-x"));
    }

    #[test]
    fn runtime() {
        let rt = JobRuntimeInfo {
            job_id: 9876,
            job_token: "bgj_secret_token_value".into(),
            started_at: "2026-12-13T00:00:00Z".into(),
            runner_id: 12,
            runner_tags: vec!["docker".into(), "linux".into()],
        };
        let v = runtime_variables(&info(), &rt);
        assert!(v.iter().find(|x| x.key == "CI_JOB_TOKEN").unwrap().masked);
        assert_eq!(get(&v, "CI_RUNNER_TAGS"), Some("[\"docker\", \"linux\"]"));
        assert_eq!(
            get(&v, "CI_JOB_URL"),
            Some("https://bigit.nshub.net/Team/api/-/jobs/9876")
        );
        assert!(!format!("{rt:?}").contains("bgj_secret"));
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Feature/ABC_1"), "feature-abc-1");
        assert_eq!(slugify("--x--"), "x");
        assert_eq!(slugify(&"a".repeat(100)).len(), 63);
        assert_eq!(host_of("https://h.example:8443/x"), "h.example");
        assert_eq!(host_of("http://[::1]:80/"), "[::1]");
    }
}

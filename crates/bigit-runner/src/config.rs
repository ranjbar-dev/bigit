//! Runner configuration (`/etc/bigit-runner/config.toml`, CI_SPEC.md §6).

use crate::protocol::{PullPolicy, one_or_many};
use crate::secret::Secret;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

pub const DEFAULT_CONFIG_PATH: &str = "/etc/bigit-runner/config.toml";
pub const DEFAULT_METRICS_ADDR: &str = "127.0.0.1:9252";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid configuration: {0}")]
    Parse(String),
    #[error("invalid configuration: {0}")]
    Invalid(String),
}

fn invalid(msg: impl Into<String>) -> ConfigError {
    ConfigError::Invalid(msg.into())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Maximum number of jobs running at once across all `[[runners]]`.
    #[serde(default = "default_concurrent")]
    pub concurrent: u32,
    #[serde(default)]
    pub log_format: LogFormat,
    /// `tracing` filter, e.g. `info` or `bigit_runner=debug`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_level: Option<String>,
    /// Seconds to wait for running jobs after SIGTERM before they are canceled.
    #[serde(default = "default_shutdown_timeout")]
    pub shutdown_timeout: u64,
    /// Prometheus metrics listener; must be a loopback address. Empty disables it.
    #[serde(default = "default_metrics")]
    pub listen_metrics: String,
    #[serde(default)]
    pub runners: Vec<RunnerConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            concurrent: default_concurrent(),
            log_format: LogFormat::default(),
            log_level: None,
            shutdown_timeout: default_shutdown_timeout(),
            listen_metrics: default_metrics(),
            runners: Vec::new(),
        }
    }
}

fn default_concurrent() -> u32 {
    1
}
fn default_shutdown_timeout() -> u64 {
    3600
}
fn default_metrics() -> String {
    DEFAULT_METRICS_ADDR.to_owned()
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    #[default]
    Text,
    Json,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ExecutorKind {
    Docker,
    Shell,
    Agent,
}

impl ExecutorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ExecutorKind::Docker => "docker",
            ExecutorKind::Shell => "shell",
            ExecutorKind::Agent => "agent",
        }
    }
}

impl FromStr for ExecutorKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "docker" => Ok(ExecutorKind::Docker),
            "shell" => Ok(ExecutorKind::Shell),
            "agent" => Ok(ExecutorKind::Agent),
            other => Err(format!("unknown executor `{other}`")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RunnerConfig {
    pub name: String,
    /// BGit base URL, e.g. `https://bgit.nshub.net`.
    pub url: String,
    /// File holding the `bgr_` runner token (mode 0600).
    pub token_file: PathBuf,
    /// Extra PEM CA bundle trusted for the server's TLS certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_ca_file: Option<PathBuf>,
    pub executor: ExecutorKind,
    /// Docker: path inside the job containers (default `/builds`).
    /// Shell: host directory for build directories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builds_dir: Option<String>,
    /// Upper bound for job timeouts in seconds, applied on top of the server's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_job_timeout: Option<u64>,
    /// Trace size cap (default 16m).
    #[serde(default = "default_trace_limit")]
    pub trace_limit: ByteSize,
    /// Largest artifact archive the runner uploads (default 1g, the server cap).
    #[serde(default = "default_artifact_limit")]
    pub max_artifact_size: ByteSize,
    /// Largest total size an artifact or cache archive may extract to.
    #[serde(default = "default_extract_limit")]
    pub max_extract_size: ByteSize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker: Option<DockerConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<ShellConfig>,
    /// Settings of the AI `agent` executor (AI_AGENTS.md §4). The agent executor also uses
    /// `[runners.docker]` for the daemon, the helper image and the helper's server URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentConfig>,
}

/// `[runners.agent]`: the sandbox the AI CLIs run in (AI_AGENTS.md §4).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    /// Backends this runner offers: `claude`, `codex`.
    #[serde(default = "default_agent_backends")]
    pub backends: Vec<String>,
    /// Sandbox image with the CLIs (deploy/docker/agent.Dockerfile).
    #[serde(default = "default_agent_image")]
    pub image: String,
    #[serde(default = "default_agent_pull_policy")]
    pub pull_policy: PullPolicy,
    /// File (mode 600) with an Anthropic API key for the `claude` backend. The key stays
    /// in the runner's credential gateway; the sandbox only gets a per-task placeholder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anthropic_api_key_file: Option<PathBuf>,
    /// File (mode 600) with a long-lived Claude Code OAuth token (`claude setup-token`)
    /// for the `claude` backend; used when no API key file is set. Kept in the gateway
    /// like the API key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_oauth_token_file: Option<PathBuf>,
    /// File (mode 600) with an OpenAI API key for the `codex` backend. Kept in the
    /// gateway; the sandbox only gets a per-task placeholder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openai_api_key_file: Option<PathBuf>,
    /// UNSAFE, off by default. Host directory with an interactive Claude Code login
    /// (`~/.claude` with `.credentials.json`, plus `.claude.json`). Such a login can only
    /// work by copying its refresh token into the sandbox, where a hijacked agent can read
    /// it, so it is used only with `allow_credential_in_sandbox = true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_config: Option<PathBuf>,
    /// UNSAFE, off by default. Host directory with an interactive Codex login
    /// (`~/.codex` with `auth.json`); like `claude_config`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_config: Option<PathBuf>,
    /// UNSAFE: lets a backend without a gateway credential file fall back to its
    /// interactive login directory (`claude_config`, `codex_config`), which is then mounted
    /// into the sandbox together with direct access to the provider's hosts. Off by default;
    /// see docs/AI_AGENTS.md §3 for the supported setup instead.
    #[serde(default)]
    pub allow_credential_in_sandbox: bool,
    /// `host:port` destinations the sandbox may reach through the egress proxy (package
    /// registries, …). Names only, never IP literals; they must resolve to public
    /// addresses. The provider APIs need no entry: the credential gateway reaches them.
    #[serde(default)]
    pub egress_allow: Vec<String>,
    /// `host:port` entries of `egress_allow` that may resolve to private (RFC 1918,
    /// unique-local, CGNAT) addresses, e.g. an internal package mirror. Loopback,
    /// link-local (cloud metadata) and unspecified addresses are never reachable.
    #[serde(default)]
    pub egress_allow_private: Vec<String>,
    /// `host:port` destinations a chat task may reach besides `egress_allow`, to install
    /// packages and run the project's tests (default: the public package registries; an
    /// empty list turns this off). Other kinds never get them.
    #[serde(default = "default_chat_egress")]
    pub chat_egress_allow: Vec<String>,
    /// Sandbox memory limit (default 4g).
    #[serde(default = "default_agent_memory")]
    pub memory: ByteSize,
    /// Sandbox CPU limit (default 2).
    #[serde(default = "default_agent_cpus")]
    pub cpus: String,
    /// Sandbox process limit (default 512).
    #[serde(default = "default_agent_pids")]
    pub pids_limit: i64,
    /// Development and tests only: run `bigit-runner fake-agent` from the helper image
    /// instead of a CLI. Never calls an AI provider.
    #[serde(default)]
    pub fake_agent: bool,
}

fn default_agent_backends() -> Vec<String> {
    vec!["claude".into(), "codex".into()]
}
fn default_agent_image() -> String {
    "bigit-agent:latest".into()
}
fn default_agent_pull_policy() -> PullPolicy {
    PullPolicy::IfNotPresent
}
fn default_agent_memory() -> ByteSize {
    ByteSize(4 << 30)
}
fn default_agent_cpus() -> String {
    "2".into()
}
fn default_agent_pids() -> i64 {
    512
}

/// npm, PyPI, crates.io, Go and Packagist (whose archives GitHub serves).
fn default_chat_egress() -> Vec<String> {
    [
        "registry.npmjs.org:443",
        "registry.yarnpkg.com:443",
        "pypi.org:443",
        "files.pythonhosted.org:443",
        "index.crates.io:443",
        "static.crates.io:443",
        "proxy.golang.org:443",
        "sum.golang.org:443",
        "repo.packagist.org:443",
        "api.github.com:443",
        "codeload.github.com:443",
    ]
    .map(str::to_owned)
    .to_vec()
}

impl Default for AgentConfig {
    fn default() -> Self {
        AgentConfig {
            backends: default_agent_backends(),
            image: default_agent_image(),
            pull_policy: default_agent_pull_policy(),
            anthropic_api_key_file: None,
            claude_oauth_token_file: None,
            openai_api_key_file: None,
            claude_config: None,
            codex_config: None,
            allow_credential_in_sandbox: false,
            egress_allow: Vec::new(),
            egress_allow_private: Vec::new(),
            chat_egress_allow: default_chat_egress(),
            memory: default_agent_memory(),
            cpus: default_agent_cpus(),
            pids_limit: default_agent_pids(),
            fake_agent: false,
        }
    }
}

/// The provider hosts a CLI reaches by itself when its interactive login runs inside
/// the sandbox (`allow_credential_in_sandbox`, unsafe). With a gateway credential the
/// sandbox needs none of them: the gateway makes the provider connection.
pub fn sandbox_login_hosts(backend: &str) -> &'static [&'static str] {
    match backend {
        // Model requests, and the OAuth token refresh of a claude.ai login.
        "claude" => &["api.anthropic.com:443", "platform.claude.com:443"],
        "codex" => &[
            "api.openai.com:443",
            "chatgpt.com:443",
            "auth.openai.com:443",
        ],
        _ => &[],
    }
}

/// A valid `host:port` egress entry: a DNS name (never an IP literal) and a port.
pub fn valid_egress(entry: &str) -> bool {
    let Some((host, port)) = entry.rsplit_once(':') else {
        return false;
    };
    let port_ok = port.parse::<u16>().is_ok_and(|p| p > 0);
    let labels: Vec<&str> = host.split('.').collect();
    let host_ok = !host.is_empty()
        && host.len() <= 253
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
        // An all-numeric last label is an IP literal (or not a host name at all).
        && labels
            .last()
            .is_some_and(|l| !l.bytes().all(|b| b.is_ascii_digit()));
    port_ok && host_ok
}

impl AgentConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.backends.is_empty()
            || self
                .backends
                .iter()
                .any(|b| !matches!(b.as_str(), "claude" | "codex"))
        {
            return Err("agent backends must be `claude` and/or `codex`".into());
        }
        if !self.fake_agent && self.image.trim().is_empty() {
            return Err("agent image must be set".into());
        }
        for (name, path) in [
            ("claude_config", &self.claude_config),
            ("codex_config", &self.codex_config),
            ("anthropic_api_key_file", &self.anthropic_api_key_file),
            ("claude_oauth_token_file", &self.claude_oauth_token_file),
            ("openai_api_key_file", &self.openai_api_key_file),
        ] {
            // `has_root`: absolute on Unix, and rooted (`/etc/...`) on Windows too.
            if let Some(p) = path
                && !p.has_root()
            {
                return Err(format!("{name} must be an absolute path"));
            }
        }
        if !self.fake_agent {
            for b in &self.backends {
                let configured = match b.as_str() {
                    "claude" => {
                        self.anthropic_api_key_file.is_some()
                            || self.claude_oauth_token_file.is_some()
                            || self.claude_config.is_some()
                    }
                    _ => self.openai_api_key_file.is_some() || self.codex_config.is_some(),
                };
                if !configured {
                    return Err(format!(
                        "backend `{b}` needs a credential: {}",
                        if b == "claude" {
                            "`anthropic_api_key_file` or `claude_oauth_token_file`"
                        } else {
                            "`openai_api_key_file`"
                        }
                    ));
                }
            }
        }
        if let Some(bad) = self
            .egress_allow
            .iter()
            .chain(&self.egress_allow_private)
            .chain(&self.chat_egress_allow)
            .find(|e| !valid_egress(e))
        {
            return Err(format!(
                "invalid egress_allow entry `{bad}` (host:port with a DNS name, no IP literal)"
            ));
        }
        if self.memory.0 < (64 << 20) {
            return Err("agent memory must be at least 64m".into());
        }
        parse_cpus(&self.cpus).map_err(|e| format!("agent cpus: {e}"))?;
        if !(16..=100_000).contains(&self.pids_limit) {
            return Err("agent pids_limit must be between 16 and 100000".into());
        }
        Ok(())
    }

    /// The destinations a task on `backend` may reach through the egress proxy: the
    /// operator's `egress_allow`, `chat_egress_allow` for a kind with a trusted checkout
    /// (`trusted`), and the provider's own hosts only when the CLI's login runs inside the
    /// sandbox (`login_in_sandbox`, unsafe mode).
    pub fn egress_for(&self, backend: &str, login_in_sandbox: bool, trusted: bool) -> Vec<String> {
        let mut out: Vec<String> = if login_in_sandbox && !self.fake_agent {
            sandbox_login_hosts(backend)
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        } else {
            Vec::new()
        };
        let chat = self.chat_egress_allow.iter().filter(|_| trusted);
        for e in self.egress_allow.iter().chain(chat) {
            if !out.contains(e) {
                out.push(e.clone());
            }
        }
        out
    }
}

fn default_trace_limit() -> ByteSize {
    ByteSize(16 * 1024 * 1024)
}
fn default_artifact_limit() -> ByteSize {
    ByteSize(1024 * 1024 * 1024)
}
fn default_extract_limit() -> ByteSize {
    ByteSize(4 * 1024 * 1024 * 1024)
}

impl RunnerConfig {
    pub fn docker(&self) -> DockerConfig {
        self.docker.clone().unwrap_or_default()
    }

    pub fn builds_dir(&self) -> String {
        match (&self.builds_dir, self.executor) {
            (Some(d), _) => d.trim_end_matches('/').to_owned(),
            (None, ExecutorKind::Shell) => "/var/lib/bigit-runner/builds".to_owned(),
            (None, _) => "/builds".to_owned(),
        }
    }

    /// Reads the runner token. On Unix the file must not be accessible to group
    /// or others.
    pub fn read_token(&self) -> Result<Secret, ConfigError> {
        check_private_file(&self.token_file)?;
        let raw =
            std::fs::read_to_string(&self.token_file).map_err(|source| ConfigError::Read {
                path: self.token_file.clone(),
                source,
            })?;
        let token = raw.trim();
        if !token.starts_with("bgr_") || token.len() < 8 || token.chars().any(char::is_whitespace) {
            return Err(invalid(format!(
                "{} does not contain a runner token (bgr_...)",
                self.token_file.display()
            )));
        }
        Ok(Secret::new(token))
    }

    pub fn read_ca(&self) -> Result<Option<Vec<u8>>, ConfigError> {
        match &self.tls_ca_file {
            None => Ok(None),
            Some(p) => std::fs::read(p)
                .map(Some)
                .map_err(|source| ConfigError::Read {
                    path: p.clone(),
                    source,
                }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DockerConfig {
    /// Docker daemon address (`unix:///run/user/1001/docker.sock`). Defaults to
    /// `DOCKER_HOST` or the platform default socket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default = "default_image")]
    pub default_image: String,
    /// Run job and service containers privileged. Defeats container isolation;
    /// never enable on a runner that serves untrusted projects.
    #[serde(default)]
    pub privileged: bool,
    /// Glob allowlist for job images (`*` matches across `/`).
    #[serde(default = "allow_all")]
    pub allowed_images: Vec<String>,
    /// Glob allowlist for service images.
    #[serde(default = "allow_all")]
    pub allowed_services: Vec<String>,
    /// Allowed pull policies; the first one is used when the job names none.
    #[serde(
        default = "default_pull_policy",
        deserialize_with = "one_or_many",
        serialize_with = "ser_policies"
    )]
    pub pull_policy: Vec<PullPolicy>,
    /// Memory limit per container, e.g. `4g`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<ByteSize>,
    /// CPU limit per container, e.g. `"2"` or `"0.5"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<String>,
    /// Process limit per container.
    #[serde(default = "default_pids_limit")]
    pub pids_limit: i64,
    /// Must stay `true`: each job gets its own bridge network.
    #[serde(default = "yes")]
    pub network_per_job: bool,
    /// Extra mounts for job containers, `host_path:container_path[:ro]` or
    /// `volume_name:container_path[:ro]`.
    #[serde(default)]
    pub volumes: Vec<String>,
    /// Allows a Docker or containerd socket in `volumes`. Anyone who can run a
    /// job then controls the daemon. Off by default.
    #[serde(default)]
    pub allow_docker_socket: bool,
    /// Capabilities added back after `--cap-drop ALL`. Unset means
    /// [`DEFAULT_CAP_ADD`] for service containers and for a build container that
    /// runs as root, and nothing for a build container that runs as a non-root
    /// `user` (capabilities do nothing for such a process). When set, the list
    /// applies to services, and to the build container only if it runs as root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_add: Option<Vec<String>>,
    /// User the job's script runs as in the build container: a numeric
    /// `uid:gid` (default [`DEFAULT_JOB_USER`], never root by default), or
    /// `"image"` to keep the image's own user (root for most images).
    /// `"image"` and a uid of 0 are opt-outs and log a warning. Service
    /// containers always keep their image's user.
    #[serde(default = "default_job_user")]
    pub user: String,
    /// Helper image (git, the runner binary). Must be trusted: it receives the job token.
    #[serde(default = "default_helper_image")]
    pub helper_image: String,
    /// Pull policy for the helper image; `never` by default so a missing local
    /// image is never fetched from a public registry under the same name.
    #[serde(default = "default_helper_pull_policy")]
    pub helper_pull_policy: PullPolicy,
    /// URL the helper container uses to reach BGit, when it differs from `url`
    /// (for example `http://host.docker.internal:8080` in development).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper_server_url: Option<String>,
    /// Extra `/etc/hosts` entries (`name:ip` or `name:host-gateway`).
    #[serde(default)]
    pub extra_hosts: Vec<String>,
    /// Seconds to wait for service ports to accept connections.
    #[serde(default = "default_service_wait")]
    pub service_wait_timeout: u64,
}

impl Default for DockerConfig {
    fn default() -> Self {
        DockerConfig {
            host: None,
            default_image: default_image(),
            privileged: false,
            allowed_images: allow_all(),
            allowed_services: allow_all(),
            pull_policy: default_pull_policy(),
            memory: None,
            cpus: None,
            pids_limit: default_pids_limit(),
            network_per_job: true,
            volumes: Vec::new(),
            allow_docker_socket: false,
            cap_add: None,
            user: default_job_user(),
            helper_image: default_helper_image(),
            helper_pull_policy: default_helper_pull_policy(),
            helper_server_url: None,
            extra_hosts: Vec::new(),
            service_wait_timeout: default_service_wait(),
        }
    }
}

fn ser_policies<S: Serializer>(v: &[PullPolicy], s: S) -> Result<S::Ok, S::Error> {
    v.serialize(s)
}
fn default_image() -> String {
    "alpine:3.21".to_owned()
}
fn allow_all() -> Vec<String> {
    vec!["*".to_owned()]
}
fn default_pull_policy() -> Vec<PullPolicy> {
    vec![PullPolicy::IfNotPresent]
}
fn default_pids_limit() -> i64 {
    4096
}
fn yes() -> bool {
    true
}
/// Capabilities added back for root containers when `cap_add` is unset.
pub const DEFAULT_CAP_ADD: &[&str] = &["CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"];

/// Default user of the job's script: an unprivileged uid:gid that exists in
/// no particular image (`HOME` is set to a per-job directory).
pub const DEFAULT_JOB_USER: &str = "1000:1000";

fn default_job_user() -> String {
    DEFAULT_JOB_USER.to_owned()
}

/// Who the job's script runs as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobUser {
    /// The image's own user (`user = "image"`).
    Image,
    /// A numeric uid:gid.
    Id { uid: u32, gid: u32 },
}

impl JobUser {
    pub fn parse(s: &str) -> Result<JobUser, String> {
        let s = s.trim();
        if s == "image" {
            return Ok(JobUser::Image);
        }
        let (u, g) = s.split_once(':').ok_or_else(|| {
            format!(
                "invalid user `{s}`: use a numeric `uid:gid` (for example `1000:1000`) or `image`"
            )
        })?;
        let num = |v: &str| {
            (!v.is_empty() && v.len() <= 10 && v.bytes().all(|b| b.is_ascii_digit()))
                .then(|| v.parse::<u32>().ok())
                .flatten()
        };
        match (num(u), num(g)) {
            (Some(uid), Some(gid)) => Ok(JobUser::Id { uid, gid }),
            _ => Err(format!(
                "invalid user `{s}`: use a numeric `uid:gid` (for example `1000:1000`) or `image`"
            )),
        }
    }

    /// True unless the script runs as a known non-root uid.
    pub fn may_be_root(self) -> bool {
        !matches!(self, JobUser::Id { uid, .. } if uid != 0)
    }

    /// The value for Docker's `User` field (`None` keeps the image's user).
    pub fn docker_user(self) -> Option<String> {
        match self {
            JobUser::Image => None,
            JobUser::Id { uid, gid } => Some(format!("{uid}:{gid}")),
        }
    }
}
fn default_helper_image() -> String {
    "bigit-runner-helper:latest".to_owned()
}
fn default_helper_pull_policy() -> PullPolicy {
    PullPolicy::Never
}
fn default_service_wait() -> u64 {
    30
}

/// Capabilities that can be added through `cap_add`. Anything granting
/// control over the kernel, other processes, devices or the network stack is
/// deliberately absent; use a dedicated runner with `privileged` for that.
pub const ALLOWED_CAPS: &[&str] = &[
    "CHOWN",
    "DAC_OVERRIDE",
    "FOWNER",
    "FSETID",
    "KILL",
    "SETGID",
    "SETUID",
    "SETPCAP",
    "NET_BIND_SERVICE",
    "SYS_CHROOT",
    "MKNOD",
    "AUDIT_WRITE",
    "SETFCAP",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShellConfig {
    /// Must be `true` to use the shell executor. Shell jobs run unsandboxed as
    /// the runner's user, so only trusted projects may use such a runner.
    #[serde(default)]
    pub trusted_projects_only: bool,
    /// `bash` or `sh`; default: bash when installed, else sh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
}

/// A size in bytes written as `4g`, `512m`, `16MiB` or a plain number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ByteSize(pub u64);

impl FromStr for ByteSize {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let t = s.trim();
        let split = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
        let (num, unit) = t.split_at(split);
        let n: u64 = num.parse().map_err(|_| format!("invalid size `{s}`"))?;
        let mult: u64 = match unit.trim().to_ascii_lowercase().as_str() {
            "" | "b" => 1,
            "k" | "kb" | "kib" => 1 << 10,
            "m" | "mb" | "mib" => 1 << 20,
            "g" | "gb" | "gib" => 1 << 30,
            "t" | "tb" | "tib" => 1 << 40,
            _ => return Err(format!("invalid size unit in `{s}`")),
        };
        n.checked_mul(mult)
            .map(ByteSize)
            .ok_or_else(|| format!("size `{s}` is too large"))
    }
}

impl fmt::Display for ByteSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl Serialize for ByteSize {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for ByteSize {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            N(u64),
            S(String),
        }
        match Raw::deserialize(d)? {
            Raw::N(n) => Ok(ByteSize(n)),
            Raw::S(s) => s.parse().map_err(serde::de::Error::custom),
        }
    }
}

/// Parses a CPU count (`"2"`, `"0.5"`) into Docker nano-CPUs.
pub fn parse_cpus(s: &str) -> Result<i64, String> {
    let v: f64 = s
        .trim()
        .parse()
        .map_err(|_| format!("invalid cpus value `{s}`"))?;
    if !(v.is_finite() && v > 0.0 && v <= 1024.0) {
        return Err(format!("cpus must be between 0 and 1024, got `{s}`"));
    }
    Ok((v * 1e9).round() as i64)
}

/// Hosts for which plain `http://` is accepted: traffic to them never leaves
/// the machine (loopback, or the Docker host gateway names).
pub fn is_local_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    if h.eq_ignore_ascii_case("localhost")
        || h.eq_ignore_ascii_case("host.docker.internal")
        || h.eq_ignore_ascii_case("host.containers.internal")
    {
        return true;
    }
    h.parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// Validates a server URL: `https://`, or `http://` to a local host only. No
/// credentials, query or fragment.
pub fn validate_server_url(raw: &str) -> Result<url::Url, ConfigError> {
    let u = url::Url::parse(raw).map_err(|e| invalid(format!("invalid URL `{raw}`: {e}")))?;
    let host = u
        .host_str()
        .ok_or_else(|| invalid(format!("URL `{raw}` has no host")))?;
    match u.scheme() {
        "https" => {}
        "http" if is_local_host(host) => {}
        "http" => {
            return Err(invalid(format!(
                "URL `{raw}` must use https (plain http is accepted only for loopback and Docker host-gateway names)"
            )));
        }
        other => return Err(invalid(format!("unsupported URL scheme `{other}`"))),
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(invalid("server URLs must not contain credentials"));
    }
    if u.query().is_some() || u.fragment().is_some() {
        return Err(invalid("server URLs must not contain a query or fragment"));
    }
    Ok(u)
}

/// Runner and resource names: `[A-Za-z0-9][A-Za-z0-9_.-]{0,62}`.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 63
        && matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Returns true for host paths that are container-runtime control sockets.
pub fn is_runtime_socket(path: &str) -> bool {
    let p = path.trim_end_matches('/');
    let p = if p.is_empty() { "/" } else { p };
    let file = p.rsplit('/').next().unwrap_or(p);
    if matches!(
        file,
        "docker.sock" | "containerd.sock" | "podman.sock" | "crio.sock" | "buildkitd.sock"
    ) {
        return true;
    }
    // Directories holding runtime sockets or state (rootless daemons keep
    // theirs under /run/user/<uid> and ~/.local/share/docker).
    const SOCKET_HOMES: &[&str] = &[
        "/var/run/docker.sock",
        "/run/docker.sock",
        "/run/containerd/containerd.sock",
        "/var/lib/docker",
        "/var/lib/containerd",
        "/run/user/",
    ];
    SOCKET_HOMES.iter().any(|known| {
        let known_dir = known.trim_end_matches('/');
        p == "/"
            || known_dir == p
            || known.starts_with(&format!("{p}/"))
            || p.starts_with(&format!("{known_dir}/"))
    }) || p.contains("/.local/share/docker")
}

/// A validated entry of `docker.volumes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeSpec {
    pub source: String,
    pub target: String,
    pub read_only: bool,
    pub bind: bool,
}

pub fn parse_volume(spec: &str, allow_socket: bool) -> Result<VolumeSpec, ConfigError> {
    let parts: Vec<&str> = spec.split(':').collect();
    let (source, target, mode) = match parts.as_slice() {
        [s, t] => (*s, *t, None),
        [s, t, m] => (*s, *t, Some(*m)),
        _ => {
            return Err(invalid(format!(
                "volume `{spec}` must be `source:target[:ro|rw]`"
            )));
        }
    };
    let read_only = match mode {
        None | Some("rw") => false,
        Some("ro") => true,
        Some(m) => return Err(invalid(format!("volume `{spec}`: unknown mode `{m}`"))),
    };
    let clean = |p: &str| {
        p.starts_with('/') && !p.split('/').any(|c| c == ".." || c == ".") && !p.contains('\0')
    };
    if !clean(target) || target == "/" {
        return Err(invalid(format!(
            "volume `{spec}`: target must be an absolute path without `..`"
        )));
    }
    let bind = source.starts_with('/');
    if bind {
        if !clean(source) {
            return Err(invalid(format!(
                "volume `{spec}`: source must be an absolute path without `..`"
            )));
        }
        if is_runtime_socket(source) && !allow_socket {
            return Err(invalid(format!(
                "volume `{spec}` would expose a container runtime socket or its directory to jobs; this is refused unless `allow_docker_socket = true`"
            )));
        }
    } else if !valid_name(source) {
        return Err(invalid(format!("volume `{spec}`: invalid volume name")));
    }
    Ok(VolumeSpec {
        source: source.to_owned(),
        target: target.to_owned(),
        read_only,
        bind,
    })
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_owned(),
            source,
        })?;
        let cfg = Config::parse(&text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        toml::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))
    }

    pub fn to_toml(&self) -> Result<String, ConfigError> {
        toml::to_string_pretty(self).map_err(|e| ConfigError::Parse(e.to_string()))
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if !(1..=1000).contains(&self.concurrent) {
            return Err(invalid("concurrent must be between 1 and 1000"));
        }
        if !self.listen_metrics.is_empty() {
            let addr: std::net::SocketAddr = self
                .listen_metrics
                .parse()
                .map_err(|_| invalid("listen_metrics must be an `ip:port` address"))?;
            if !addr.ip().is_loopback() {
                return Err(invalid(
                    "listen_metrics must be a loopback address (metrics are local only)",
                ));
            }
        }
        let mut names = HashSet::new();
        for r in &self.runners {
            if !valid_name(&r.name) {
                return Err(invalid(format!(
                    "runner name `{}` must match [A-Za-z0-9][A-Za-z0-9_.-]{{0,62}}",
                    r.name
                )));
            }
            if !names.insert(r.name.as_str()) {
                return Err(invalid(format!("duplicate runner name `{}`", r.name)));
            }
            r.validate()?;
        }
        Ok(())
    }
}

impl RunnerConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let ctx = |m: String| invalid(format!("runner `{}`: {m}", self.name));
        validate_server_url(&self.url).map_err(|e| ctx(e.to_string()))?;
        if !self.token_file.is_absolute() && !cfg!(windows) {
            return Err(ctx("token_file must be an absolute path".into()));
        }
        if self.trace_limit.0 < 1024 {
            return Err(ctx("trace_limit must be at least 1k".into()));
        }
        let builds = self.builds_dir();
        if !builds.starts_with('/') || builds.split('/').any(|c| c == "..") || builds == "/" {
            return Err(ctx(
                "builds_dir must be an absolute path without `..`".into()
            ));
        }
        match self.executor {
            ExecutorKind::Agent => {
                self.docker().validate().map_err(|e| ctx(e.to_string()))?;
                let agent = self.agent.clone().unwrap_or_default();
                agent.validate().map_err(ctx)?;
                if agent.fake_agent {
                    tracing::warn!(runner = %self.name, "fake_agent = true: AI tasks get canned answers (development and tests only)");
                }
            }
            ExecutorKind::Shell => {
                if !cfg!(unix) {
                    return Err(ctx("the shell executor is supported on Unix only".into()));
                }
                let shell = self.shell.clone().unwrap_or_default();
                if !shell.trusted_projects_only {
                    return Err(ctx(
                        "the shell executor runs jobs unsandboxed as the runner's user; set `[runners.shell] trusted_projects_only = true` to confirm that only trusted projects use this runner".into(),
                    ));
                }
                if let Some(sh) = &shell.shell
                    && sh != "bash"
                    && sh != "sh"
                {
                    return Err(ctx(format!("unsupported shell `{sh}` (bash or sh)")));
                }
            }
            ExecutorKind::Docker => self.docker().validate().map_err(|e| ctx(e.to_string()))?,
        }
        Ok(())
    }
}

impl DockerConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !self.network_per_job {
            return Err(invalid(
                "network_per_job = false is not supported: every job gets its own bridge network",
            ));
        }
        if self.default_image.trim().is_empty() || self.helper_image.trim().is_empty() {
            return Err(invalid("default_image and helper_image must not be empty"));
        }
        if self.pull_policy.is_empty() {
            return Err(invalid("pull_policy must name at least one policy"));
        }
        for p in self.allowed_images.iter().chain(&self.allowed_services) {
            globset::Glob::new(p).map_err(|e| invalid(format!("invalid pattern `{p}`: {e}")))?;
        }
        if let Some(c) = &self.cpus {
            parse_cpus(c).map_err(invalid)?;
        }
        if let Some(m) = self.memory
            && m.0 < 6 * 1024 * 1024
        {
            return Err(invalid("memory must be at least 6m (Docker's minimum)"));
        }
        if self.pids_limit < 16 {
            return Err(invalid("pids_limit must be at least 16"));
        }
        for v in &self.volumes {
            parse_volume(v, self.allow_docker_socket)?;
        }
        for c in self.cap_add.iter().flatten() {
            let c = c.to_ascii_uppercase().trim_start_matches("CAP_").to_owned();
            if !ALLOWED_CAPS.contains(&c.as_str()) {
                return Err(invalid(format!(
                    "capability `{c}` cannot be added; allowed: {}",
                    ALLOWED_CAPS.join(", ")
                )));
            }
        }
        JobUser::parse(&self.user).map_err(invalid)?;
        if let Some(h) = &self.helper_server_url {
            validate_server_url(h)?;
        }
        for h in &self.extra_hosts {
            if h.split_once(':')
                .is_none_or(|(n, ip)| n.is_empty() || ip.is_empty())
            {
                return Err(invalid(format!(
                    "extra_hosts entry `{h}` must be `name:ip`"
                )));
            }
        }
        Ok(())
    }

    pub fn nano_cpus(&self) -> Option<i64> {
        self.cpus.as_deref().and_then(|c| parse_cpus(c).ok())
    }

    /// The configured job user; [`DockerConfig::validate`] rejects bad values,
    /// so an invalid one here falls back to the safe default.
    pub fn job_user(&self) -> JobUser {
        JobUser::parse(&self.user).unwrap_or(JobUser::Id {
            uid: 1000,
            gid: 1000,
        })
    }

    fn caps_or_default(&self) -> Vec<String> {
        match &self.cap_add {
            Some(list) => list
                .iter()
                .map(|c| c.to_ascii_uppercase().trim_start_matches("CAP_").to_owned())
                .collect(),
            None => DEFAULT_CAP_ADD.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    /// Capabilities added to the build container: none when the script runs
    /// as a non-root user.
    pub fn build_cap_add(&self) -> Vec<String> {
        if self.job_user().may_be_root() {
            self.caps_or_default()
        } else {
            Vec::new()
        }
    }

    /// Capabilities added to service containers (which keep their image user).
    pub fn service_cap_add(&self) -> Vec<String> {
        self.caps_or_default()
    }

    /// Warnings about opt-outs from the secure defaults, logged at startup and
    /// shown in every job's trace.
    pub fn security_warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        match self.job_user() {
            JobUser::Image => out.push(
                "user = \"image\": job scripts run as the image's own user, which is root for most images".to_owned(),
            ),
            JobUser::Id { uid: 0, .. } => {
                out.push(format!("user = \"{}\": job scripts run as root", self.user.trim()))
            }
            JobUser::Id { .. } => {
                if self.cap_add.as_ref().is_some_and(|c| !c.is_empty()) {
                    out.push(
                        "cap_add is not applied to the build container because job scripts run as a non-root user; it applies to services only".to_owned(),
                    );
                }
            }
        }
        out
    }
}

/// Fails when a secret file is readable or writable by group or others.
pub fn check_private_file(path: &Path) -> Result<(), ConfigError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(path).map_err(|source| ConfigError::Read {
            path: path.to_owned(),
            source,
        })?;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(invalid(format!(
                "{} must not be accessible by group or others (chmod 600)",
                path.display()
            )));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Writes a file readable only by its owner, atomically (temp file + rename).
pub fn write_private_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".bigit-runner-")
        .tempfile_in(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    tmp.write_all(contents)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC_EXAMPLE: &str = r#"
concurrent = 4
log_format = "json"
[[runners]]
name = "build-01"
url = "https://bgit.nshub.net"
token_file = "/etc/bigit-runner/token"
executor = "docker"           # docker | shell | agent
builds_dir = "/builds"
[runners.docker]
default_image = "alpine:3.21"
privileged = false
allowed_images = ["*"]          # glob allowlist
allowed_services = ["postgres:*", "redis:*", "mysql:*"]
memory = "4g"
cpus = "2"
network_per_job = true
pull_policy = "if-not-present"
volumes = []                    # never /var/run/docker.sock
"#;

    #[test]
    fn parses_the_spec_example() {
        let cfg = Config::parse(SPEC_EXAMPLE).unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.concurrent, 4);
        assert_eq!(cfg.log_format, LogFormat::Json);
        let r = &cfg.runners[0];
        assert_eq!(r.executor, ExecutorKind::Docker);
        let d = r.docker();
        assert_eq!(d.memory, Some(ByteSize(4 << 30)));
        assert_eq!(d.nano_cpus(), Some(2_000_000_000));
        assert_eq!(d.pull_policy, vec![PullPolicy::IfNotPresent]);
        assert_eq!(d.allowed_services.len(), 3);
        assert!(!d.privileged);
        assert_eq!(d.helper_pull_policy, PullPolicy::Never);
        assert_eq!(r.trace_limit, ByteSize(16 << 20));
        // Serialising and reading back keeps everything.
        let again = Config::parse(&cfg.to_toml().unwrap()).unwrap();
        assert_eq!(again, cfg);
    }

    #[test]
    fn agent_section() {
        let base = SPEC_EXAMPLE.replace("executor = \"docker\"", "executor = \"agent\"");
        // Each backend needs a credential.
        let text = base.clone() + "[runners.agent]\nbackends = [\"claude\", \"codex\"]\n";
        let err = Config::parse(&text)
            .unwrap()
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("anthropic_api_key_file"), "{err}");
        let text = base.clone()
            + "[runners.agent]\nbackends = [\"claude\", \"codex\"]\nanthropic_api_key_file = \"/etc/bigit-runner/anthropic-key\"\n";
        let err = Config::parse(&text)
            .unwrap()
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("openai_api_key_file"), "{err}");
        let text = base.clone()
            + "[runners.agent]\nbackends = [\"claude\"]\nclaude_oauth_token_file = \"/etc/bigit-runner/claude-token\"\negress_allow = [\"registry.npmjs.org:443\"]\n";
        let cfg = Config::parse(&text).unwrap();
        cfg.validate().unwrap();
        let agent = cfg.runners[0].agent.clone().unwrap();
        assert!(!agent.allow_credential_in_sandbox);
        // With the gateway the sandbox never reaches a provider host directly.
        assert_eq!(
            agent.egress_for("claude", false, false),
            vec!["registry.npmjs.org:443".to_owned()]
        );
        // Chat tasks also reach the package registries, unless the operator says no.
        let chat = agent.egress_for("claude", false, true);
        assert!(chat.contains(&"pypi.org:443".to_owned()), "{chat:?}");
        assert!(!chat.iter().any(|h| h.contains("anthropic")), "{chat:?}");
        let closed = AgentConfig {
            chat_egress_allow: Vec::new(),
            ..agent.clone()
        };
        assert_eq!(closed.egress_for("claude", false, true).len(), 1);
        // Only the unsafe in-sandbox login gets them.
        assert_eq!(
            agent.egress_for("claude", true, false),
            vec![
                "api.anthropic.com:443".to_owned(),
                "platform.claude.com:443".to_owned(),
                "registry.npmjs.org:443".to_owned()
            ]
        );
        assert_eq!(agent.memory, ByteSize(4 << 30));
        let text = base.clone()
            + "[runners.agent]\nbackends = [\"claude\"]\nanthropic_api_key_file = \"relative/key\"\n";
        assert!(Config::parse(&text).unwrap().validate().is_err());
        for bad in [
            "x",
            "host:0",
            "-bad:443",
            "a..b:443",
            "host:443:1",
            "ho st:80",
            // IP literals: the proxy allowlists names only.
            "10.0.0.5:443",
            "169.254.169.254:80",
            "[::1]:443",
            "::1:443",
            "host-.example:443",
        ] {
            for key in ["egress_allow", "chat_egress_allow"] {
                let text = base.clone()
                    + &format!("[runners.agent]\nfake_agent = true\n{key} = [\"{bad}\"]\n");
                assert!(Config::parse(&text).unwrap().validate().is_err(), "{bad}");
            }
        }
        let text = base + "[runners.agent]\nbackends = [\"gpt\"]\nfake_agent = true\n";
        assert!(Config::parse(&text).unwrap().validate().is_err());
    }

    #[test]
    fn rejects_unknown_keys() {
        let text = SPEC_EXAMPLE.replace("privileged = false", "privilegd = false");
        assert!(Config::parse(&text).is_err());
    }

    #[test]
    fn byte_sizes() {
        assert_eq!("4g".parse::<ByteSize>().unwrap(), ByteSize(4 << 30));
        assert_eq!("512m".parse::<ByteSize>().unwrap(), ByteSize(512 << 20));
        assert_eq!("16MiB".parse::<ByteSize>().unwrap(), ByteSize(16 << 20));
        assert_eq!("100".parse::<ByteSize>().unwrap(), ByteSize(100));
        assert!("4x".parse::<ByteSize>().is_err());
        assert!("g".parse::<ByteSize>().is_err());
        assert!("99999999999t".parse::<ByteSize>().is_err());
    }

    #[test]
    fn cpus() {
        assert_eq!(parse_cpus("0.5").unwrap(), 500_000_000);
        assert!(parse_cpus("0").is_err());
        assert!(parse_cpus("-1").is_err());
        assert!(parse_cpus("NaN").is_err());
    }

    #[test]
    fn urls() {
        assert!(validate_server_url("https://bgit.nshub.net").is_ok());
        assert!(validate_server_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_server_url("http://[::1]:8080").is_ok());
        assert!(validate_server_url("http://localhost").is_ok());
        assert!(validate_server_url("http://host.docker.internal:3000").is_ok());
        assert!(validate_server_url("http://bgit.nshub.net").is_err());
        assert!(validate_server_url("http://10.0.0.5").is_err());
        assert!(validate_server_url("https://u:p@bgit.nshub.net").is_err());
        assert!(validate_server_url("ftp://x").is_err());
        assert!(validate_server_url("https://x/?a=b").is_err());
    }

    #[test]
    fn volumes_and_sockets() {
        assert!(parse_volume("/srv/cache:/cache", false).is_ok());
        assert!(parse_volume("named-vol:/data:ro", false).unwrap().read_only);
        for bad in [
            "/var/run/docker.sock:/var/run/docker.sock",
            "/run/docker.sock:/d.sock",
            "/run/user/1001/docker.sock:/x",
            "/var/run:/host-run",
            "/:/host",
            "/srv/../var/run/docker.sock:/x",
            "/srv:/",
            "/srv:relative",
            "/srv:/x:rx",
            "a:b:c:d",
        ] {
            assert!(parse_volume(bad, false).is_err(), "{bad}");
        }
        assert!(parse_volume("/var/run/docker.sock:/var/run/docker.sock", true).is_ok());
    }

    #[test]
    fn job_user_defaults_to_non_root_without_capabilities() {
        let d = DockerConfig::default();
        assert_eq!(d.user, "1000:1000");
        assert_eq!(
            d.job_user(),
            JobUser::Id {
                uid: 1000,
                gid: 1000
            }
        );
        assert!(!d.job_user().may_be_root());
        assert_eq!(d.job_user().docker_user().as_deref(), Some("1000:1000"));
        assert!(d.build_cap_add().is_empty());
        assert_eq!(d.service_cap_add(), DEFAULT_CAP_ADD);
        assert!(d.security_warnings().is_empty());
        // A config without `user` gets the default.
        let cfg = Config::parse(SPEC_EXAMPLE).unwrap();
        assert_eq!(
            cfg.runners[0].docker().job_user(),
            JobUser::Id {
                uid: 1000,
                gid: 1000
            }
        );

        let image = DockerConfig {
            user: "image".into(),
            ..DockerConfig::default()
        };
        assert_eq!(image.job_user().docker_user(), None);
        assert_eq!(image.build_cap_add(), DEFAULT_CAP_ADD);
        assert!(image.security_warnings()[0].contains("image's own user"));

        let root = DockerConfig {
            user: "0:0".into(),
            cap_add: Some(vec!["cap_chown".into()]),
            ..DockerConfig::default()
        };
        assert_eq!(root.build_cap_add(), vec!["CHOWN"]);
        assert!(root.security_warnings()[0].contains("run as root"));

        let caps_ignored = DockerConfig {
            cap_add: Some(vec!["NET_BIND_SERVICE".into()]),
            ..DockerConfig::default()
        };
        assert!(caps_ignored.build_cap_add().is_empty());
        assert_eq!(caps_ignored.service_cap_add(), vec!["NET_BIND_SERVICE"]);
        assert!(caps_ignored.security_warnings()[0].contains("services only"));
    }

    #[test]
    fn docker_validation() {
        let mut d = DockerConfig::default();
        d.validate().unwrap();
        d.cap_add = Some(vec!["SYS_ADMIN".into()]);
        assert!(d.validate().is_err());
        let mut d = DockerConfig {
            network_per_job: false,
            ..DockerConfig::default()
        };
        assert!(d.validate().is_err());
        d.network_per_job = true;
        for ok in ["1000:1000", "image", "0:0", "65534:65534"] {
            d.user = ok.into();
            d.validate().unwrap();
        }
        for bad in [
            "root; rm",
            "root",
            "1000",
            "1000:",
            ":1000",
            "-1:0",
            "a:b",
            "99999999999:0",
            "",
        ] {
            d.user = bad.into();
            assert!(d.validate().is_err(), "{bad}");
        }
        let d = DockerConfig {
            memory: Some(ByteSize(1024)),
            ..DockerConfig::default()
        };
        assert!(d.validate().is_err());
    }

    #[test]
    fn shell_executor_requires_confirmation() {
        let text = r#"
[[runners]]
name = "s"
url = "https://bgit.nshub.net"
token_file = "/etc/bigit-runner/s.token"
executor = "shell"
"#;
        let cfg = Config::parse(text).unwrap();
        let err = cfg.validate().unwrap_err().to_string();
        if cfg!(unix) {
            assert!(err.contains("trusted_projects_only"), "{err}");
            let ok = Config::parse(&format!(
                "{text}[runners.shell]\ntrusted_projects_only = true\n"
            ))
            .unwrap();
            ok.validate().unwrap();
        } else {
            assert!(err.contains("Unix"), "{err}");
        }
    }

    #[test]
    fn metrics_must_be_loopback() {
        let cfg = Config {
            listen_metrics: "0.0.0.0:9252".into(),
            ..Config::default()
        };
        assert!(cfg.validate().is_err());
        let cfg = Config {
            listen_metrics: String::new(),
            ..Config::default()
        };
        cfg.validate().unwrap();
    }

    #[test]
    fn duplicate_and_invalid_names() {
        let one = r#"
[[runners]]
name = "a"
url = "https://x.example"
token_file = "/t"
executor = "docker"
"#;
        let cfg = Config::parse(&format!("{one}{one}")).unwrap();
        assert!(cfg.validate().is_err());
        let cfg = Config::parse(&one.replace("name = \"a\"", "name = \"-bad\"")).unwrap();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn token_file_handling() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        write_private_file(&path, b"bgr_abcdefgh\n").unwrap();
        let r = RunnerConfig {
            name: "a".into(),
            url: "https://x.example".into(),
            token_file: path.clone(),
            tls_ca_file: None,
            executor: ExecutorKind::Docker,
            builds_dir: None,
            max_job_timeout: None,
            trace_limit: default_trace_limit(),
            max_artifact_size: default_artifact_limit(),
            max_extract_size: default_extract_limit(),
            docker: None,
            shell: None,
            agent: None,
        };
        assert_eq!(r.read_token().unwrap().expose(), "bgr_abcdefgh");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(r.read_token().is_err());
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        write_private_file(&path, b"not-a-token").unwrap();
        assert!(r.read_token().is_err());
    }
}

//! The `agent` executor (AI_AGENTS.md §4): runs an AI task's CLI in a sandbox.
//!
//! Per job, every object labelled like the Docker executor's and removed by label:
//!
//! * volumes `git` (the clone's Git directory), `work` (its work tree), `context`
//!   (prompt and `task.json`) and `output` (what the CLI writes);
//! * network `egress` (a normal bridge: the helper and the proxy) and network `sandbox`
//!   (`internal`: no route out of the host);
//! * the egress proxy (`bigit-runner egress-proxy`), on both networks, which tunnels
//!   `CONNECT` to the backend's provider API and the operator's `egress_allow` only;
//! * helper containers (`bigit-runner agent-helper`) that clone before and push after,
//!   with the job token on stdin;
//! * the sandbox: non-root, all capabilities dropped, no new privileges, read-only root,
//!   memory/CPU/process limits, no Docker socket, only the work tree (read-write), the
//!   context (read-only), the output directory and the operator's CLI login (read-only)
//!   mounted, no job token, no CI variables, logging disabled, and a hard time limit.
//!
//! The runner reads the CLI's final message back from the stopped sandbox, validates it
//! for the task's kind and sends it to the server; it never executes it.

pub mod fake;
pub mod helper;
pub mod output;
pub mod proxy;

use crate::config::{AgentConfig, DockerConfig, RunnerConfig, parse_cpus};
use crate::executor::docker::{
    HELPER_BINARY, LABEL_JOB, LABEL_MANAGED, LABEL_ROLE, LABEL_RUNNER, LABEL_UID, Sweep, connect,
    sweep,
};
use crate::executor::{Executor, JobEnv, PhaseError, StepResult, clone_url};
use crate::job::JobCtx;
use crate::protocol::{PullPolicy, Step};
use bigit_core::ai::AgentTask;
use bollard::Docker;
use bollard::container::LogOutput;
use bollard::models::{
    ContainerCreateBody, EndpointSettings, HostConfig, HostConfigLogConfig, Mount, MountType,
    NetworkConnectRequest, NetworkCreateRequest, NetworkingConfig, VolumeCreateRequest,
};
use bollard::query_parameters::{
    AttachContainerOptions, CreateContainerOptions, CreateImageOptions,
    DownloadFromContainerOptionsBuilder, KillContainerOptions, RemoveContainerOptions,
    WaitContainerOptions,
};
use futures_util::StreamExt;
use helper::{AgentAction, AgentHelperRequest, PUSHED_MARKER, SANDBOX_UID, UNCHANGED_MARKER};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// The proxy's name on the sandbox network and its port.
pub const PROXY_ALIAS: &str = "egress-proxy";
pub const PROXY_PORT: u16 = 3128;
/// Where the operator's CLI login is mounted (read-only) in the sandbox.
pub const CONFIG_MOUNT: &str = "/run/bigit-agent/config";
/// The sandbox image's entry point (deploy/docker/agent.Dockerfile).
pub const AGENT_ENTRYPOINT: &str = "/usr/local/bin/bigit-agent-run";
/// Capabilities of the helper (it clones as root and hands the tree to the sandbox user).
const HELPER_CAPS: &[&str] = &["CHOWN", "DAC_OVERRIDE", "FOWNER"];

/// Names of one job's Docker objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    pub prefix: String,
    pub egress_net: String,
    pub sandbox_net: String,
    pub git: String,
    pub work: String,
    pub context: String,
    pub output: String,
    pub proxy: String,
    pub sandbox: String,
}

impl Names {
    pub fn new(runner: &str, job: i64, uid: &str) -> Names {
        let prefix = format!("bigit-{runner}-j{job}-{uid}");
        Names {
            egress_net: format!("{prefix}-egress"),
            sandbox_net: format!("{prefix}-sandbox"),
            git: format!("{prefix}-git"),
            work: format!("{prefix}-work"),
            context: format!("{prefix}-context"),
            output: format!("{prefix}-output"),
            proxy: format!("{prefix}-proxy"),
            sandbox: format!("{prefix}-agent"),
            prefix,
        }
    }
}

fn volume(source: &str, target: &str, read_only: bool) -> Mount {
    Mount {
        target: Some(target.to_owned()),
        source: Some(source.to_owned()),
        typ: Some(MountType::VOLUME),
        read_only: Some(read_only),
        ..Default::default()
    }
}

/// The operator's CLI login directory for `backend`, if configured.
pub fn config_dir(cfg: &AgentConfig, backend: &str) -> Option<PathBuf> {
    match backend {
        "claude" => cfg.claude_config.clone(),
        "codex" => cfg.codex_config.clone(),
        _ => None,
    }
}

/// The sandbox container: see the module documentation for what it gets.
pub fn sandbox_spec(
    cfg: &AgentConfig,
    helper_image: &str,
    names: &Names,
    task: &AgentTask,
    labels: HashMap<String, String>,
) -> ContainerCreateBody {
    let backend = task.backend.as_str();
    let mut mounts = vec![
        volume(&names.work, "/work", false),
        volume(&names.context, "/context", true),
        volume(&names.output, "/output", false),
    ];
    if !cfg.fake_agent
        && let Some(dir) = config_dir(cfg, backend)
    {
        mounts.push(Mount {
            target: Some(format!("{CONFIG_MOUNT}/{backend}")),
            source: Some(dir.to_string_lossy().into_owned()),
            typ: Some(MountType::BIND),
            read_only: Some(true),
            ..Default::default()
        });
    }
    let proxy = format!("http://{PROXY_ALIAS}:{PROXY_PORT}");
    let env = vec![
        format!("BIGIT_AGENT_BACKEND={backend}"),
        format!("BIGIT_AGENT_KIND={}", task.kind.as_str()),
        format!("BIGIT_AGENT_WRITE={}", u8::from(task.write)),
        format!("BIGIT_AGENT_MAX_TURNS={}", task.max_turns),
        format!("HTTPS_PROXY={proxy}"),
        format!("https_proxy={proxy}"),
        format!("HTTP_PROXY={proxy}"),
        format!("http_proxy={proxy}"),
        "NO_PROXY=".to_owned(),
        "HOME=/tmp/home".to_owned(),
        "LANG=C.UTF-8".to_owned(),
    ];
    let (image, entrypoint) = if cfg.fake_agent {
        (
            helper_image.to_owned(),
            vec![HELPER_BINARY.to_owned(), "fake-agent".to_owned()],
        )
    } else {
        (cfg.image.clone(), vec![AGENT_ENTRYPOINT.to_owned()])
    };
    let memory = i64::try_from(cfg.memory.0).ok();
    ContainerCreateBody {
        image: Some(image),
        entrypoint: Some(entrypoint),
        cmd: Some(vec![]),
        user: Some(format!("{SANDBOX_UID}:{SANDBOX_UID}")),
        working_dir: Some("/work".to_owned()),
        env: Some(env),
        labels: Some(labels),
        network_disabled: Some(false),
        host_config: Some(HostConfig {
            cap_drop: Some(vec!["ALL".to_owned()]),
            cap_add: Some(vec![]),
            security_opt: Some(vec!["no-new-privileges:true".to_owned()]),
            privileged: Some(false),
            readonly_rootfs: Some(true),
            tmpfs: Some(HashMap::from([(
                "/tmp".to_owned(),
                "rw,nosuid,nodev,size=1g".to_owned(),
            )])),
            mounts: Some(mounts),
            network_mode: Some(names.sandbox_net.clone()),
            // Only the proxy's name resolves (Docker's embedded DNS); external names
            // are forwarded nowhere.
            dns: Some(vec!["127.0.0.1".to_owned()]),
            memory,
            memory_swap: memory,
            nano_cpus: parse_cpus(&cfg.cpus).ok(),
            pids_limit: Some(cfg.pids_limit),
            init: Some(true),
            ipc_mode: Some("private".to_owned()),
            pid_mode: Some(String::new()),
            publish_all_ports: Some(false),
            auto_remove: Some(false),
            // The CLI's own output may hold anything it read: it is not kept.
            log_config: Some(HostConfigLogConfig {
                typ: Some("none".to_owned()),
                config: None,
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The egress proxy: on the egress network (with the sandbox network connected later).
pub fn proxy_spec(
    helper_image: &str,
    names: &Names,
    allow: &[String],
    labels: HashMap<String, String>,
) -> ContainerCreateBody {
    let mut cmd = vec![
        "egress-proxy".to_owned(),
        "--listen".to_owned(),
        format!("0.0.0.0:{PROXY_PORT}"),
    ];
    for a in allow {
        cmd.push("--allow".to_owned());
        cmd.push(a.clone());
    }
    ContainerCreateBody {
        image: Some(helper_image.to_owned()),
        entrypoint: Some(vec![HELPER_BINARY.to_owned()]),
        cmd: Some(cmd),
        user: Some("10001:10001".to_owned()),
        env: Some(vec![]),
        labels: Some(labels),
        host_config: Some(HostConfig {
            cap_drop: Some(vec!["ALL".to_owned()]),
            cap_add: Some(vec![]),
            security_opt: Some(vec!["no-new-privileges:true".to_owned()]),
            privileged: Some(false),
            readonly_rootfs: Some(true),
            network_mode: Some(names.egress_net.clone()),
            memory: Some(128 << 20),
            memory_swap: Some(128 << 20),
            pids_limit: Some(64),
            init: Some(true),
            ipc_mode: Some("private".to_owned()),
            publish_all_ports: Some(false),
            auto_remove: Some(false),
            ..Default::default()
        }),
        networking_config: Some(NetworkingConfig {
            endpoints_config: Some(HashMap::from([(
                names.egress_net.clone(),
                EndpointSettings::default(),
            )])),
        }),
        ..Default::default()
    }
}

/// A helper container (clone or push), with all four volumes.
pub fn helper_spec(
    docker: &DockerConfig,
    names: &Names,
    labels: HashMap<String, String>,
) -> ContainerCreateBody {
    ContainerCreateBody {
        image: Some(docker.helper_image.clone()),
        entrypoint: Some(vec![HELPER_BINARY.to_owned(), "agent-helper".to_owned()]),
        cmd: Some(vec![]),
        user: Some("0:0".to_owned()),
        working_dir: Some("/".to_owned()),
        env: Some(vec!["HOME=/tmp".to_owned()]),
        labels: Some(labels),
        host_config: Some(HostConfig {
            cap_drop: Some(vec!["ALL".to_owned()]),
            cap_add: Some(HELPER_CAPS.iter().map(|c| (*c).to_owned()).collect()),
            security_opt: Some(vec!["no-new-privileges:true".to_owned()]),
            privileged: Some(false),
            readonly_rootfs: Some(true),
            tmpfs: Some(HashMap::from([(
                "/tmp".to_owned(),
                "rw,nosuid,nodev,size=64m".to_owned(),
            )])),
            mounts: Some(vec![
                volume(&names.git, helper::GIT_DIR, false),
                volume(&names.work, helper::WORK_DIR, false),
                volume(&names.context, helper::CONTEXT_DIR, false),
                volume(&names.output, helper::OUTPUT_DIR, false),
            ]),
            network_mode: Some(names.egress_net.clone()),
            extra_hosts: (!docker.extra_hosts.is_empty()).then(|| docker.extra_hosts.clone()),
            pids_limit: Some(docker.pids_limit),
            init: Some(true),
            ipc_mode: Some("private".to_owned()),
            publish_all_ports: Some(false),
            auto_remove: Some(false),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The job's two networks: `egress` (a normal bridge) and `sandbox` (internal: no route
/// out of the host).
pub async fn create_networks(
    docker: &Docker,
    names: &Names,
    labels: &HashMap<String, String>,
) -> Result<(), String> {
    for (name, internal) in [(&names.egress_net, false), (&names.sandbox_net, true)] {
        docker
            .create_network(NetworkCreateRequest {
                name: name.clone(),
                driver: Some("bridge".into()),
                internal: Some(internal),
                attachable: Some(false),
                enable_ipv6: Some(false),
                labels: Some(labels.clone()),
                ..Default::default()
            })
            .await
            .map_err(|e| format!("cannot create network: {e}"))?;
    }
    Ok(())
}

/// Starts the egress proxy on the egress network, reachable from the sandbox network
/// as [`PROXY_ALIAS`].
pub async fn start_proxy(
    docker: &Docker,
    names: &Names,
    helper_image: &str,
    allow: &[String],
    labels: HashMap<String, String>,
) -> Result<(), String> {
    let body = proxy_spec(helper_image, names, allow, labels);
    docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(names.proxy.clone()),
                ..Default::default()
            }),
            body,
        )
        .await
        .map_err(|e| format!("cannot create the egress proxy: {e}"))?;
    docker
        .connect_network(
            &names.sandbox_net,
            NetworkConnectRequest {
                container: names.proxy.clone(),
                endpoint_config: Some(EndpointSettings {
                    aliases: Some(vec![PROXY_ALIAS.to_owned()]),
                    ..Default::default()
                }),
            },
        )
        .await
        .map_err(|e| format!("cannot attach the egress proxy: {e}"))?;
    docker
        .start_container(&names.proxy, None)
        .await
        .map_err(|e| format!("cannot start the egress proxy: {e}"))?;
    Ok(())
}

struct Shared {
    docker: Docker,
    cfg: DockerConfig,
    agent: AgentConfig,
    runner: String,
}

pub struct AgentExecutor {
    shared: Arc<Shared>,
}

impl AgentExecutor {
    pub async fn new(runner: &RunnerConfig) -> anyhow::Result<AgentExecutor> {
        let cfg = runner.docker();
        cfg.validate()?;
        let agent = runner.agent.clone().unwrap_or_default();
        agent.validate().map_err(anyhow::Error::msg)?;
        for b in &agent.backends {
            if !agent.fake_agent
                && let Some(dir) = config_dir(&agent, b)
                && !dir.is_dir()
            {
                anyhow::bail!(
                    "runner `{}`: {b}_config {} is not a directory",
                    runner.name,
                    dir.display()
                );
            }
        }
        if agent.fake_agent {
            tracing::warn!(runner = %runner.name, "fake_agent = true: AI tasks get canned answers (development and tests only)");
        }
        let docker = connect(&cfg)?;
        docker.ping().await?;
        Ok(AgentExecutor {
            shared: Arc::new(Shared {
                docker,
                cfg,
                agent,
                runner: runner.name.clone(),
            }),
        })
    }

    /// Removes leftovers of earlier runs of this runner.
    pub async fn gc(&self) -> Sweep {
        sweep(
            &self.shared.docker,
            &format!("{LABEL_RUNNER}={}", self.shared.runner),
        )
        .await
    }
}

impl Executor for AgentExecutor {
    type Env = AgentEnv;

    fn kind(&self) -> &'static str {
        "agent"
    }

    async fn create(&self, ctx: &JobCtx) -> Result<AgentEnv, PhaseError> {
        let Some(task) = ctx.job.agent.clone() else {
            return Err(PhaseError::User("this job is not an AI task".into()));
        };
        let sh = self.shared.clone();
        if !sh.agent.backends.iter().any(|b| b == task.backend.as_str()) {
            return Err(PhaseError::User(format!(
                "this runner does not offer the {} backend",
                task.backend.as_str()
            )));
        }
        let uid = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
        let names = Names::new(&sh.runner, ctx.job.id, &uid);
        let labels = HashMap::from([
            (LABEL_MANAGED.to_owned(), "true".to_owned()),
            (LABEL_RUNNER.to_owned(), sh.runner.clone()),
            (LABEL_JOB.to_owned(), ctx.job.id.to_string()),
            (LABEL_UID.to_owned(), uid.clone()),
        ]);
        let mut env = AgentEnv {
            sh,
            uid,
            names,
            labels,
            task,
            steps: 0,
        };
        let res = tokio::select! {
            r = env.setup(ctx) => r,
            _ = ctx.abort.aborted() => Err(PhaseError::Aborted),
        };
        match res {
            Ok(()) => Ok(env),
            Err(e) => {
                env.remove_all().await;
                Err(e)
            }
        }
    }
}

pub struct AgentEnv {
    sh: Arc<Shared>,
    uid: String,
    names: Names,
    labels: HashMap<String, String>,
    task: AgentTask,
    steps: u32,
}

impl AgentEnv {
    fn docker(&self) -> &Docker {
        &self.sh.docker
    }

    fn labels(&self, role: &str) -> HashMap<String, String> {
        let mut l = self.labels.clone();
        l.insert(LABEL_ROLE.to_owned(), role.to_owned());
        l
    }

    async fn remove_all(&self) -> Sweep {
        sweep(self.docker(), &format!("{LABEL_UID}={}", self.uid)).await
    }

    async fn ensure_image(
        &self,
        ctx: &JobCtx,
        image: &str,
        policy: PullPolicy,
    ) -> Result<(), PhaseError> {
        let present = self
            .docker()
            .inspect_image(
                image,
                None::<bollard::query_parameters::InspectImageOptions>,
            )
            .await
            .is_ok();
        match policy {
            PullPolicy::Never if !present => {
                return Err(PhaseError::Failed(format!(
                    "image {image} is not present and the pull policy is never"
                )));
            }
            PullPolicy::IfNotPresent | PullPolicy::Never if present => return Ok(()),
            _ => {}
        }
        ctx.trace.info(&format!("Pulling image {image} ..."));
        let (repo, tag) = crate::executor::docker::split_image(image);
        let mut stream = self.docker().create_image(
            Some(CreateImageOptions {
                from_image: Some(repo),
                tag: Some(tag),
                ..Default::default()
            }),
            None,
            None,
        );
        while let Some(item) = stream.next().await {
            if let Err(e) = item {
                return Err(PhaseError::Failed(format!("cannot pull {image}: {e}")));
            }
        }
        Ok(())
    }

    async fn setup(&mut self, ctx: &JobCtx) -> Result<(), PhaseError> {
        let trace = &ctx.trace;
        let agent = &self.sh.agent;
        trace.info(&format!(
            "Using the agent executor ({} backend{})",
            self.task.backend.as_str(),
            if agent.fake_agent { ", fake agent" } else { "" }
        ));
        for v in [
            &self.names.git,
            &self.names.work,
            &self.names.context,
            &self.names.output,
        ] {
            self.docker()
                .create_volume(VolumeCreateRequest {
                    name: Some(v.clone()),
                    labels: Some(self.labels("agent")),
                    ..Default::default()
                })
                .await
                .map_err(|e| PhaseError::Failed(format!("cannot create volume: {e}")))?;
        }
        create_networks(self.docker(), &self.names, &self.labels("agent"))
            .await
            .map_err(PhaseError::Failed)?;
        let helper_image = self.sh.cfg.helper_image.clone();
        self.ensure_image(ctx, &helper_image, self.sh.cfg.helper_pull_policy)
            .await?;
        if !agent.fake_agent {
            self.ensure_image(ctx, &agent.image, agent.pull_policy)
                .await?;
        }
        let allow = agent.egress_for(self.task.backend.as_str());
        start_proxy(
            self.docker(),
            &self.names,
            &helper_image,
            &allow,
            self.labels("agent-proxy"),
        )
        .await
        .map_err(PhaseError::Failed)?;
        trace.info(&format!(
            "Network access limited to: {}",
            if allow.is_empty() {
                "nothing".to_owned()
            } else {
                allow.join(", ")
            }
        ));
        Ok(())
    }

    fn request(&self, ctx: &JobCtx, action: AgentAction) -> Result<AgentHelperRequest, PhaseError> {
        let job = &ctx.job;
        let url = clone_url(job, self.sh.cfg.helper_server_url.as_deref())?;
        let task_json = serde_json::to_string(&self.task)
            .map_err(|e| PhaseError::Failed(format!("cannot encode the task: {e}")))?;
        Ok(AgentHelperRequest {
            action,
            url,
            token: job.token.clone(),
            ca_pem: ctx.settings.ca_pem.clone(),
            git_ref: job.git.git_ref.clone(),
            sha: job.git.sha.clone(),
            refspecs: job.git.refspecs.clone(),
            depth: job.git.depth,
            prompt: if action == AgentAction::Prepare {
                self.task.prompt.clone()
            } else {
                String::new()
            },
            task_json: if action == AgentAction::Prepare {
                task_json
            } else {
                String::new()
            },
            branch: self.task.branch.clone(),
            commit_message: String::new(),
            dirs: None,
        })
    }

    /// Runs a helper container with `req` on stdin; its output goes to the job log.
    /// Returns the result and the output's last lines.
    async fn run_helper(
        &mut self,
        ctx: &JobCtx,
        req: &AgentHelperRequest,
        what: &str,
    ) -> (StepResult, String) {
        let mut line = match serde_json::to_vec(req) {
            Ok(v) => v,
            Err(e) => {
                return (
                    StepResult::System(format!("cannot encode helper request: {e}")),
                    String::new(),
                );
            }
        };
        line.push(b'\n');
        self.steps += 1;
        let name = format!("{}-helper-{what}-{}", self.names.prefix, self.steps);
        let body = helper_spec(&self.sh.cfg, &self.names, self.labels("agent-helper"));
        let res = attached(
            self.docker(),
            ctx,
            &name,
            body,
            line,
            Duration::from_secs(3600),
        )
        .await;
        let _ = self
            .docker()
            .remove_container(
                &name,
                Some(RemoveContainerOptions {
                    force: true,
                    v: false,
                    ..Default::default()
                }),
            )
            .await;
        res
    }

    /// Runs the sandbox until it exits, the limit passes or the job is aborted, then
    /// reads `/output` back.
    async fn run_sandbox(
        &mut self,
        ctx: &JobCtx,
        limit: Duration,
    ) -> (StepResult, Option<Vec<u8>>) {
        let name = self.names.sandbox.clone();
        let body = sandbox_spec(
            &self.sh.agent,
            &self.sh.cfg.helper_image,
            &self.names,
            &self.task,
            self.labels("agent-sandbox"),
        );
        let docker = self.docker().clone();
        if let Err(e) = docker
            .create_container(
                Some(CreateContainerOptions {
                    name: Some(name.clone()),
                    ..Default::default()
                }),
                body,
            )
            .await
        {
            return (
                StepResult::System(format!("cannot create the sandbox: {e}")),
                None,
            );
        }
        if let Err(e) = docker.start_container(&name, None).await {
            return (
                StepResult::System(format!("cannot start the sandbox: {e}")),
                None,
            );
        }
        let mut wait = docker.wait_container(
            &name,
            Some(WaitContainerOptions {
                condition: "not-running".to_owned(),
            }),
        );
        let result = tokio::select! {
            r = wait.next() => match r {
                Some(Ok(resp)) => StepResult::Exit(i32::try_from(resp.status_code).unwrap_or(1)),
                Some(Err(bollard::errors::Error::DockerContainerWaitError { code, .. })) => {
                    StepResult::Exit(i32::try_from(code).unwrap_or(1))
                }
                Some(Err(e)) => StepResult::System(format!("waiting for the sandbox failed: {e}")),
                None => StepResult::System("the sandbox wait ended without status".into()),
            },
            _ = tokio::time::sleep(limit) => StepResult::TimedOut,
            _ = ctx.abort.aborted() => StepResult::Aborted,
        };
        drop(wait);
        if matches!(result, StepResult::TimedOut | StepResult::Aborted) {
            let _ = docker
                .kill_container(
                    &name,
                    Some(KillContainerOptions {
                        signal: "SIGKILL".to_owned(),
                    }),
                )
                .await;
        }
        let archive = if matches!(result, StepResult::Exit(_)) {
            download(&docker, &name, "/output").await
        } else {
            None
        };
        let _ = docker
            .remove_container(
                &name,
                Some(RemoveContainerOptions {
                    force: true,
                    v: false,
                    ..Default::default()
                }),
            )
            .await;
        (result, archive)
    }

    async fn agent_step(&mut self, ctx: &JobCtx, limit: Duration) -> StepResult {
        let trace = &ctx.trace;
        trace.section_start("agent", "Running the agent in its sandbox");
        let (res, archive) = self.run_sandbox(ctx, limit).await;
        trace.section_end("agent");
        let code = match res {
            StepResult::Exit(c) => c,
            other => return other,
        };
        let files = match archive.as_deref().map(output::read_archive) {
            Some(Ok(f)) => f,
            Some(Err(m)) => {
                trace.error(&m);
                return StepResult::Exit(1);
            }
            None => {
                trace.error("the agent's output could not be read");
                return StepResult::Exit(1);
            }
        };
        if code != 0 {
            trace.error(&format!("The agent exited with code {code}"));
            if let Some(t) = output::stderr_tail(&files) {
                trace.write(format!("{t}\n").as_bytes());
            }
            return StepResult::Exit(code);
        }
        let validated = output::final_message(&files)
            .and_then(|f| output::validate(self.task.kind, &f.text).map(|v| (v, f.usage)));
        let (value, usage) = match validated {
            Ok(v) => v,
            Err(m) => {
                trace.error(&m);
                return StepResult::Exit(1);
            }
        };
        trace.info(&format!(
            "The agent's result is valid for {} ({} bytes)",
            self.task.kind.as_str(),
            value.to_string().len()
        ));
        let mut pushed = None;
        if self.task.write {
            let mut req = match self.request(ctx, AgentAction::Push) {
                Ok(r) => r,
                Err(PhaseError::Failed(m) | PhaseError::User(m)) => return StepResult::System(m),
                Err(PhaseError::Aborted) => return StepResult::Aborted,
            };
            req.commit_message = value
                .get("commit_message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let (res, tail) = self.run_helper(ctx, &req, "push").await;
            match res {
                StepResult::Exit(0) => {}
                StepResult::Exit(c) => {
                    trace.error(&format!(
                        "Pushing the agent's changes failed (exit code {c})"
                    ));
                    return StepResult::Exit(1);
                }
                other => return other,
            }
            pushed = tail
                .lines()
                .find_map(|l| l.strip_prefix(PUSHED_MARKER))
                .map(|sha| serde_json::json!({"branch": self.task.branch, "sha": sha.trim()}));
            if pushed.is_none() && tail.lines().any(|l| l.trim() == UNCHANGED_MARKER) {
                trace.warn("The agent did not change any file");
            }
        }
        let body = serde_json::json!({
            "output": value,
            "usage": {"cost_usd": usage.cost_usd, "tokens_in": usage.tokens_in,
                "tokens_out": usage.tokens_out, "duration_ms": usage.duration_ms},
            "pushed": pushed,
        });
        match ctx
            .settings
            .client
            .submit_ai_result(ctx.job.id, &ctx.job.token, &body)
            .await
        {
            Ok(()) => {
                trace.info("The result was sent to BiGit");
                StepResult::Exit(0)
            }
            Err(e) if e.status().map(|s| s.as_u16()) == Some(422) => {
                trace.error("BiGit rejected the agent's result");
                StepResult::Exit(1)
            }
            Err(e) => StepResult::System(format!("cannot send the result: {e}")),
        }
    }
}

/// Reads `path` of a stopped container as a tar archive (at most `output::MAX_ARCHIVE`).
async fn download(docker: &Docker, name: &str, path: &str) -> Option<Vec<u8>> {
    let opts = DownloadFromContainerOptionsBuilder::default()
        .path(path)
        .build();
    let mut stream = docker.download_from_container(name, Some(opts));
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if (out.len() + chunk.len()) as u64 > output::MAX_ARCHIVE {
            return None;
        }
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

/// Creates and starts a container with `stdin`, streams its output into the job log,
/// and keeps the output's last 4 KiB.
async fn attached(
    docker: &Docker,
    ctx: &JobCtx,
    name: &str,
    mut body: ContainerCreateBody,
    stdin: Vec<u8>,
    limit: Duration,
) -> (StepResult, String) {
    body.open_stdin = Some(true);
    body.stdin_once = Some(true);
    body.attach_stdin = Some(true);
    body.attach_stdout = Some(true);
    body.attach_stderr = Some(true);
    body.tty = Some(false);
    let mut tail: Vec<u8> = Vec::new();
    if let Err(e) = docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(name.to_owned()),
                ..Default::default()
            }),
            body,
        )
        .await
    {
        return (
            StepResult::System(format!("cannot create container: {e}")),
            String::new(),
        );
    }
    let attached = docker
        .attach_container(
            name,
            Some(AttachContainerOptions {
                stdin: true,
                stdout: true,
                stderr: true,
                stream: true,
                logs: false,
                detach_keys: None,
            }),
        )
        .await;
    let mut attached = match attached {
        Ok(a) => a,
        Err(e) => {
            return (
                StepResult::System(format!("cannot attach to container: {e}")),
                String::new(),
            );
        }
    };
    if let Err(e) = docker.start_container(name, None).await {
        return (
            StepResult::System(format!("cannot start container: {e}")),
            String::new(),
        );
    }
    let mut input = attached.input;
    let writer = async move {
        let _ = input.write_all(&stdin).await;
        let _ = input.flush().await;
        let _ = input.shutdown().await;
        input
    };
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    let mut writer = Box::pin(writer);
    let mut keep = None;
    let mut stopped = None;
    loop {
        tokio::select! {
            w = &mut writer, if keep.is_none() => keep = Some(w),
            chunk = attached.output.next() => match chunk {
                Some(Ok(LogOutput::StdOut { message } | LogOutput::StdErr { message } | LogOutput::Console { message })) => {
                    ctx.trace.write(&message);
                    tail.extend_from_slice(&message);
                    if tail.len() > 4096 {
                        tail.drain(..tail.len() - 4096);
                    }
                }
                Some(Ok(LogOutput::StdIn { .. })) => {}
                Some(Err(_)) | None => break,
            },
            _ = &mut deadline => { stopped = Some(StepResult::TimedOut); break; }
            _ = ctx.abort.aborted() => { stopped = Some(StepResult::Aborted); break; }
        }
    }
    let tail = String::from_utf8_lossy(&tail).into_owned();
    if let Some(r) = stopped {
        let _ = docker
            .kill_container(
                name,
                Some(KillContainerOptions {
                    signal: "SIGKILL".to_owned(),
                }),
            )
            .await;
        return (r, tail);
    }
    let mut wait = docker.wait_container(
        name,
        Some(WaitContainerOptions {
            condition: "not-running".to_owned(),
        }),
    );
    let code = tokio::select! {
        r = wait.next() => match r {
            Some(Ok(resp)) => resp.status_code,
            Some(Err(bollard::errors::Error::DockerContainerWaitError { code, .. })) => code,
            Some(Err(e)) => return (StepResult::System(format!("waiting for the container failed: {e}")), tail),
            None => return (StepResult::System("the container wait ended without status".into()), tail),
        },
        _ = ctx.abort.aborted() => return (StepResult::Aborted, tail),
    };
    (StepResult::Exit(i32::try_from(code).unwrap_or(1)), tail)
}

impl JobEnv for AgentEnv {
    async fn prepare(&mut self, ctx: &JobCtx) -> Result<(), PhaseError> {
        let req = self.request(ctx, AgentAction::Prepare)?;
        match self.run_helper(ctx, &req, "prepare").await.0 {
            StepResult::Exit(0) => Ok(()),
            StepResult::Aborted => Err(PhaseError::Aborted),
            StepResult::Exit(c) => Err(PhaseError::Failed(format!(
                "preparing the agent's checkout failed (helper exit code {c})"
            ))),
            StepResult::TimedOut => Err(PhaseError::Failed(
                "preparing the agent's checkout timed out".into(),
            )),
            StepResult::System(m) => Err(PhaseError::Failed(m)),
        }
    }

    async fn run_step(&mut self, ctx: &JobCtx, _step: &Step, limit: Duration) -> StepResult {
        // The payload's one step stands for the agent; its script is not used.
        self.agent_step(ctx, limit).await
    }

    async fn finish(&mut self, _ctx: &JobCtx, _succeeded: bool) -> Result<(), PhaseError> {
        Ok(())
    }

    async fn cleanup(self, _ctx: &JobCtx) {
        let swept = self.remove_all().await;
        tracing::debug!(
            containers = swept.containers,
            networks = swept.networks,
            volumes = swept.volumes,
            "agent job resources removed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bigit_core::ai::{Backend, Kind};

    fn task(write: bool) -> AgentTask {
        AgentTask {
            task_id: 7,
            kind: if write {
                Kind::ImplementIssue
            } else {
                Kind::MrReview
            },
            backend: Backend::Claude,
            prompt: "p".into(),
            context: serde_json::json!({}),
            branch: write.then(|| "ai/issue-1-x".to_owned()),
            write,
            max_turns: 40,
        }
    }

    fn cfg() -> AgentConfig {
        AgentConfig {
            claude_config: Some("/srv/agent/claude".into()),
            codex_config: Some("/srv/agent/codex".into()),
            ..AgentConfig::default()
        }
    }

    #[test]
    fn sandbox_is_locked_down() {
        let names = Names::new("r1", 5, "abc");
        let body = sandbox_spec(&cfg(), "helper:x", &names, &task(true), HashMap::new());
        let h = body.host_config.clone().unwrap();
        assert_eq!(body.user.as_deref(), Some("10001:10001"));
        assert_eq!(body.image.as_deref(), Some("bigit-agent:latest"));
        assert_eq!(h.cap_drop, Some(vec!["ALL".to_owned()]));
        assert_eq!(h.cap_add, Some(vec![]));
        assert_eq!(h.privileged, Some(false));
        assert_eq!(h.readonly_rootfs, Some(true));
        assert_eq!(
            h.security_opt,
            Some(vec!["no-new-privileges:true".to_owned()])
        );
        assert_eq!(h.network_mode.as_deref(), Some(names.sandbox_net.as_str()));
        assert_eq!(h.memory, Some(4 << 30));
        assert_eq!(h.pids_limit, Some(512));
        assert!(h.nano_cpus.is_some());
        assert_eq!(h.log_config.and_then(|l| l.typ).as_deref(), Some("none"));
        let mounts = h.mounts.unwrap();
        let find = |t: &str| {
            mounts
                .iter()
                .find(|m| m.target.as_deref() == Some(t))
                .cloned()
        };
        assert_eq!(find("/work").unwrap().read_only, Some(false));
        assert_eq!(find("/context").unwrap().read_only, Some(true));
        assert_eq!(find("/output").unwrap().read_only, Some(false));
        let config = find("/run/bigit-agent/config/claude").unwrap();
        assert_eq!(config.read_only, Some(true));
        assert_eq!(config.typ, Some(MountType::BIND));
        // Only the task's backend login; never the Git directory or a runtime socket.
        assert_eq!(mounts.len(), 4);
        for m in &mounts {
            let s = m.source.clone().unwrap_or_default();
            assert!(
                !s.contains("docker.sock") && !s.contains("containerd") && s != names.git,
                "{s}"
            );
            assert_ne!(m.target.as_deref(), Some(helper::GIT_DIR));
        }
        // No token, no CI variables: the environment is fixed.
        let env = body.env.unwrap();
        assert!(
            env.iter()
                .all(|e| !e.contains("bgj_") && !e.starts_with("CI_"))
        );
        assert!(env.contains(&"HTTPS_PROXY=http://egress-proxy:3128".to_owned()));
        assert!(env.contains(&"BIGIT_AGENT_WRITE=1".to_owned()));
    }

    #[test]
    fn fake_agent_runs_from_the_helper_image_without_a_login() {
        let c = AgentConfig {
            fake_agent: true,
            ..cfg()
        };
        let names = Names::new("r1", 5, "abc");
        let body = sandbox_spec(&c, "helper:x", &names, &task(false), HashMap::new());
        assert_eq!(body.image.as_deref(), Some("helper:x"));
        assert_eq!(body.entrypoint.unwrap()[1], "fake-agent");
        assert_eq!(body.host_config.unwrap().mounts.unwrap().len(), 3);
    }

    #[test]
    fn proxy_and_helper_specs() {
        let names = Names::new("r1", 5, "abc");
        let p = proxy_spec(
            "helper:x",
            &names,
            &["api.anthropic.com:443".into()],
            HashMap::new(),
        );
        let cmd = p.cmd.unwrap();
        assert_eq!(cmd[..3], ["egress-proxy", "--listen", "0.0.0.0:3128"]);
        assert_eq!(cmd[3..], ["--allow", "api.anthropic.com:443"]);
        let ph = p.host_config.unwrap();
        assert_eq!(ph.network_mode.as_deref(), Some(names.egress_net.as_str()));
        assert_eq!(ph.readonly_rootfs, Some(true));
        assert_eq!(p.user.as_deref(), Some("10001:10001"));
        let h = helper_spec(&DockerConfig::default(), &names, HashMap::new());
        let hh = h.host_config.unwrap();
        assert_eq!(hh.network_mode.as_deref(), Some(names.egress_net.as_str()));
        assert_eq!(hh.cap_add.unwrap(), ["CHOWN", "DAC_OVERRIDE", "FOWNER"]);
        assert!(
            hh.mounts
                .unwrap()
                .iter()
                .any(|m| m.source.as_deref() == Some(names.git.as_str()))
        );
        assert!(!h.env.unwrap().iter().any(|e| e.contains("bgj_")));
    }
}

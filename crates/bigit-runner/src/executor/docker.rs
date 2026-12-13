//! Docker executor (CI_SPEC.md §6, SECURITY.md §7).
//!
//! Per job: one bridge network, one volume mounted at the builds directory,
//! service containers on that network, a helper container for sources,
//! cache and artifacts, and one build container per step. Every object is
//! labelled with the runner name and a per-job id, and cleanup removes by
//! label, so a crash or a cancel never leaves anything behind for long (the
//! runner also sweeps its labels at startup).
//!
//! Scripts and the helper request (which carries the job token) are written to
//! the container's stdin, never put on the command line or in the
//! environment, so they do not show in `docker inspect`.

use super::{
    Executor, JobEnv, JobVar, PhaseError, StepResult, clone_url, helper_request, job_vars,
    project_dir, script_vars,
};
use crate::config::{DockerConfig, JobUser, RunnerConfig, VolumeSpec, parse_volume};
use crate::helper::{BuildUser, HelperAction, job_home_dir, job_scratch_dir};
use crate::job::JobCtx;
use crate::protocol::{PullPolicy, Step};
use crate::script;
use bollard::Docker;
use bollard::auth::DockerCredentials;
use bollard::container::LogOutput;
use bollard::models::{
    ContainerCreateBody, EndpointSettings, HostConfig, Mount, MountType, NetworkCreateRequest,
    NetworkingConfig, VolumeCreateRequest,
};
use bollard::query_parameters::{
    AttachContainerOptions, CreateContainerOptions, CreateImageOptions, KillContainerOptions,
    ListContainersOptions, ListNetworksOptions, ListVolumesOptions, LogsOptions,
    RemoveContainerOptions, RemoveVolumeOptions, WaitContainerOptions,
};
use futures_util::StreamExt;
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub const LABEL_MANAGED: &str = "net.nshub.bigit.managed";
pub const LABEL_RUNNER: &str = "net.nshub.bigit.runner";
pub const LABEL_JOB: &str = "net.nshub.bigit.job.id";
pub const LABEL_UID: &str = "net.nshub.bigit.job.uid";
pub const LABEL_ROLE: &str = "net.nshub.bigit.role";

/// Capabilities of the helper container (it only writes files it owns or
/// that the build container created).
const HELPER_CAPS: &[&str] = &["CHOWN", "DAC_OVERRIDE", "FOWNER"];
/// Path of the runner binary in the helper image (deploy/docker/runner.Dockerfile).
pub const HELPER_BINARY: &str = "/usr/local/bin/bigit-runner";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Helper,
    Build,
    Service,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::Helper => "helper",
            Role::Build => "build",
            Role::Service => "service",
        }
    }
}

/// What the daemon can enforce. Rootless daemons without cgroup v2
/// delegation cannot apply resource limits.
#[derive(Debug, Clone, Copy)]
pub struct DaemonCaps {
    pub memory: bool,
    pub cpu: bool,
    pub pids: bool,
    pub rootless: bool,
}

struct Shared {
    docker: Docker,
    cfg: DockerConfig,
    runner: String,
    builds_dir: String,
    caps: DaemonCaps,
    volumes: Vec<VolumeSpec>,
    images: GlobSet,
    services: GlobSet,
}

pub struct DockerExecutor {
    shared: Arc<Shared>,
}

fn globs(patterns: &[String]) -> anyhow::Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        b.add(Glob::new(p)?);
    }
    Ok(b.build()?)
}

/// Connects to the configured daemon.
pub fn connect(cfg: &DockerConfig) -> anyhow::Result<Docker> {
    let docker = match &cfg.host {
        Some(h) => Docker::connect_with_host(h)?,
        None => Docker::connect_with_defaults()?,
    };
    // Requests that wait (image pulls) get a generous timeout; streaming
    // bodies (attach, logs) are not bounded by it.
    Ok(docker.with_timeout(Duration::from_secs(600)))
}

impl DockerExecutor {
    pub async fn new(runner: &RunnerConfig) -> anyhow::Result<DockerExecutor> {
        let cfg = runner.docker();
        cfg.validate()?;
        let docker = connect(&cfg)?;
        docker.ping().await?;
        let info = docker.info().await?;
        let rootless = info
            .security_options
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|o| o.contains("name=rootless"));
        let caps = DaemonCaps {
            memory: info.memory_limit.unwrap_or(false),
            cpu: info.cpu_cfs_quota.unwrap_or(false),
            pids: info.pids_limit.unwrap_or(false),
            rootless,
        };
        if rootless {
            tracing::info!(runner = %runner.name, "Docker daemon is rootless");
        }
        if cfg.memory.is_some() && !caps.memory {
            tracing::warn!(runner = %runner.name, "the Docker daemon cannot enforce memory limits (rootless without cgroup v2 delegation?); `memory` is NOT applied");
        }
        if cfg.cpus.is_some() && !caps.cpu {
            tracing::warn!(runner = %runner.name, "the Docker daemon cannot enforce CPU limits; `cpus` is NOT applied");
        }
        if !caps.pids {
            tracing::warn!(runner = %runner.name, "the Docker daemon cannot enforce process limits; `pids_limit` is NOT applied");
        }
        if cfg.privileged {
            tracing::error!(runner = %runner.name, "privileged = true: job containers run PRIVILEGED and can take over the Docker host; use this runner for trusted projects only");
        }
        if cfg.allow_docker_socket {
            tracing::error!(runner = %runner.name, "allow_docker_socket = true: jobs may be given the container runtime socket and can then control the daemon");
        }
        for w in cfg.security_warnings() {
            tracing::warn!(runner = %runner.name, "{w}");
        }
        let volumes = cfg
            .volumes
            .iter()
            .map(|v| parse_volume(v, cfg.allow_docker_socket))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(DockerExecutor {
            shared: Arc::new(Shared {
                docker,
                images: globs(&cfg.allowed_images)?,
                services: globs(&cfg.allowed_services)?,
                cfg,
                runner: runner.name.clone(),
                builds_dir: runner.builds_dir(),
                caps,
                volumes,
            }),
        })
    }

    pub fn caps(&self) -> DaemonCaps {
        self.shared.caps
    }

    /// Removes leftovers of earlier runs of this runner (crash, kill -9).
    pub async fn gc(&self) -> Sweep {
        sweep(
            &self.shared.docker,
            &format!("{LABEL_RUNNER}={}", self.shared.runner),
        )
        .await
    }
}

/// Counts of objects removed by a sweep.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Sweep {
    pub containers: usize,
    pub networks: usize,
    pub volumes: usize,
}

/// Removes every container, network and volume carrying `label` (`key=value`).
pub async fn sweep(docker: &Docker, label: &str) -> Sweep {
    let mut out = Sweep::default();
    let filters = HashMap::from([("label".to_owned(), vec![label.to_owned()])]);
    if let Ok(list) = docker
        .list_containers(Some(ListContainersOptions {
            all: true,
            filters: Some(filters.clone()),
            ..Default::default()
        }))
        .await
    {
        for c in list {
            if let Some(id) = c.id
                && docker
                    .remove_container(
                        &id,
                        Some(RemoveContainerOptions {
                            force: true,
                            v: true,
                            ..Default::default()
                        }),
                    )
                    .await
                    .is_ok()
            {
                out.containers += 1;
            }
        }
    }
    if let Ok(list) = docker
        .list_networks(Some(ListNetworksOptions {
            filters: Some(filters.clone()),
        }))
        .await
    {
        for n in list {
            if let Some(id) = n.id
                && docker.remove_network(&id).await.is_ok()
            {
                out.networks += 1;
            }
        }
    }
    if let Ok(list) = docker
        .list_volumes(Some(ListVolumesOptions {
            filters: Some(filters),
        }))
        .await
    {
        for v in list.volumes.unwrap_or_default() {
            if docker
                .remove_volume(&v.name, Some(RemoveVolumeOptions { force: true }))
                .await
                .is_ok()
            {
                out.volumes += 1;
            }
        }
    }
    out
}

/// Splits `repo[:tag]` / `repo@digest`. Untagged references get `latest` so a
/// pull never fetches every tag.
pub fn split_image(image: &str) -> (String, String) {
    if let Some((repo, digest)) = image.split_once('@') {
        return (repo.to_owned(), digest.to_owned());
    }
    let last_slash = image.rfind('/').map_or(0, |i| i + 1);
    match image[last_slash..].rfind(':') {
        Some(i) => (
            image[..last_slash + i].to_owned(),
            image[last_slash + i + 1..].to_owned(),
        ),
        None => (image.to_owned(), "latest".to_owned()),
    }
}

/// Registry host of an image reference, if it names one.
pub fn registry_host(image: &str) -> Option<&str> {
    let (first, rest) = image.split_once('/')?;
    if rest.is_empty() {
        return None;
    }
    (first.contains('.') || first.contains(':') || first == "localhost").then_some(first)
}

/// Default service aliases (GitLab): `tutum/wordpress:latest` gives
/// `tutum-wordpress` and `tutum__wordpress`.
pub fn service_aliases(image: &str, alias: Option<&str>) -> Vec<String> {
    let (repo, _) = split_image(image);
    let repo = match registry_host(&repo) {
        Some(host) => repo[host.len() + 1..].to_owned(),
        None => repo,
    };
    let mut out = Vec::new();
    if let Some(a) = alias {
        for a in a.split(',') {
            let a = a.trim();
            if valid_alias(a) {
                out.push(a.to_owned());
            }
        }
    }
    for candidate in [repo.replace('/', "-"), repo.replace('/', "__")] {
        if valid_alias(&candidate) && !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    out
}

fn valid_alias(a: &str) -> bool {
    !a.is_empty()
        && a.len() <= 63
        && a.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !a.starts_with(['-', '.'])
}

impl Executor for DockerExecutor {
    type Env = DockerEnv;

    fn kind(&self) -> &'static str {
        "docker"
    }

    async fn create(&self, ctx: &JobCtx) -> Result<DockerEnv, PhaseError> {
        let uid = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
        let sh = self.shared.clone();
        let prefix = format!("bigit-{}-j{}-{}", sh.runner, ctx.job.id, uid);
        let labels = HashMap::from([
            (LABEL_MANAGED.to_owned(), "true".to_owned()),
            (LABEL_RUNNER.to_owned(), sh.runner.clone()),
            (LABEL_JOB.to_owned(), ctx.job.id.to_string()),
            (LABEL_UID.to_owned(), uid.clone()),
        ]);
        let project = project_dir(&sh.builds_dir, &ctx.job.project.full_path)?;
        let tmp = format!("{project}.tmp");
        let vars = job_vars(&ctx.job, &project, &sh.builds_dir);
        let helper_url = sh
            .cfg
            .helper_server_url
            .clone()
            .unwrap_or_else(|| ctx.settings.server_url.clone());
        let mut env = DockerEnv {
            sh,
            uid,
            prefix: prefix.clone(),
            labels,
            network: format!("{prefix}-net"),
            volume: format!("{prefix}-builds"),
            project_dir: project,
            tmp_dir: tmp,
            image: String::new(),
            vars,
            helper_url,
            services: Vec::new(),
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

pub struct DockerEnv {
    sh: Arc<Shared>,
    uid: String,
    prefix: String,
    labels: HashMap<String, String>,
    network: String,
    volume: String,
    project_dir: String,
    tmp_dir: String,
    image: String,
    vars: Vec<JobVar>,
    helper_url: String,
    /// (container name, image) of started services.
    services: Vec<(String, String)>,
    steps: u32,
}

impl DockerEnv {
    fn docker(&self) -> &Docker {
        &self.sh.docker
    }

    fn labels(&self, role: Role) -> HashMap<String, String> {
        let mut l = self.labels.clone();
        l.insert(LABEL_ROLE.to_owned(), role.as_str().to_owned());
        l
    }

    async fn remove_all(&self) -> Sweep {
        sweep(self.docker(), &format!("{LABEL_UID}={}", self.uid)).await
    }

    /// Picks the pull policy: the first of the job's policies the runner allows,
    /// or the runner's default.
    fn pull_policy(&self, job_policies: &[PullPolicy]) -> Result<PullPolicy, PhaseError> {
        let allowed = &self.sh.cfg.pull_policy;
        if job_policies.is_empty() {
            return Ok(allowed[0]);
        }
        job_policies
            .iter()
            .find(|p| allowed.contains(p))
            .copied()
            .ok_or_else(|| {
                PhaseError::User(format!(
                    "pull_policy {:?} is not allowed by this runner (allowed: {:?})",
                    job_policies
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>(),
                    allowed.iter().map(ToString::to_string).collect::<Vec<_>>()
                ))
            })
    }

    /// Credentials for the BiGit registry (`CI_REGISTRY`), sent to the daemon
    /// only. Images from it are always pulled, so a cached private image is
    /// never reused by a project that cannot read it.
    fn registry_credentials(&self, ctx: &JobCtx, image: &str) -> Option<DockerCredentials> {
        let registry = ctx.job.variable("CI_REGISTRY")?.value.expose().to_owned();
        let host = registry_host(image)?;
        if !host.eq_ignore_ascii_case(&registry) {
            return None;
        }
        Some(DockerCredentials {
            username: Some("gitlab-ci-token".into()),
            password: Some(ctx.job.token.expose().to_owned()),
            serveraddress: Some(registry),
            ..Default::default()
        })
    }

    async fn ensure_image(
        &self,
        ctx: &JobCtx,
        image: &str,
        mut policy: PullPolicy,
        creds: Option<DockerCredentials>,
    ) -> Result<(), PhaseError> {
        if creds.is_some() {
            policy = PullPolicy::Always;
        }
        let present = self
            .docker()
            .inspect_image(
                image,
                None::<bollard::query_parameters::InspectImageOptions>,
            )
            .await
            .is_ok();
        match policy {
            PullPolicy::Never if present => return Ok(()),
            PullPolicy::Never => {
                return Err(PhaseError::User(format!(
                    "image {image} is not present and the pull policy is `never`"
                )));
            }
            PullPolicy::IfNotPresent if present => {
                ctx.trace
                    .info(&format!("Using locally found image {image}"));
                return Ok(());
            }
            _ => {}
        }
        ctx.trace.info(&format!("Pulling docker image {image} ..."));
        let (repo, tag) = split_image(image);
        let opts = CreateImageOptions {
            from_image: Some(repo),
            tag: Some(tag),
            ..Default::default()
        };
        let mut stream = self.docker().create_image(Some(opts), None, creds);
        while let Some(item) = stream.next().await {
            if let Err(e) = item {
                let msg = e.to_string();
                let user = [
                    "not found",
                    "manifest unknown",
                    "pull access denied",
                    "unauthorized",
                    "invalid reference",
                ]
                .iter()
                .any(|m| msg.to_ascii_lowercase().contains(m));
                let text = format!("failed to pull image {image}: {msg}");
                return Err(if user {
                    PhaseError::User(text)
                } else {
                    PhaseError::Failed(text)
                });
            }
        }
        Ok(())
    }

    fn build_user(&self) -> BuildUser {
        match self.sh.cfg.job_user() {
            JobUser::Image => BuildUser::Image,
            JobUser::Id { uid, gid } => BuildUser::Id { uid, gid },
        }
    }

    fn host_config(&self, role: Role) -> HostConfig {
        let cfg = &self.sh.cfg;
        let caps = self.sh.caps;
        let mut mounts = Vec::new();
        if role != Role::Service {
            mounts.push(Mount {
                target: Some(self.sh.builds_dir.clone()),
                source: Some(self.volume.clone()),
                typ: Some(MountType::VOLUME),
                read_only: Some(false),
                ..Default::default()
            });
        }
        if role == Role::Build {
            for v in &self.sh.volumes {
                mounts.push(Mount {
                    target: Some(v.target.clone()),
                    source: Some(v.source.clone()),
                    typ: Some(if v.bind {
                        MountType::BIND
                    } else {
                        MountType::VOLUME
                    }),
                    read_only: Some(v.read_only),
                    ..Default::default()
                });
            }
        }
        let cap_add: Vec<String> = match role {
            Role::Helper => HELPER_CAPS.iter().map(|s| (*s).to_owned()).collect(),
            Role::Build => cfg.build_cap_add(),
            Role::Service => cfg.service_cap_add(),
        };
        let memory = cfg.memory.filter(|_| caps.memory).map(|m| m.0 as i64);
        let tmpfs = (role == Role::Helper)
            .then(|| HashMap::from([("/tmp".to_owned(), "rw,nosuid,nodev,size=64m".to_owned())]));
        HostConfig {
            cap_drop: Some(vec!["ALL".to_owned()]),
            cap_add: Some(cap_add),
            security_opt: Some(vec!["no-new-privileges:true".to_owned()]),
            privileged: Some(role != Role::Helper && cfg.privileged),
            pids_limit: caps.pids.then_some(cfg.pids_limit),
            memory,
            memory_swap: memory,
            nano_cpus: cfg.nano_cpus().filter(|_| caps.cpu),
            network_mode: Some(self.network.clone()),
            readonly_rootfs: Some(role == Role::Helper),
            tmpfs,
            mounts: Some(mounts),
            extra_hosts: (!cfg.extra_hosts.is_empty()).then(|| cfg.extra_hosts.clone()),
            init: Some(role != Role::Service),
            ipc_mode: Some("private".to_owned()),
            publish_all_ports: Some(false),
            auto_remove: Some(false),
            ..Default::default()
        }
    }

    async fn setup(&mut self, ctx: &JobCtx) -> Result<(), PhaseError> {
        let trace = &ctx.trace;
        let image = ctx
            .job
            .image
            .as_ref()
            .map(|i| i.name.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.sh.cfg.default_image.clone());
        if !self.sh.images.is_match(&image) {
            return Err(PhaseError::User(format!(
                "the image {image} is not allowed by this runner (allowed_images)"
            )));
        }
        if self.sh.cfg.privileged {
            trace.warn("This runner runs job containers in privileged mode");
        }
        for w in self.sh.cfg.security_warnings() {
            trace.warn(&w);
        }
        let job_policies = ctx
            .job
            .image
            .as_ref()
            .map(|i| i.pull_policy.clone())
            .unwrap_or_default();
        let policy = self.pull_policy(&job_policies)?;
        trace.info(&format!("Using Docker executor with image {image} ..."));
        self.docker()
            .create_volume(VolumeCreateRequest {
                name: Some(self.volume.clone()),
                labels: Some(self.labels(Role::Build)),
                ..Default::default()
            })
            .await
            .map_err(|e| PhaseError::Failed(format!("cannot create volume: {e}")))?;
        self.docker()
            .create_network(NetworkCreateRequest {
                name: self.network.clone(),
                driver: Some("bridge".into()),
                internal: Some(false),
                attachable: Some(false),
                enable_ipv6: Some(false),
                labels: Some(self.labels(Role::Build)),
                ..Default::default()
            })
            .await
            .map_err(|e| PhaseError::Failed(format!("cannot create network: {e}")))?;
        let helper_image = self.sh.cfg.helper_image.clone();
        self.ensure_image(ctx, &helper_image, self.sh.cfg.helper_pull_policy, None)
            .await
            .map_err(|e| match e {
                PhaseError::User(m) | PhaseError::Failed(m) => {
                    PhaseError::Failed(format!("helper image: {m}"))
                }
                PhaseError::Aborted => PhaseError::Aborted,
            })?;
        let creds = self.registry_credentials(ctx, &image);
        self.ensure_image(ctx, &image, policy, creds).await?;
        self.image = image;
        self.start_services(ctx).await
    }

    async fn start_services(&mut self, ctx: &JobCtx) -> Result<(), PhaseError> {
        if ctx.job.services.is_empty() {
            return Ok(());
        }
        let trace = &ctx.trace;
        // Services receive plain job variables (GitLab passes job variables to
        // services), never masked or file variables: their environment is
        // visible to anyone who can inspect the container.
        let mut base_env: Vec<String> = self
            .vars
            .iter()
            .filter(|v| !v.masked && !v.file && script::valid_key(&v.key))
            .map(|v| format!("{}={}", v.key, v.value.expose()))
            .collect();
        base_env.retain(|e| !e.contains('\0'));
        let mut targets = Vec::new();
        for (i, svc) in ctx.job.services.iter().enumerate() {
            let name = svc.name.trim();
            if !self.sh.services.is_match(name) {
                return Err(PhaseError::User(format!(
                    "the service image {name} is not allowed by this runner (allowed_services)"
                )));
            }
            let policy = self.pull_policy(&[])?;
            let creds = self.registry_credentials(ctx, name);
            self.ensure_image(ctx, name, policy, creds).await?;
            let aliases = service_aliases(name, svc.alias.as_deref());
            trace.info(&format!(
                "Starting service {name} as {} ...",
                aliases.join(", ")
            ));
            let mut env = base_env.clone();
            for v in &svc.variables {
                if script::valid_key(&v.key) && !v.value.expose().contains('\0') {
                    env.push(format!("{}={}", v.key, v.value.expose()));
                }
            }
            let cname = format!("{}-svc{i}", self.prefix);
            let body = ContainerCreateBody {
                image: Some(name.to_owned()),
                env: Some(env),
                entrypoint: svc.entrypoint.clone(),
                cmd: svc.command.clone(),
                labels: Some(self.labels(Role::Service)),
                host_config: Some(self.host_config(Role::Service)),
                networking_config: Some(NetworkingConfig {
                    endpoints_config: Some(HashMap::from([(
                        self.network.clone(),
                        EndpointSettings {
                            aliases: Some(aliases.clone()),
                            ..Default::default()
                        },
                    )])),
                }),
                ..Default::default()
            };
            self.docker()
                .create_container(
                    Some(CreateContainerOptions {
                        name: Some(cname.clone()),
                        ..Default::default()
                    }),
                    body,
                )
                .await
                .map_err(|e| PhaseError::Failed(format!("cannot create service {name}: {e}")))?;
            self.docker()
                .start_container(&cname, None)
                .await
                .map_err(|e| PhaseError::Failed(format!("cannot start service {name}: {e}")))?;
            self.services.push((cname, name.to_owned()));
            if let Ok(img) = self
                .docker()
                .inspect_image(name, None::<bollard::query_parameters::InspectImageOptions>)
                .await
            {
                let ports = img.config.and_then(|c| c.exposed_ports).unwrap_or_default();
                if let Some(alias) = aliases.first() {
                    for p in ports {
                        let (port, proto) = p.split_once('/').unwrap_or((p.as_str(), "tcp"));
                        if proto == "tcp" && port.parse::<u16>().is_ok() {
                            targets.push(format!("{alias}:{port}"));
                        }
                    }
                }
            }
        }
        if targets.is_empty() {
            return Ok(());
        }
        trace.info(&format!(
            "Waiting for services to be up and running (timeout {} seconds)...",
            self.sh.cfg.service_wait_timeout
        ));
        let mut req = helper_request(
            ctx,
            HelperAction::WaitServices,
            &self.helper_url,
            None,
            &self.project_dir,
            &self.tmp_dir,
            true,
        );
        req.wait_for = targets;
        req.wait_timeout = self.sh.cfg.service_wait_timeout;
        match self.run_helper(ctx, &req, "wait").await {
            StepResult::Exit(0) => Ok(()),
            StepResult::Aborted => Err(PhaseError::Aborted),
            other => {
                trace.warn(&format!("Service health check did not pass ({other:?})"));
                self.dump_service_logs(ctx).await;
                Ok(())
            }
        }
    }

    async fn dump_service_logs(&self, ctx: &JobCtx) {
        for (cname, image) in &self.services {
            ctx.trace.section_start(
                &format!("service_logs_{}", short(cname)),
                &format!("Service {image} logs"),
            );
            let mut logs = self.docker().logs(
                cname,
                Some(LogsOptions {
                    stdout: true,
                    stderr: true,
                    tail: "100".to_owned(),
                    ..Default::default()
                }),
            );
            while let Some(Ok(chunk)) = logs.next().await {
                ctx.trace.write(&chunk.into_bytes());
            }
            ctx.trace
                .section_end(&format!("service_logs_{}", short(cname)));
        }
    }

    async fn run_helper(
        &mut self,
        ctx: &JobCtx,
        req: &crate::helper::HelperRequest,
        what: &str,
    ) -> StepResult {
        let mut req = req.clone();
        req.build_user = Some(self.build_user());
        let mut line = match serde_json::to_vec(&req) {
            Ok(v) => v,
            Err(e) => return StepResult::System(format!("cannot encode helper request: {e}")),
        };
        line.push(b'\n');
        self.steps += 1;
        let name = format!("{}-helper-{what}-{}", self.prefix, self.steps);
        let body = ContainerCreateBody {
            image: Some(self.sh.cfg.helper_image.clone()),
            entrypoint: Some(vec![HELPER_BINARY.to_owned(), "helper".to_owned()]),
            cmd: Some(vec![]),
            user: Some("0:0".to_owned()),
            working_dir: Some("/".to_owned()),
            env: Some(vec!["HOME=/tmp".to_owned()]),
            labels: Some(self.labels(Role::Helper)),
            host_config: Some(self.host_config(Role::Helper)),
            ..Default::default()
        };
        self.run_attached(ctx, &name, body, line, Duration::from_secs(6 * 3600))
            .await
    }

    /// Creates a container, feeds `stdin` to it, streams its output into the
    /// trace and returns its exit code. The container is removed afterwards.
    async fn run_attached(
        &self,
        ctx: &JobCtx,
        name: &str,
        mut body: ContainerCreateBody,
        stdin: Vec<u8>,
        limit: Duration,
    ) -> StepResult {
        body.open_stdin = Some(true);
        body.stdin_once = Some(true);
        body.attach_stdin = Some(true);
        body.attach_stdout = Some(true);
        body.attach_stderr = Some(true);
        body.tty = Some(false);
        let res = self.run_attached_inner(ctx, name, body, stdin, limit).await;
        let _ = self
            .docker()
            .remove_container(
                name,
                Some(RemoveContainerOptions {
                    force: true,
                    v: true,
                    ..Default::default()
                }),
            )
            .await;
        res
    }

    async fn run_attached_inner(
        &self,
        ctx: &JobCtx,
        name: &str,
        body: ContainerCreateBody,
        stdin: Vec<u8>,
        limit: Duration,
    ) -> StepResult {
        let docker = self.docker();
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
            return StepResult::System(format!("cannot create container: {e}"));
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
            Err(e) => return StepResult::System(format!("cannot attach to container: {e}")),
        };
        if let Err(e) = docker.start_container(name, None).await {
            return StepResult::System(format!("cannot start container: {e}"));
        }
        let mut input = attached.input;
        let writer = async move {
            let _ = input.write_all(&stdin).await;
            let _ = input.flush().await;
            let _ = input.shutdown().await;
            // Keep the write half alive until output ends: dropping it may
            // close the hijacked connection early on some transports.
            input
        };
        let deadline = tokio::time::sleep(limit);
        tokio::pin!(deadline);
        let mut writer = Box::pin(writer);
        let mut _input_keepalive = None;
        let mut timed_out = false;
        let mut aborted = false;
        loop {
            tokio::select! {
                w = &mut writer, if _input_keepalive.is_none() => {
                    _input_keepalive = Some(w);
                }
                chunk = attached.output.next() => match chunk {
                    Some(Ok(LogOutput::StdOut { message } | LogOutput::StdErr { message } | LogOutput::Console { message })) => {
                        ctx.trace.write(&message);
                    }
                    Some(Ok(LogOutput::StdIn { .. })) => {}
                    Some(Err(e)) => {
                        tracing::debug!(error = %e, "attach stream ended with an error");
                        break;
                    }
                    None => break,
                },
                _ = &mut deadline => { timed_out = true; break; }
                _ = ctx.abort.aborted() => { aborted = true; break; }
            }
        }
        if timed_out || aborted {
            let _ = docker
                .kill_container(
                    name,
                    Some(KillContainerOptions {
                        signal: "SIGKILL".to_owned(),
                    }),
                )
                .await;
            return if aborted {
                StepResult::Aborted
            } else {
                StepResult::TimedOut
            };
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
                Some(Err(e)) => return StepResult::System(format!("waiting for the container failed: {e}")),
                None => return StepResult::System("the container wait ended without status".into()),
            },
            _ = ctx.abort.aborted() => return StepResult::Aborted,
        };
        if let Ok(info) = docker.inspect_container(name, None).await
            && info.state.and_then(|s| s.oom_killed) == Some(true)
        {
            ctx.trace
                .warn("The container was killed because it ran out of memory");
        }
        StepResult::Exit(i32::try_from(code).unwrap_or(1))
    }
}

fn short(name: &str) -> String {
    name.rsplit('-').next().unwrap_or(name).to_owned()
}

impl JobEnv for DockerEnv {
    async fn prepare(&mut self, ctx: &JobCtx) -> Result<(), PhaseError> {
        let url = clone_url(&ctx.job, self.sh.cfg.helper_server_url.as_deref())?;
        let req = helper_request(
            ctx,
            HelperAction::Prepare,
            &self.helper_url,
            Some(url),
            &self.project_dir,
            &self.tmp_dir,
            true,
        );
        match self.run_helper(ctx, &req, "prepare").await {
            StepResult::Exit(0) => Ok(()),
            StepResult::Aborted => Err(PhaseError::Aborted),
            StepResult::Exit(c) => Err(PhaseError::Failed(format!(
                "preparing the job failed (helper exit code {c})"
            ))),
            StepResult::TimedOut => Err(PhaseError::Failed("preparing the job timed out".into())),
            StepResult::System(m) => Err(PhaseError::Failed(m)),
        }
    }

    async fn run_step(&mut self, ctx: &JobCtx, step: &Step, limit: Duration) -> StepResult {
        let vars = script_vars(&self.vars);
        // Scripts and file variables live in the job's private scratch
        // directory, which belongs to the job's user.
        let scratch = job_scratch_dir(&self.tmp_dir);
        let (body, warnings) = script::build(&script::ScriptSpec {
            vars: &vars,
            tmp_dir: &scratch,
            project_dir: &self.project_dir,
            commands: &step.script,
        });
        for k in warnings.invalid_keys {
            ctx.trace.warn(&format!(
                "Variable {k} has an invalid name and is not exported"
            ));
        }
        for k in warnings.nul_values {
            ctx.trace.warn(&format!(
                "Variable {k} contains a NUL byte and is not exported"
            ));
        }
        let path = format!("{scratch}/{}.sh", step.name);
        let stdin = script::bootstrap(&body, &path).into_bytes();
        self.steps += 1;
        let name = format!("{}-build-{}", self.prefix, self.steps);
        let entrypoint = ctx.job.image.as_ref().and_then(|i| i.entrypoint.clone());
        let job_user = self.sh.cfg.job_user();
        let container = ContainerCreateBody {
            image: Some(self.image.clone()),
            entrypoint,
            cmd: Some(vec!["sh".to_owned()]),
            user: job_user.docker_user(),
            // A uid without a passwd entry would get HOME=/ (not writable).
            env: (!job_user.may_be_root())
                .then(|| vec![format!("HOME={}", job_home_dir(&self.tmp_dir))]),
            working_dir: Some(self.project_dir.clone()),
            labels: Some(self.labels(Role::Build)),
            host_config: Some(self.host_config(Role::Build)),
            ..Default::default()
        };
        self.run_attached(ctx, &name, container, stdin, limit).await
    }

    async fn finish(&mut self, ctx: &JobCtx, succeeded: bool) -> Result<(), PhaseError> {
        let has_work = ctx
            .job
            .cache
            .iter()
            .any(|c| c.policy.pushes() && c.when.applies(succeeded))
            || ctx.job.artifacts.iter().any(|a| a.when.applies(succeeded));
        if !has_work {
            return Ok(());
        }
        let req = helper_request(
            ctx,
            HelperAction::Finish,
            &self.helper_url,
            None,
            &self.project_dir,
            &self.tmp_dir,
            succeeded,
        );
        match self.run_helper(ctx, &req, "finish").await {
            StepResult::Exit(0) => Ok(()),
            StepResult::Aborted => Err(PhaseError::Aborted),
            StepResult::Exit(c) => Err(PhaseError::Failed(format!(
                "uploading artifacts failed (helper exit code {c})"
            ))),
            StepResult::TimedOut => Err(PhaseError::Failed("uploading artifacts timed out".into())),
            StepResult::System(m) => Err(PhaseError::Failed(m)),
        }
    }

    async fn cleanup(self, _ctx: &JobCtx) {
        let swept = self.remove_all().await;
        tracing::debug!(
            containers = swept.containers,
            networks = swept.networks,
            volumes = swept.volumes,
            "job resources removed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_references() {
        assert_eq!(split_image("alpine"), ("alpine".into(), "latest".into()));
        assert_eq!(split_image("alpine:3.21"), ("alpine".into(), "3.21".into()));
        assert_eq!(
            split_image("localhost:5000/a/b"),
            ("localhost:5000/a/b".into(), "latest".into())
        );
        assert_eq!(
            split_image("localhost:5000/a/b:1"),
            ("localhost:5000/a/b".into(), "1".into())
        );
        assert_eq!(
            split_image("alpine@sha256:abc"),
            ("alpine".into(), "sha256:abc".into())
        );
        assert_eq!(
            registry_host("bigit-docker.nshub.net/g/p:1"),
            Some("bigit-docker.nshub.net")
        );
        assert_eq!(registry_host("localhost:5000/x"), Some("localhost:5000"));
        assert_eq!(registry_host("library/alpine"), None);
        assert_eq!(registry_host("alpine"), None);
    }

    #[test]
    fn aliases() {
        assert_eq!(
            service_aliases("postgres:16", Some("db")),
            vec!["db", "postgres"]
        );
        assert_eq!(
            service_aliases("tutum/wordpress:latest", None),
            vec!["tutum-wordpress", "tutum__wordpress"]
        );
        assert_eq!(
            service_aliases("registry.example.com/team/redis:7", None),
            vec!["team-redis", "team__redis"]
        );
        assert_eq!(
            service_aliases("redis", Some("bad alias,cache")),
            vec!["cache", "redis"]
        );
    }
}

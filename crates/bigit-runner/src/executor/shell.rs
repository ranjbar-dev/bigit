//! Shell executor (Unix only).
//!
//! Jobs run as the runner's own user, directly on the host, in
//! `<builds_dir>/<runner>/<project_id>/<slot>`, with an environment cleared
//! down to a fixed PATH, HOME, DOCKER_CONFIG and locale plus the job variables.
//! There is no sandbox: a job can read and write anything the runner's user can. Use it
//! only for trusted projects (SECURITY.md §7); the config refuses it unless
//! `trusted_projects_only = true`, and it refuses to run as root.

use super::{
    Executor, JobEnv, JobVar, PhaseError, StepResult, clone_url, helper_request, job_vars,
    script_vars,
};
use crate::config::RunnerConfig;
use crate::helper::{self, HelperAction};
use crate::job::JobCtx;
use crate::protocol::Step;
use crate::script;
use rustix::process::{Pid, Signal, kill_process_group};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;

const SAFE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// Time between SIGTERM and SIGKILL when stopping a step.
const KILL_GRACE: Duration = Duration::from_secs(5);

pub struct ShellExecutor {
    runner: String,
    builds_dir: String,
    shell: String,
}

impl ShellExecutor {
    pub fn new(runner: &RunnerConfig) -> anyhow::Result<ShellExecutor> {
        if rustix::process::geteuid().is_root() {
            anyhow::bail!(
                "the shell executor refuses to run as root; run bigit-runner as a dedicated unprivileged user"
            );
        }
        let cfg = runner.shell.clone().unwrap_or_default();
        if !cfg.trusted_projects_only {
            anyhow::bail!(
                "the shell executor requires `[runners.shell] trusted_projects_only = true`"
            );
        }
        let shell = match cfg.shell {
            Some(s) => s,
            None if Path::new("/bin/bash").exists() || Path::new("/usr/bin/bash").exists() => {
                "bash".into()
            }
            None => "sh".into(),
        };
        tracing::warn!(
            runner = %runner.name,
            "shell executor: jobs run unsandboxed as this user; only trusted projects may use this runner"
        );
        Ok(ShellExecutor {
            runner: runner.name.clone(),
            builds_dir: runner.builds_dir(),
            shell,
        })
    }
}

pub struct ShellEnv {
    dir: PathBuf,
    tmp: PathBuf,
    project_dir: String,
    tmp_dir: String,
    vars: Vec<JobVar>,
    shell: String,
    home: String,
    docker_config: PathBuf,
}

/// Gives a job its own Docker client configuration in `dir`, based on the runner
/// user's (`base`). Jobs share HOME, and with it `~/.docker/config.json`: a
/// `docker login` in one job replaced the credentials of the others, whose pushes then
/// failed with 401 once that job had ended and its token was revoked. `config.json` is
/// copied, so the operator's settings (current context, static logins) still apply;
/// everything else (contexts, buildx builders, CLI plugins) is linked.
fn docker_config(base: &Path, dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
    std::fs::DirBuilder::new().mode(0o700).create(dir)?;
    let base = std::path::absolute(base)?;
    let entries = match std::fs::read_dir(&base) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let name = entry?.file_name();
        let (from, to) = (base.join(&name), dir.join(&name));
        if name == "config.json" {
            std::fs::copy(&from, &to)?;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o600))?;
        } else if !name.to_string_lossy().starts_with("config.json") {
            // Not the temporary files of a `docker login` that is writing the original.
            symlink(&from, &to)?;
        }
    }
    Ok(())
}

async fn remove_tree(p: &Path) {
    if tokio::fs::symlink_metadata(p).await.is_ok() {
        let _ = tokio::fs::remove_dir_all(p).await;
    }
}

impl Executor for ShellExecutor {
    type Env = ShellEnv;

    fn kind(&self) -> &'static str {
        "shell"
    }

    async fn create(&self, ctx: &JobCtx) -> Result<ShellEnv, PhaseError> {
        // Storage paths come from IDs only.
        let dir = PathBuf::from(format!(
            "{}/{}/{}/{}",
            self.builds_dir, self.runner, ctx.job.project.id, ctx.slot
        ));
        let tmp = PathBuf::from(format!("{}.tmp", dir.display()));
        remove_tree(&dir).await;
        remove_tree(&tmp).await;
        for d in [&dir, &tmp] {
            tokio::fs::create_dir_all(d)
                .await
                .map_err(|e| PhaseError::Failed(format!("cannot create {}: {e}", d.display())))?;
        }
        use std::os::unix::fs::PermissionsExt;
        let _ = tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700)).await;
        let project_dir = dir.to_string_lossy().into_owned();
        let tmp_dir = tmp.to_string_lossy().into_owned();
        let vars = job_vars(&ctx.job, &project_dir, &self.builds_dir);
        let home = std::env::var("HOME").unwrap_or_else(|_| tmp_dir.clone());
        let docker_dir = tmp.join("docker-config");
        let base = std::env::var_os("DOCKER_CONFIG")
            .filter(|v| !v.is_empty())
            .map_or_else(|| Path::new(&home).join(".docker"), PathBuf::from);
        let target = docker_dir.clone();
        tokio::task::spawn_blocking(move || docker_config(&base, &target))
            .await
            .map_err(std::io::Error::other)
            .flatten()
            .map_err(|e| {
                PhaseError::Failed(format!("cannot prepare the job's Docker config: {e}"))
            })?;
        ctx.trace.info(&format!(
            "Using Shell executor ({}) in {project_dir} ...",
            self.shell
        ));
        Ok(ShellEnv {
            dir,
            tmp,
            project_dir,
            tmp_dir,
            vars,
            shell: self.shell.clone(),
            home,
            docker_config: docker_dir,
        })
    }
}

impl ShellEnv {
    async fn helper(&self, ctx: &JobCtx, req: helper::HelperRequest) -> Result<(), PhaseError> {
        let trace = ctx.trace.clone();
        tokio::select! {
            r = helper::run(&req, &trace) => r.map_err(|e| PhaseError::Failed(e.to_string())),
            _ = ctx.abort.aborted() => Err(PhaseError::Aborted),
        }
    }
}

fn signal_group(pgid: u32, sig: Signal) {
    if let Some(pid) = i32::try_from(pgid).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(pid, sig);
    }
}

impl JobEnv for ShellEnv {
    async fn prepare(&mut self, ctx: &JobCtx) -> Result<(), PhaseError> {
        let url = clone_url(&ctx.job, None)?;
        let req = helper_request(
            ctx,
            HelperAction::Prepare,
            &ctx.settings.server_url,
            Some(url),
            &self.project_dir,
            &self.tmp_dir,
            true,
        );
        self.helper(ctx, req).await
    }

    async fn run_step(&mut self, ctx: &JobCtx, step: &Step, limit: Duration) -> StepResult {
        let vars = script_vars(&self.vars);
        let (body, warnings) = script::build(&script::ScriptSpec {
            vars: &vars,
            tmp_dir: &self.tmp_dir,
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
        let path = self.tmp.join(format!("{}.sh", step.name));
        {
            use std::os::unix::fs::OpenOptionsExt;
            let written = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)
                .and_then(|mut f| std::io::Write::write_all(&mut f, body.as_bytes()));
            if let Err(e) = written {
                return StepResult::System(format!("cannot write the job script: {e}"));
            }
        }
        let mut cmd = tokio::process::Command::new(&self.shell);
        cmd.arg(&path)
            .current_dir(&self.dir)
            .env_clear()
            .env("PATH", SAFE_PATH)
            .env("HOME", &self.home)
            .env("DOCKER_CONFIG", &self.docker_config)
            .env("LANG", "C.UTF-8")
            .env("SHELL", format!("/bin/{}", self.shell))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        if let Ok(u) = std::env::var("USER") {
            cmd.env("USER", &u).env("LOGNAME", &u);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return StepResult::System(format!("cannot start {}: {e}", self.shell)),
        };
        let Some(pgid) = child.id() else {
            return StepResult::System("the job process exited before it was tracked".into());
        };
        let mut readers = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            let t = ctx.trace.clone();
            readers.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 16 * 1024];
                while let Ok(n) = out.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    t.write(&buf[..n]);
                }
            }));
        }
        if let Some(mut err) = child.stderr.take() {
            let t = ctx.trace.clone();
            readers.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 16 * 1024];
                while let Ok(n) = err.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    t.write(&buf[..n]);
                }
            }));
        }
        enum End {
            Exited(std::io::Result<std::process::ExitStatus>),
            TimedOut,
            Aborted,
        }
        let end = tokio::select! {
            s = child.wait() => End::Exited(s),
            _ = tokio::time::sleep(limit) => End::TimedOut,
            _ = ctx.abort.aborted() => End::Aborted,
        };
        let status = match end {
            End::Exited(s) => Some(s),
            End::TimedOut | End::Aborted => {
                signal_group(pgid, Signal::TERM);
                if tokio::time::timeout(KILL_GRACE, child.wait())
                    .await
                    .is_err()
                {
                    signal_group(pgid, Signal::KILL);
                    let _ = child.wait().await;
                }
                None
            }
        };
        // Background processes left by the job would keep the pipes open.
        signal_group(pgid, Signal::KILL);
        for r in readers {
            let abort = r.abort_handle();
            if tokio::time::timeout(Duration::from_secs(2), r)
                .await
                .is_err()
            {
                abort.abort();
            }
        }
        let _ = tokio::fs::remove_file(&path).await;
        match (status, end_kind(ctx)) {
            (_, Some(StepResult::Aborted)) => StepResult::Aborted,
            (None, _) => StepResult::TimedOut,
            (Some(Ok(s)), _) => {
                use std::os::unix::process::ExitStatusExt;
                StepResult::Exit(s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)))
            }
            (Some(Err(e)), _) => StepResult::System(format!("waiting for the job failed: {e}")),
        }
    }

    async fn finish(&mut self, ctx: &JobCtx, succeeded: bool) -> Result<(), PhaseError> {
        let req = helper_request(
            ctx,
            HelperAction::Finish,
            &ctx.settings.server_url,
            None,
            &self.project_dir,
            &self.tmp_dir,
            succeeded,
        );
        self.helper(ctx, req).await
    }

    async fn cleanup(self, _ctx: &JobCtx) {
        remove_tree(&self.dir).await;
        remove_tree(&self.tmp).await;
    }
}

fn end_kind(ctx: &JobCtx) -> Option<StepResult> {
    ctx.abort.is_aborted().then_some(StepResult::Aborted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn docker_config_is_copied_and_the_rest_is_linked() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("base");
        std::fs::create_dir_all(base.join("contexts/meta")).unwrap();
        std::fs::write(base.join("contexts/meta/m.json"), "ctx").unwrap();
        std::fs::write(base.join("config.json"), r#"{"currentContext":"rootless"}"#).unwrap();
        std::fs::write(base.join("config.json123"), "partial").unwrap();

        let (a, b) = (root.path().join("a"), root.path().join("b"));
        docker_config(&base, &a).unwrap();
        docker_config(&base, &b).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&a), 0o700);
        assert_eq!(mode(&a.join("config.json")), 0o600);
        assert!(!a.join("config.json123").exists());
        assert_eq!(
            std::fs::read_to_string(a.join("contexts/meta/m.json")).unwrap(),
            "ctx"
        );

        // A login in one job changes neither another job's file nor the runner user's.
        std::fs::write(a.join("config.json"), "job a").unwrap();
        for other in [&b, &base] {
            assert_eq!(
                std::fs::read_to_string(other.join("config.json")).unwrap(),
                r#"{"currentContext":"rootless"}"#
            );
        }
        // Removing the job's directory leaves the linked originals alone.
        std::fs::remove_dir_all(&a).unwrap();
        assert!(base.join("contexts/meta/m.json").exists());
    }

    #[test]
    fn docker_config_without_a_base_is_empty() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("job");
        docker_config(&root.path().join("missing"), &dir).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }
}

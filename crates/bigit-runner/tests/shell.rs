//! Shell executor tests (Unix only; they skip when run as root, which the
//! executor refuses).
#![cfg(unix)]

mod common;

use bigit_runner::client::Client;
use bigit_runner::config::{ByteSize, ExecutorKind, RunnerConfig, ShellConfig};
use bigit_runner::executor::shell::ShellExecutor;
use bigit_runner::job::{AbortReason, Outcome, RunnerSettings, run_job};
use common::*;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn runner(
    mock: &Mock,
    builds: &std::path::Path,
) -> Option<(Arc<ShellExecutor>, Arc<RunnerSettings>)> {
    let rc = RunnerConfig {
        name: "shelltest".into(),
        url: mock.url(),
        token_file: "/unused".into(),
        tls_ca_file: None,
        executor: ExecutorKind::Shell,
        builds_dir: Some(builds.to_string_lossy().into_owned()),
        max_job_timeout: None,
        trace_limit: ByteSize(16 << 20),
        max_artifact_size: ByteSize(1 << 30),
        max_extract_size: ByteSize(1 << 30),
        docker: None,
        shell: Some(ShellConfig {
            trusted_projects_only: true,
            shell: None,
        }),
        agent: None,
    };
    let exec = match ShellExecutor::new(&rc) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("SKIPPED: {e}");
            return None;
        }
    };
    let settings = Arc::new(RunnerSettings {
        name: rc.name.clone(),
        client: Client::new(&rc.url, None).unwrap(),
        server_url: rc.url.clone(),
        ca_pem: None,
        builds_dir: rc.builds_dir(),
        trace_limit: rc.trace_limit.0,
        max_artifact_size: rc.max_artifact_size.0,
        max_extract_size: rc.max_extract_size.0,
        max_job_timeout: None,
        keepalive_interval: Duration::from_secs(2),
        trace_interval: Duration::from_millis(200),
        final_update_budget: Duration::from_secs(10),
    });
    Some((Arc::new(exec), settings))
}

fn register(mock: &Mock, v: &serde_json::Value) -> bigit_runner::protocol::JobPayload {
    let id = v["id"].as_i64().unwrap();
    mock.with(|s| {
        s.job_tokens
            .insert(id, v["token"].as_str().unwrap().to_owned())
    });
    serde_json::from_value(v.clone()).unwrap()
}

/// True while the process exists and is not a zombie (a killed orphan stays a
/// zombie until its new parent reaps it, which may never happen in a container
/// whose PID 1 does not reap).
fn pid_alive(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    // Format: "pid (comm) state ..."; comm may contain spaces or parens.
    let state = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap_or("?");
    !matches!(state, "Z" | "X")
}

fn bg_pid(trace: &str) -> Option<u32> {
    trace
        .lines()
        .find_map(|l| l.strip_prefix("bgpid="))
        .and_then(|p| p.trim().parse().ok())
}

#[tokio::test]
async fn shell_job_runs_with_scrubbed_env_sources_and_artifacts() {
    let mock = start("127.0.0.1:0").await;
    let builds = tempfile::tempdir().unwrap();
    let Some((exec, settings)) = runner(&mock, builds.path()) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let repo = make_repo(dir.path());
    let mut v = job_json(200, &mock.url(), &[]);
    v["executor"] = "shell".into();
    if let Some((bare, sha)) = &repo {
        mock.with(|s| s.git_root = Some(("team/api".into(), bare.clone())));
        v["git"]["strategy"] = "fetch".into();
        v["git"]["sha"] = sha.clone().into();
    }
    v["steps"][0]["script"] = serde_json::json!([
        "echo \"secret is $MY_SECRET\"",
        "test -z \"$CARGO_MANIFEST_DIR\" && echo env-scrubbed",
        "echo \"dir=$CI_PROJECT_DIR\"",
        "if [ -f README.md ]; then cat README.md; fi",
        "echo built > out.txt"
    ]);
    v["artifacts"] =
        serde_json::json!([{"name": "default", "paths": ["out.txt"], "when": "on_success"}]);
    let job = register(&mock, &v);
    let outcome = run_job(exec, settings, job, 0, CancellationToken::new()).await;
    let text = String::from_utf8_lossy(&mock.trace(200)).into_owned();
    assert_eq!(outcome, Outcome::Success, "{text}");
    assert!(text.contains("secret is [MASKED]"), "{text}");
    if std::env::var_os("CARGO_MANIFEST_DIR").is_some() {
        assert!(text.contains("env-scrubbed"), "{text}");
    }
    let expected = format!("dir={}/shelltest/7/0", builds.path().display());
    assert!(text.contains(&expected), "{text}");
    if repo.is_some() {
        assert!(text.contains("hello from the repo"), "{text}");
    }
    assert!(mock.with(|s| s.uploads.iter().any(|u| u.job_id == 200)));
    // The build directory is removed after the job.
    assert!(!builds.path().join("shelltest/7/0").exists());
    assert!(!builds.path().join("shelltest/7/0.tmp").exists());
}

#[tokio::test]
async fn shell_timeout_kills_the_whole_process_group() {
    let mock = start("127.0.0.1:0").await;
    let builds = tempfile::tempdir().unwrap();
    let Some((exec, settings)) = runner(&mock, builds.path()) else {
        return;
    };
    let mut v = job_json(201, &mock.url(), &[]);
    v["steps"][0]["script"] = serde_json::json!(["sleep 301 &", "echo \"bgpid=$!\"", "sleep 300"]);
    v["timeout"] = 3.into();
    let job = register(&mock, &v);
    let started = std::time::Instant::now();
    let outcome = run_job(exec, settings, job, 0, CancellationToken::new()).await;
    assert_eq!(outcome, Outcome::Aborted(AbortReason::Timeout));
    assert!(started.elapsed() < Duration::from_secs(20));
    let text = String::from_utf8_lossy(&mock.trace(201)).into_owned();
    let pid = bg_pid(&text).expect("background pid in trace");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!pid_alive(pid), "background process {pid} survived");
    assert_eq!(
        mock.final_update(201).unwrap()["failure_reason"],
        "stuck_or_timeout_failure"
    );
}

#[tokio::test]
async fn shell_cancel_and_background_processes_after_success() {
    let mock = start("127.0.0.1:0").await;
    let builds = tempfile::tempdir().unwrap();
    let Some((exec, settings)) = runner(&mock, builds.path()) else {
        return;
    };
    // A background process left behind by a successful step is killed too.
    let mut v = job_json(202, &mock.url(), &[]);
    v["steps"][0]["script"] = serde_json::json!(["sleep 302 &", "echo \"bgpid=$!\""]);
    let job = register(&mock, &v);
    let outcome = run_job(
        exec.clone(),
        settings.clone(),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(outcome, Outcome::Success);
    let pid = bg_pid(&String::from_utf8_lossy(&mock.trace(202))).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!pid_alive(pid));

    // Server-side cancel.
    mock.with(|s| s.cancel_after_patches.insert(203, 1));
    let v = job_json(203, &mock.url(), &["echo started", "sleep 300"]);
    let job = register(&mock, &v);
    let started = std::time::Instant::now();
    let outcome = run_job(exec, settings, job, 1, CancellationToken::new()).await;
    assert_eq!(outcome, Outcome::Aborted(AbortReason::Canceled));
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(mock.final_update(203).unwrap()["state"], "canceled");
}

/// Two jobs at the same time, each writing its registry login the way `docker login`
/// does: neither sees the other's, during the job and after the other one has ended.
#[tokio::test]
async fn concurrent_shell_jobs_have_their_own_docker_login() {
    let mock = start("127.0.0.1:0").await;
    let builds = tempfile::tempdir().unwrap();
    let Some((exec, settings)) = runner(&mock, builds.path()) else {
        return;
    };
    let sync = tempfile::tempdir().unwrap();
    let dir = sync.path().display();
    let config = "${DOCKER_CONFIG:-$HOME/.docker}/config.json";
    // The slow job logs in first, and reads its login after the quick job has ended.
    let slow = [
        format!("echo login-slow > \"{config}\""),
        format!("touch {dir}/slow-in"),
        format!("while [ ! -e {dir}/quick-ended ]; do sleep 0.05; done"),
        format!("echo \"found $(cat \"{config}\")\""),
    ];
    let quick = [
        format!("while [ ! -e {dir}/slow-in ]; do sleep 0.05; done"),
        format!("echo login-quick > \"{config}\""),
        format!("echo \"found $(cat \"{config}\")\""),
    ];
    let mut jobs = Vec::new();
    for (id, script) in [(204, slow.as_slice()), (205, quick.as_slice())] {
        let mut v = job_json(id, &mock.url(), &[]);
        v["steps"][0]["script"] = serde_json::json!(script);
        v["timeout"] = 30.into();
        jobs.push(register(&mock, &v));
    }
    let quick_job = jobs.pop().unwrap();
    let slow_job = jobs.pop().unwrap();
    let ended = sync.path().join("quick-ended");
    let (slow, quick) = tokio::join!(
        run_job(
            exec.clone(),
            settings.clone(),
            slow_job,
            0,
            CancellationToken::new()
        ),
        async {
            let outcome = run_job(exec, settings, quick_job, 1, CancellationToken::new()).await;
            std::fs::write(ended, "").unwrap();
            outcome
        }
    );
    let text = |id| String::from_utf8_lossy(&mock.trace(id)).into_owned();
    assert_eq!(slow, Outcome::Success, "{}", text(204));
    assert_eq!(quick, Outcome::Success, "{}", text(205));
    assert!(text(204).contains("found login-slow"), "{}", text(204));
    assert!(text(205).contains("found login-quick"), "{}", text(205));
    // The logins are removed with the jobs.
    assert!(!builds.path().join("shelltest/7/0.tmp").exists());
    assert!(!builds.path().join("shelltest/7/1.tmp").exists());
}

//! Docker executor tests against a real daemon. They skip (with a printed
//! reason) when no daemon is reachable or the helper image is missing.
//!
//! Build the helper image first:
//! `docker build -f deploy/docker/runner.Dockerfile --target helper -t bigit-runner-helper:test .`
//!
//! Containers reach the in-process mock server through `host.docker.internal`.
//! Every Docker object these tests create carries a unique runner label and is
//! checked to be gone afterwards.

mod common;

use bigit_runner::client::Client;
use bigit_runner::config::{ByteSize, DockerConfig, ExecutorKind, RunnerConfig};
use bigit_runner::executor::docker::{DockerExecutor, LABEL_ROLE, LABEL_RUNNER, connect};
use bigit_runner::job::{AbortReason, Outcome, RunnerSettings, run_job};
use bigit_runner::protocol::{JobPayload, PullPolicy};
use bollard::Docker;
use bollard::models::HostConfig;
use bollard::query_parameters::{
    InspectContainerOptions, ListContainersOptions, ListNetworksOptions, ListVolumesOptions,
};
use common::*;
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn helper_image() -> String {
    std::env::var("BIGIT_RUNNER_TEST_HELPER_IMAGE")
        .unwrap_or_else(|_| "bigit-runner-helper:test".to_owned())
}

/// Prints a loud skip notice; with `BIGIT_RUNNER_REQUIRE_DOCKER=1` a skip
/// fails the test instead.
fn skip(reason: String) -> Option<Docker> {
    let banner = "!".repeat(78);
    eprintln!("\n{banner}\n!!! DOCKER TEST SKIPPED: {reason}\n{banner}\n");
    if std::env::var_os("BIGIT_RUNNER_REQUIRE_DOCKER").is_some() {
        panic!("BIGIT_RUNNER_REQUIRE_DOCKER is set but the test cannot run: {reason}");
    }
    None
}

/// Returns a daemon connection, or `None` (and prints why) to skip.
async fn docker_or_skip() -> Option<Docker> {
    let docker = match connect(&DockerConfig::default()) {
        Ok(d) => d,
        Err(e) => return skip(format!("cannot connect to Docker: {e}")),
    };
    if let Err(e) = docker.ping().await {
        return skip(format!("Docker daemon not reachable: {e}"));
    }
    if docker
        .inspect_image(
            &helper_image(),
            None::<bollard::query_parameters::InspectImageOptions>,
        )
        .await
        .is_err()
    {
        return skip(format!(
            "helper image {} not found (docker build -f deploy/docker/runner.Dockerfile --target helper -t {} .)",
            helper_image(),
            helper_image()
        ));
    }
    for img in ["alpine:3.21", "nginx:1.27-alpine"] {
        if docker
            .inspect_image(img, None::<bollard::query_parameters::InspectImageOptions>)
            .await
            .is_err()
        {
            return skip(format!("test image {img} not present (docker pull {img})"));
        }
    }
    Some(docker)
}

fn runner_name() -> String {
    format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..10])
}

fn runner_config(name: &str, mock: &Mock) -> RunnerConfig {
    RunnerConfig {
        name: name.to_owned(),
        url: mock.url(),
        token_file: "/unused".into(),
        tls_ca_file: None,
        executor: ExecutorKind::Docker,
        builds_dir: None,
        max_job_timeout: None,
        trace_limit: ByteSize(16 << 20),
        max_artifact_size: ByteSize(1 << 30),
        max_extract_size: ByteSize(1 << 30),
        docker: Some(DockerConfig {
            helper_image: helper_image(),
            helper_pull_policy: PullPolicy::Never,
            helper_server_url: Some(format!("http://host.docker.internal:{}", mock.addr.port())),
            extra_hosts: vec!["host.docker.internal:host-gateway".into()],
            pull_policy: vec![PullPolicy::IfNotPresent],
            allowed_images: vec!["alpine:*".into()],
            allowed_services: vec!["nginx:*".into()],
            memory: Some(ByteSize(512 << 20)),
            cpus: Some("1".into()),
            service_wait_timeout: 30,
            ..DockerConfig::default()
        }),
        shell: None,
        agent: None,
    }
}

fn settings(rc: &RunnerConfig) -> Arc<RunnerSettings> {
    Arc::new(RunnerSettings {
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
        trace_interval: Duration::from_millis(500),
        final_update_budget: Duration::from_secs(20),
    })
}

fn bind() -> String {
    std::env::var("BIGIT_RUNNER_TEST_BIND").unwrap_or_else(|_| "0.0.0.0:0".to_owned())
}

/// Counts containers, networks and volumes left with this runner's label.
async fn leftovers(docker: &Docker, runner: &str) -> (usize, usize, usize) {
    let filters = HashMap::from([("label".to_owned(), vec![format!("{LABEL_RUNNER}={runner}")])]);
    let c = docker
        .list_containers(Some(ListContainersOptions {
            all: true,
            filters: Some(filters.clone()),
            ..Default::default()
        }))
        .await
        .unwrap()
        .len();
    let n = docker
        .list_networks(Some(ListNetworksOptions {
            filters: Some(filters.clone()),
        }))
        .await
        .unwrap()
        .len();
    let v = docker
        .list_volumes(Some(ListVolumesOptions {
            filters: Some(filters),
        }))
        .await
        .unwrap()
        .volumes
        .unwrap_or_default()
        .len();
    (c, n, v)
}

fn register_job(mock: &Mock, v: &serde_json::Value) -> JobPayload {
    let id = v["id"].as_i64().unwrap();
    mock.with(|s| {
        s.job_tokens
            .insert(id, v["token"].as_str().unwrap().to_owned())
    });
    serde_json::from_value(v.clone()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn full_job_with_service_artifacts_cache_and_hardening() {
    let Some(docker) = docker_or_skip().await else {
        return;
    };
    let mock = start(&bind()).await;
    let name = runner_name();
    let rc = runner_config(&name, &mock);
    let exec = Arc::new(DockerExecutor::new(&rc).await.unwrap());
    let caps = exec.caps();
    eprintln!("daemon caps: {caps:?}");

    let dir = tempfile::tempdir().unwrap();
    let (bare, sha) = make_repo(dir.path()).expect("git is required for this test");
    mock.with(|s| s.git_root = Some(("team/api".into(), bare)));

    let mut v = job_json(100, &mock.url(), &[]);
    v["git"]["strategy"] = "fetch".into();
    v["git"]["sha"] = sha.clone().into();
    v["git"]["refspecs"] = serde_json::json!(["+refs/heads/main:refs/remotes/origin/main"]);
    v["services"] = serde_json::json!([{"name": "nginx:1.27-alpine", "alias": "web"}]);
    v["steps"][0]["script"] = serde_json::json!([
        "cat README.md",
        "echo \"secret is $MY_SECRET\"",
        "wget -q -O - http://web/ | grep -o 'Welcome to nginx'",
        "grep -E '^(CapEff|NoNewPrivs)' /proc/self/status",
        "test ! -e /var/run/docker.sock && test ! -e /run/docker.sock && echo no-docker-socket",
        "echo \"pwd=$(pwd)\"",
        "echo \"ids=$(id -u):$(id -g)\"",
        "echo \"home=$HOME\" && touch \"$HOME/.probe\" && echo home-writable",
        "touch build-dir-file && echo build-dir-writable",
        "if touch /root-probe 2>/dev/null; then echo ROOT-FS-WRITABLE; else echo root-fs-not-writable; fi",
        "if touch /builds/sibling 2>/dev/null; then echo BUILDS-ROOT-WRITABLE; else echo builds-root-not-writable; fi",
        "if touch \"$CI_PROJECT_DIR.tmp/planted\" 2>/dev/null; then echo HELPER-TMP-WRITABLE; else echo helper-tmp-protected; fi",
        "echo \"filevar=$(stat -c '%a %u:%g' \"$MY_FILE\") dir=$(stat -c '%a %u' \"$(dirname \"$MY_FILE\")\")\"",
        "echo \"readme=$(stat -c '%u' README.md)\"",
        "cat \"$MY_FILE\"; echo",
        "mkdir -p out .cache && echo artifact-content > out/result.txt && echo cached > .cache/data",
        "ln -s /etc/passwd out/passwd-link",
        "sleep 3"
    ]);
    v["variables"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"key": "MY_FILE", "value": "file-var-content", "file": true}));
    v["artifacts"] = serde_json::json!([{"name": "default", "paths": ["out/"], "exclude": [],
        "when": "on_success", "expire_in": "1 day", "reports": {"junit": []}}]);
    v["cache"] = serde_json::json!([{"key": "k1", "paths": [".cache/"], "policy": "pull-push", "when": "on_success"}]);
    let job = register_job(&mock, &v);

    // Capture the HostConfig of the running build container.
    let seen: Arc<Mutex<Option<HostConfig>>> = Arc::default();
    let watcher = {
        let (docker, seen, name) = (docker.clone(), seen.clone(), name.clone());
        tokio::spawn(async move {
            let filters = HashMap::from([(
                "label".to_owned(),
                vec![
                    format!("{LABEL_RUNNER}={name}"),
                    format!("{LABEL_ROLE}=build"),
                ],
            )]);
            for _ in 0..600 {
                let list = docker
                    .list_containers(Some(ListContainersOptions {
                        all: true,
                        filters: Some(filters.clone()),
                        ..Default::default()
                    }))
                    .await
                    .unwrap_or_default();
                if let Some(id) = list.into_iter().find_map(|c| c.id)
                    && let Ok(info) = docker
                        .inspect_container(&id, None::<InspectContainerOptions>)
                        .await
                {
                    *seen.lock().unwrap() = info.host_config;
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    };

    let outcome = run_job(
        exec.clone(),
        settings(&rc),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    let _ = watcher.await;
    let trace = mock.trace(100);
    let text = String::from_utf8_lossy(&trace).into_owned();
    if std::env::var_os("BIGIT_RUNNER_TEST_SHOW_TRACE").is_some() {
        eprintln!("{text}");
    }
    assert_eq!(outcome, Outcome::Success, "{text}");
    assert!(text.contains("hello from the repo"), "{text}");
    assert!(text.contains("secret is [MASKED]"), "{text}");
    assert!(!contains(&trace, b"hunter2-very-secret"));
    assert!(!contains(&trace, b"bgj_jobtoken100abcdef"));
    assert!(
        text.contains("Welcome to nginx"),
        "service reachable by alias: {text}"
    );
    assert!(text.contains("NoNewPrivs:\t1"), "{text}");
    // A non-root script has no effective capabilities.
    assert!(text.contains("CapEff:\t0000000000000000"), "{text}");
    assert!(text.contains("no-docker-socket"), "{text}");
    assert!(text.contains("pwd=/builds/team/api"), "{text}");
    assert!(text.contains("ids=1000:1000"), "{text}");
    assert!(text.contains("home=/builds/team/api.tmp/home"), "{text}");
    assert!(text.contains("home-writable"), "{text}");
    assert!(text.contains("build-dir-writable"), "{text}");
    assert!(text.contains("root-fs-not-writable"), "{text}");
    assert!(text.contains("builds-root-not-writable"), "{text}");
    assert!(text.contains("helper-tmp-protected"), "{text}");
    // File variables: readable by the job's user only.
    assert!(
        text.contains("filevar=600 1000:1000 dir=700 1000"),
        "{text}"
    );
    assert!(
        text.contains("readme=1000"),
        "sources belong to the job user: {text}"
    );
    assert!(!text.contains("WARNING: user ="), "{text}");
    assert!(text.contains("file-var-content"), "{text}");
    assert!(text.contains("after-script-ran"), "{text}");
    let upd = mock.final_update(100).unwrap();
    assert_eq!(upd["state"], "success");

    // Artifacts and cache reached the server.
    let uploads = mock.with(|s| s.uploads.clone());
    let archive = uploads
        .iter()
        .find(|u| u.job_id == 100)
        .expect("artifact upload");
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(archive.data.clone())).unwrap();
    let mut s = String::new();
    z.by_name("out/result.txt")
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    assert_eq!(s, "artifact-content\n");
    assert!(
        z.by_name("out/passwd-link").is_err(),
        "symlinks are not archived"
    );
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut buf = String::new();
        let _ = f.read_to_string(&mut buf);
        assert!(
            !buf.contains("root:x:0:0"),
            "{} leaks /etc/passwd",
            f.name().unwrap_or_default()
        );
    }
    assert!(mock.with(|s| s.cache.contains_key(&(7, "k1".to_owned()))));

    // Hardening as applied by the daemon.
    let hc = seen
        .lock()
        .unwrap()
        .clone()
        .expect("build container inspected");
    assert_eq!(hc.cap_drop, Some(vec!["ALL".to_owned()]));
    assert_eq!(hc.privileged, Some(false));
    assert!(
        hc.security_opt
            .unwrap_or_default()
            .iter()
            .any(|o| o.starts_with("no-new-privileges"))
    );
    let net = hc.network_mode.unwrap_or_default();
    assert!(net.starts_with(&format!("bigit-{name}-")), "{net}");
    assert_ne!(net, "host");
    for m in hc.mounts.unwrap_or_default() {
        assert!(!m.source.unwrap_or_default().contains("docker.sock"));
    }
    assert!(hc.binds.unwrap_or_default().is_empty());
    assert!(
        hc.cap_add.unwrap_or_default().is_empty(),
        "no capabilities for a non-root script"
    );
    if caps.pids {
        assert_eq!(hc.pids_limit, Some(4096));
    }
    if caps.memory {
        assert_eq!(hc.memory, Some(512 << 20));
    }
    if caps.cpu {
        assert_eq!(hc.nano_cpus, Some(1_000_000_000));
    }

    // A second job restores the cache and the first job's artifacts, and the
    // non-root script can read and change both.
    let zip = archive.data.clone();
    mock.with(|s| s.artifacts.insert(100, zip));
    let mut v = job_json(105, &mock.url(), &[]);
    v["steps"][0]["script"] = serde_json::json!([
        "echo \"cache=$(cat .cache/data) art=$(cat out/result.txt)\"",
        "echo more >> .cache/data && echo more >> out/result.txt && echo restored-writable",
        "echo \"owners=$(stat -c '%u' .cache/data) $(stat -c '%u' out/result.txt)\""
    ]);
    v["cache"] = serde_json::json!([{"key": "k1", "paths": [".cache/"], "policy": "pull", "when": "on_success"}]);
    v["dependencies"] =
        serde_json::json!([{"job_id": 100, "name": "build", "artifact_file": {"size": 1}}]);
    let job = register_job(&mock, &v);
    let outcome = run_job(exec, settings(&rc), job, 0, CancellationToken::new()).await;
    let text = String::from_utf8_lossy(&mock.trace(105)).into_owned();
    assert_eq!(outcome, Outcome::Success, "{text}");
    assert!(text.contains("cache=cached art=artifact-content"), "{text}");
    assert!(text.contains("restored-writable"), "{text}");
    assert!(text.contains("owners=1000 1000"), "{text}");

    assert_eq!(leftovers(&docker, &name).await, (0, 0, 0));
}

/// Collects log output of the current thread (where the test future runs).
#[derive(Clone, Default)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn image_user_opt_out_runs_as_image_user_with_a_warning() {
    let Some(docker) = docker_or_skip().await else {
        return;
    };
    let mock = start(&bind()).await;
    let name = runner_name();
    let mut rc = runner_config(&name, &mock);
    rc.docker.as_mut().unwrap().user = "image".into();
    let logs = LogBuf::default();
    let exec = {
        let w = logs.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || w.clone())
            .with_ansi(false)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        Arc::new(DockerExecutor::new(&rc).await.unwrap())
    };
    let startup = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(
        startup.contains("WARN") && startup.contains("user = \"image\""),
        "startup warning: {startup}"
    );
    let v = job_json(
        106,
        &mock.url(),
        &[
            "echo \"ids=$(id -u):$(id -g)\"",
            "grep CapEff /proc/self/status",
            "touch written && echo build-dir-writable",
            "echo \"filevar-dir=$(stat -c '%a' \"$CI_PROJECT_DIR.tmp/job\")\"",
        ],
    );
    let job = register_job(&mock, &v);
    let outcome = run_job(exec, settings(&rc), job, 0, CancellationToken::new()).await;
    let text = String::from_utf8_lossy(&mock.trace(106)).into_owned();
    assert_eq!(outcome, Outcome::Success, "{text}");
    assert!(
        text.contains("ids=0:0"),
        "alpine's own user is root: {text}"
    );
    assert!(text.contains("WARNING: user = \"image\""), "{text}");
    // Root keeps the default add-list: CHOWN, DAC_OVERRIDE, FOWNER, SETGID, SETUID.
    assert!(text.contains("CapEff:\t00000000000000cb"), "{text}");
    assert!(text.contains("build-dir-writable"), "{text}");
    assert!(text.contains("filevar-dir=1777"), "{text}");
    assert_eq!(leftovers(&docker, &name).await, (0, 0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failing_script_runs_after_script_and_cleans_up() {
    let Some(docker) = docker_or_skip().await else {
        return;
    };
    let mock = start(&bind()).await;
    let name = runner_name();
    let rc = runner_config(&name, &mock);
    let exec = Arc::new(DockerExecutor::new(&rc).await.unwrap());
    let mut v = job_json(101, &mock.url(), &["echo before", "exit 7", "echo never"]);
    v["artifacts"] =
        serde_json::json!([{"name": "logs", "paths": ["log.txt"], "when": "on_failure"}]);
    v["steps"][0]["script"] = serde_json::json!([
        "echo failing > log.txt",
        "echo before",
        "exit 7",
        "echo never-printed"
    ]);
    let job = register_job(&mock, &v);
    let outcome = run_job(exec, settings(&rc), job, 0, CancellationToken::new()).await;
    let text = String::from_utf8_lossy(&mock.trace(101)).into_owned();
    assert_eq!(outcome, Outcome::ScriptFailure(7), "{text}");
    assert!(text.contains("before"));
    assert!(!text.contains("never-printed"), "{text}");
    assert!(text.contains("after-script-ran"), "{text}");
    let upd = mock.final_update(101).unwrap();
    assert_eq!(upd["failure_reason"], "script_failure");
    assert_eq!(upd["exit_code"], 7);
    let uploads = mock.with(|s| s.uploads.clone());
    assert!(
        uploads
            .iter()
            .any(|u| u.job_id == 101 && u.file_name == "logs.zip"),
        "on_failure artifacts"
    );
    assert_eq!(leftovers(&docker, &name).await, (0, 0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn timeout_kills_the_job_and_cleans_up() {
    let Some(docker) = docker_or_skip().await else {
        return;
    };
    let mock = start(&bind()).await;
    let name = runner_name();
    let rc = runner_config(&name, &mock);
    let exec = Arc::new(DockerExecutor::new(&rc).await.unwrap());
    let mut v = job_json(102, &mock.url(), &["echo started", "sleep 300"]);
    v["timeout"] = 8.into();
    let job = register_job(&mock, &v);
    let started = std::time::Instant::now();
    let outcome = run_job(exec, settings(&rc), job, 0, CancellationToken::new()).await;
    assert_eq!(outcome, Outcome::Aborted(AbortReason::Timeout));
    assert!(started.elapsed() < Duration::from_secs(60));
    assert_eq!(
        mock.final_update(102).unwrap()["failure_reason"],
        "stuck_or_timeout_failure"
    );
    let text = String::from_utf8_lossy(&mock.trace(102)).into_owned();
    assert!(
        text.contains("after-script-ran"),
        "after_script runs after a timeout: {text}"
    );
    assert_eq!(leftovers(&docker, &name).await, (0, 0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn server_cancel_stops_the_container_and_cleans_up() {
    let Some(docker) = docker_or_skip().await else {
        return;
    };
    let mock = start(&bind()).await;
    let name = runner_name();
    let rc = runner_config(&name, &mock);
    let exec = Arc::new(DockerExecutor::new(&rc).await.unwrap());
    let v = job_json(103, &mock.url(), &["echo started", "sleep 300"]);
    let job = register_job(&mock, &v);
    let mock_state = mock.state.clone();
    // Cancel once the script is running.
    let canceler = tokio::spawn(async move {
        loop {
            let running = {
                let s = mock_state.lock().unwrap();
                s.traces.get(&103).is_some_and(|t| contains(t, b"started"))
            };
            if running {
                mock_state
                    .lock()
                    .unwrap()
                    .cancel_after_patches
                    .insert(103, 0);
                return std::time::Instant::now();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    let outcome = run_job(exec, settings(&rc), job, 0, CancellationToken::new()).await;
    let asked = canceler.await.unwrap();
    assert_eq!(outcome, Outcome::Aborted(AbortReason::Canceled));
    assert!(asked.elapsed() < Duration::from_secs(30));
    assert_eq!(mock.final_update(103).unwrap()["state"], "canceled");
    let text = String::from_utf8_lossy(&mock.trace(103)).into_owned();
    assert!(
        text.contains("after-script-ran"),
        "after_script runs after a cancel: {text}"
    );
    assert_eq!(leftovers(&docker, &name).await, (0, 0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disallowed_image_fails_without_leftovers() {
    let Some(docker) = docker_or_skip().await else {
        return;
    };
    let mock = start(&bind()).await;
    let name = runner_name();
    let rc = runner_config(&name, &mock);
    let exec = Arc::new(DockerExecutor::new(&rc).await.unwrap());
    let mut v = job_json(104, &mock.url(), &["true"]);
    v["image"]["name"] = "busybox:latest".into();
    let job = register_job(&mock, &v);
    let outcome = run_job(exec, settings(&rc), job, 0, CancellationToken::new()).await;
    assert_eq!(outcome, Outcome::ScriptFailure(1));
    assert!(String::from_utf8_lossy(&mock.trace(104)).contains("not allowed by this runner"));
    assert_eq!(leftovers(&docker, &name).await, (0, 0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn startup_gc_removes_labelled_leftovers_only() {
    use bollard::models::{ContainerCreateBody, NetworkCreateRequest, VolumeCreateRequest};
    use bollard::query_parameters::CreateContainerOptions;
    let Some(docker) = docker_or_skip().await else {
        return;
    };
    let mock = start("127.0.0.1:0").await;
    let name = runner_name();
    let labels = HashMap::from([(LABEL_RUNNER.to_owned(), name.clone())]);
    let cname = format!("bigit-{name}-leftover");
    docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(cname.clone()),
                ..Default::default()
            }),
            ContainerCreateBody {
                image: Some("alpine:3.21".into()),
                cmd: Some(vec!["true".into()]),
                labels: Some(labels.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    docker
        .create_network(NetworkCreateRequest {
            name: format!("bigit-{name}-net"),
            labels: Some(labels.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    docker
        .create_volume(VolumeCreateRequest {
            name: Some(format!("bigit-{name}-vol")),
            labels: Some(labels),
            ..Default::default()
        })
        .await
        .unwrap();
    // Something of another runner must survive.
    let other = runner_name();
    let other_labels = HashMap::from([(LABEL_RUNNER.to_owned(), other.clone())]);
    docker
        .create_volume(VolumeCreateRequest {
            name: Some(format!("bigit-{other}-vol")),
            labels: Some(other_labels),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(leftovers(&docker, &name).await, (1, 1, 1));
    let rc = runner_config(&name, &mock);
    let exec = DockerExecutor::new(&rc).await.unwrap();
    let swept = exec.gc().await;
    assert_eq!((swept.containers, swept.networks, swept.volumes), (1, 1, 1));
    assert_eq!(leftovers(&docker, &name).await, (0, 0, 0));
    assert_eq!(leftovers(&docker, &other).await, (0, 0, 1));
    // Clean up the other runner's volume too.
    let rc2 = runner_config(&other, &mock);
    DockerExecutor::new(&rc2).await.unwrap().gc().await;
    assert_eq!(leftovers(&docker, &other).await, (0, 0, 0));
}

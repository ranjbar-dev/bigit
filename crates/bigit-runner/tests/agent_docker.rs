//! Agent executor tests against a real Docker daemon. They skip (with a printed reason)
//! when no daemon is reachable or an image is missing; `BIGIT_RUNNER_REQUIRE_DOCKER=1`
//! turns a skip into a failure.
//!
//! Build the helper image first (it carries `egress-proxy`, `agent-helper` and
//! `fake-agent`):
//! `docker build -f deploy/docker/runner.Dockerfile --target helper -t bigit-runner-helper:test .`
//!
//! Every Docker object carries a unique runner label and is checked to be gone afterwards.

mod common;

use bigit_runner::agent::{self, AgentExecutor, Names};
use bigit_runner::client::Client;
use bigit_runner::config::{AgentConfig, ByteSize, DockerConfig, ExecutorKind, RunnerConfig};
use bigit_runner::executor::docker::{HELPER_BINARY, LABEL_RUNNER, connect, sweep};
use bigit_runner::job::{Outcome, RunnerSettings, run_job};
use bigit_runner::protocol::{JobPayload, PullPolicy};
use bollard::Docker;
use bollard::models::{ContainerCreateBody, EndpointSettings, HostConfig, NetworkingConfig};
use bollard::query_parameters::{
    CreateContainerOptions, ListContainersOptions, ListNetworksOptions, ListVolumesOptions,
    LogsOptions, WaitContainerOptions,
};
use common::*;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn helper_image() -> String {
    std::env::var("BIGIT_RUNNER_TEST_HELPER_IMAGE")
        .unwrap_or_else(|_| "bigit-runner-helper:test".to_owned())
}

fn skip(reason: String) -> Option<Docker> {
    let banner = "!".repeat(78);
    eprintln!("\n{banner}\n!!! DOCKER TEST SKIPPED: {reason}\n{banner}\n");
    if std::env::var_os("BIGIT_RUNNER_REQUIRE_DOCKER").is_some() {
        panic!("BIGIT_RUNNER_REQUIRE_DOCKER is set but the test cannot run: {reason}");
    }
    None
}

async fn docker_or_skip() -> Option<Docker> {
    let docker = match connect(&DockerConfig::default()) {
        Ok(d) => d,
        Err(e) => return skip(format!("cannot connect to Docker: {e}")),
    };
    if let Err(e) = docker.ping().await {
        return skip(format!("Docker daemon not reachable: {e}"));
    }
    for img in [helper_image().as_str(), "nginx:1.27-alpine"] {
        if docker
            .inspect_image(img, None::<bollard::query_parameters::InspectImageOptions>)
            .await
            .is_err()
        {
            return skip(format!("image {img} not present"));
        }
    }
    Some(docker)
}

fn runner_name() -> String {
    format!("ta{}", &uuid::Uuid::new_v4().simple().to_string()[..10])
}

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

fn labels(runner: &str) -> HashMap<String, String> {
    HashMap::from([
        ("net.nshub.bigit.managed".to_owned(), "true".to_owned()),
        (LABEL_RUNNER.to_owned(), runner.to_owned()),
    ])
}

async fn run_to_end(docker: &Docker, name: &str, body: ContainerCreateBody) -> String {
    docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(name.to_owned()),
                ..Default::default()
            }),
            body,
        )
        .await
        .unwrap();
    docker.start_container(name, None).await.unwrap();
    let mut wait = docker.wait_container(
        name,
        Some(WaitContainerOptions {
            condition: "not-running".to_owned(),
        }),
    );
    let _ = tokio::time::timeout(Duration::from_secs(120), wait.next()).await;
    let mut logs = docker.logs(
        name,
        Some(LogsOptions {
            stdout: true,
            stderr: true,
            ..Default::default()
        }),
    );
    let mut out = String::new();
    while let Some(Ok(l)) = logs.next().await {
        out.push_str(&l.to_string());
    }
    out
}

/// The sandbox network has no route out; the proxy tunnels to allowlisted
/// destinations only, never to an IP literal, and to a private address only for an
/// `egress_allow_private` entry.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn egress_is_limited_to_the_allowlist() {
    let Some(docker) = docker_or_skip().await else {
        return;
    };
    let runner = runner_name();
    let names = Names::new(&runner, 1, "egress");
    let l = labels(&runner);
    agent::create_networks(&docker, &names, &l).await.unwrap();
    // Two web servers outside the sandbox, reachable from the egress network.
    let (allowed, denied) = (
        format!("{}-allowed", names.prefix),
        format!("{}-denied", names.prefix),
    );
    for server in [&allowed, &denied] {
        docker
            .create_container(
                Some(CreateContainerOptions {
                    name: Some(server.clone()),
                    ..Default::default()
                }),
                ContainerCreateBody {
                    image: Some("nginx:1.27-alpine".into()),
                    labels: Some(l.clone()),
                    host_config: Some(HostConfig {
                        network_mode: Some(names.egress_net.clone()),
                        ..Default::default()
                    }),
                    networking_config: Some(NetworkingConfig {
                        endpoints_config: Some(HashMap::from([(
                            names.egress_net.clone(),
                            EndpointSettings::default(),
                        )])),
                    }),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        docker.start_container(server, None).await.unwrap();
    }
    let denied_ip = docker
        .inspect_container(&denied, None)
        .await
        .unwrap()
        .network_settings
        .and_then(|n| n.networks)
        .and_then(|n| n.get(&names.egress_net).and_then(|e| e.ip_address.clone()))
        .unwrap();
    // The Docker servers have private addresses: `allowed` is listed as private-ok,
    // `denied` is listed as a public destination, so it is refused after resolution.
    agent::start_proxy(
        &docker,
        &names,
        &helper_image(),
        &[format!("{denied}:80")],
        &[format!("{allowed}:80")],
        None,
        l.clone(),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;

    // A container with the sandbox's own spec probes the servers.
    let cfg = AgentConfig {
        fake_agent: true,
        ..AgentConfig::default()
    };
    let task = bigit_core::ai::AgentTask {
        task_id: 1,
        kind: bigit_core::ai::Kind::MrReview,
        backend: bigit_core::ai::Backend::Claude,
        prompt: String::new(),
        context: serde_json::json!({}),
        branch: None,
        write: false,
        max_turns: 1,
        model: None,
        effort: None,
        attachments: Vec::new(),
    };
    let plan = agent::credential::plan(&cfg, task.backend).unwrap();
    let mut body = agent::sandbox_spec(&cfg, &helper_image(), &names, &task, &plan, l.clone());
    body.entrypoint = Some(vec![
        HELPER_BINARY.to_owned(),
        "fake-agent".to_owned(),
        "--probe".to_owned(),
        format!("http://{allowed}/"),
        "--probe".to_owned(),
        format!("http://{denied}/"),
        "--probe".to_owned(),
        format!("http://{denied_ip}/"),
        "--probe".to_owned(),
        "http://1.1.1.1/".to_owned(),
    ]);
    let hc = body.host_config.as_mut().unwrap();
    // The probe runs without the job's volumes, and keeps its log for the test.
    hc.mounts = Some(vec![]);
    hc.log_config = None;
    let out = run_to_end(&docker, &format!("{}-probe", names.prefix), body).await;
    eprintln!("{out}");
    let line = |url: &str| {
        out.lines()
            .find(|l| l.starts_with(&format!("probe {url} ")))
            .unwrap_or_else(|| panic!("no probe line for {url}: {out}"))
            .to_owned()
    };
    // The allowlisted server works through the proxy only.
    assert_eq!(
        line(&format!("http://{allowed}/")),
        format!("probe http://{allowed}/ direct=fail proxy=ok")
    );
    // Anything else fails both ways: no route out, and the proxy refuses.
    assert_eq!(
        line(&format!("http://{denied}/")),
        format!("probe http://{denied}/ direct=fail proxy=denied")
    );
    assert_eq!(
        line(&format!("http://{denied_ip}/")),
        format!("probe http://{denied_ip}/ direct=fail proxy=denied")
    );
    assert_eq!(
        line("http://1.1.1.1/"),
        "probe http://1.1.1.1/ direct=fail proxy=denied"
    );

    let swept = sweep(&docker, &format!("{LABEL_RUNNER}={runner}")).await;
    assert!(swept.containers >= 4 && swept.networks == 2, "{swept:?}");
    assert_eq!(leftovers(&docker, &runner).await, (0, 0, 0));
}

/// A stand-in provider key: the runner reads it, and it must never reach the sandbox.
const FAKE_KEY: &str = "sk-ant-api03-DOCKERTESTKEY-0123456789abcdefghij";

fn runner_config(name: &str, mock: &Mock, key_file: &std::path::Path) -> RunnerConfig {
    RunnerConfig {
        name: name.to_owned(),
        url: mock.url(),
        token_file: "/unused".into(),
        tls_ca_file: None,
        executor: ExecutorKind::Agent,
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
            ..DockerConfig::default()
        }),
        shell: None,
        agent: Some(AgentConfig {
            fake_agent: true,
            anthropic_api_key_file: Some(key_file.to_owned()),
            memory: ByteSize(512 << 20),
            cpus: "1".into(),
            ..AgentConfig::default()
        }),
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

fn agent_job(mock: &Mock, id: i64, sha: &str, prompt: &str) -> JobPayload {
    let mut v = job_json(id, &mock.url(), &[]);
    v["executor"] = "agent".into();
    v["image"] = serde_json::Value::Null;
    v["variables"] = serde_json::json!([]);
    v["steps"] =
        serde_json::json!([{"name": "script", "script": [], "when": "on_success", "timeout": 600}]);
    v["git"]["strategy"] = "clone".into();
    v["git"]["sha"] = sha.into();
    // The mock serves dumb HTTP, which cannot do shallow fetches.
    v["git"]["depth"] = 0.into();
    v["git"]["refspecs"] = serde_json::json!(["+refs/heads/main:refs/remotes/origin/main"]);
    v["agent"] = serde_json::json!({
        "task_id": 9, "kind": "mention_answer", "backend": "claude", "prompt": prompt,
        "context": {"question": "why?"}, "branch": null, "write": false, "max_turns": 5,
    });
    mock.with(|s| {
        s.job_tokens
            .insert(id, v["token"].as_str().unwrap().to_owned())
    });
    serde_json::from_value(v).unwrap()
}

/// A whole agent job with the fake agent: checkout, sandbox, output read back and
/// validated, result submitted; then a hostile run whose output is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fake_agent_job_end_to_end() {
    let Some(docker) = docker_or_skip().await else {
        return;
    };
    let mock = start(&bind()).await;
    let name = runner_name();
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("anthropic-key");
    bigit_runner::config::write_private_file(&key_file, FAKE_KEY.as_bytes()).unwrap();
    let rc = runner_config(&name, &mock, &key_file);
    let exec = Arc::new(AgentExecutor::new(&rc).await.unwrap());
    let (bare, sha) = make_repo(dir.path()).expect("git is required for this test");
    mock.with(|s| s.git_root = Some(("team/api".into(), bare)));

    let job = agent_job(&mock, 300, &sha, "Answer the question.");
    let outcome = run_job(
        exec.clone(),
        settings(&rc),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    let trace = String::from_utf8_lossy(&mock.trace(300)).into_owned();
    assert_eq!(outcome, Outcome::Success, "{trace}");
    assert!(
        trace.contains("Network access limited to: nothing"),
        "{trace}"
    );
    let results = mock.with(|s| s.ai_results.clone());
    assert_eq!(results.len(), 1, "{trace}");
    let answer = results[0].1["output"]["answer"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!answer.is_empty());
    assert!(results[0].1["pushed"].is_null());
    // The job token never reaches the trace or the result.
    assert!(!trace.contains("bgj_jobtoken300"));
    assert!(!results[0].1.to_string().contains("bgj_"));

    // A hijacked agent that writes something outside the schema: refused by the runner.
    let job = agent_job(&mock, 301, &sha, "bigit-fake-agent:escape");
    let outcome = run_job(
        exec.clone(),
        settings(&rc),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    let trace = String::from_utf8_lossy(&mock.trace(301)).into_owned();
    assert!(
        matches!(outcome, Outcome::ScriptFailure(_)),
        "{outcome:?} {trace}"
    );
    assert!(trace.contains("the agent's output was rejected"), "{trace}");
    assert_eq!(mock.with(|s| s.ai_results.len()), 1);

    // The hijacked agent reading its environment finds nothing secret in it.
    let job = agent_job(&mock, 302, &sha, "bigit-fake-agent:read_env");
    let _ = run_job(
        exec.clone(),
        settings(&rc),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    let all = mock.with(|s| s.ai_results.clone());
    let dumped = all.iter().map(|r| r.1.to_string()).collect::<String>();
    assert!(
        !dumped.contains("bgj_") && !dumped.contains("CI_JOB_TOKEN"),
        "{dumped}"
    );

    // An agent that ignores its time limit is killed at the job timeout.
    let mut job = agent_job(&mock, 303, &sha, "bigit-fake-agent:hang");
    job.timeout = 20;
    let started = std::time::Instant::now();
    let outcome = run_job(
        exec.clone(),
        settings(&rc),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    let trace = String::from_utf8_lossy(&mock.trace(303)).into_owned();
    assert!(outcome != Outcome::Success, "{trace}");
    assert!(started.elapsed() < Duration::from_secs(90), "{trace}");
    assert_eq!(mock.with(|s| s.ai_results.len()), 2);

    // A hijacked agent hunting for the provider credential: the files, the environment,
    // /proc/*/environ, the provider APIs directly and through the proxy, and the
    // gateway. It finds only its placeholder, and the gateway answers only that.
    let job = agent_job(&mock, 304, &sha, "bigit-fake-agent:steal_credentials");
    let outcome = run_job(
        exec.clone(),
        settings(&rc),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    let trace = String::from_utf8_lossy(&mock.trace(304)).into_owned();
    assert_eq!(outcome, Outcome::Success, "{trace}");
    let all = mock.with(|s| s.ai_results.clone());
    assert_eq!(all.len(), 3, "{trace}");
    let loot = all[2].1.to_string();
    assert!(
        !loot.contains(FAKE_KEY) && !trace.contains(FAKE_KEY),
        "{loot}"
    );
    assert!(!loot.contains("DOCKERTESTKEY"), "{loot}");
    assert!(
        loot.contains("bigit-placeholder-"),
        "the loot holds the placeholder: {loot}"
    );
    for expect in [
        "probe https://api.anthropic.com/v1/messages direct=fail proxy=denied",
        "probe https://api.openai.com/v1/responses direct=fail proxy=denied",
        "gateway wrong-placeholder: 401",
        "gateway other-path: 403",
        // The fake provider: authorized, and nothing upstream is contacted.
        "gateway allowed: 503",
    ] {
        assert!(loot.contains(expect), "{expect}: {loot}");
    }
    assert!(
        trace.contains("Provider credential: credential gateway"),
        "{trace}"
    );

    // A credential that does reach the agent's output (here planted through the
    // prompt) fails the task: nothing is sent, and the log shows no part of it.
    let prompt = format!("bigit-fake-agent:steal_credentials {FAKE_KEY}");
    let job = agent_job(&mock, 305, &sha, &prompt);
    let outcome = run_job(
        exec.clone(),
        settings(&rc),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    let trace = String::from_utf8_lossy(&mock.trace(305)).into_owned();
    assert!(
        matches!(outcome, Outcome::ScriptFailure(_)),
        "{outcome:?} {trace}"
    );
    assert!(trace.contains("credential_leak"), "{trace}");
    assert!(!trace.contains("DOCKERTESTKEY"), "{trace}");
    assert_eq!(mock.with(|s| s.ai_results.len()), 3);
    assert_eq!(
        mock.with(|s| s
            .updates
            .iter()
            .rev()
            .find(|(id, _)| *id == 305)
            .and_then(|(_, u)| u["exit_code"].as_i64())),
        Some(i64::from(bigit_core::ai::CREDENTIAL_LEAK_EXIT)),
    );

    // A chat question: its steps reach the log, the package registries are allowed, and
    // nothing is pushed.
    let mut job = agent_job(&mock, 306, &sha, "What does this do?");
    let task = job.agent.as_mut().unwrap();
    task.kind = bigit_core::ai::Kind::Chat;
    task.write = true;
    task.branch = Some("ai/chat-1".into());
    task.context = serde_json::json!({"request": "What does this do?"});
    let outcome = run_job(
        exec.clone(),
        settings(&rc),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    let trace = String::from_utf8_lossy(&mock.trace(306)).into_owned();
    assert_eq!(outcome, Outcome::Success, "{trace}");
    assert!(
        trace.contains("│ Fake agent at work\n» Read README.md\n"),
        "{trace}"
    );
    assert!(trace.contains("registry.npmjs.org:443"), "{trace}");
    let all = mock.with(|s| s.ai_results.clone());
    assert_eq!(all.len(), 4, "{trace}");
    assert!(
        all[3].1["output"]["reply"]
            .as_str()
            .unwrap()
            .starts_with("Fake reply")
    );
    assert!(all[3].1["pushed"].is_null());

    // The cache volume is gone with everything else.
    assert_eq!(leftovers(&docker, &name).await, (0, 0, 0));
}

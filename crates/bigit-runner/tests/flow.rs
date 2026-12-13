//! End-to-end protocol flow against an in-process mock server, with a fake
//! executor so it runs anywhere under `cargo test`.

mod common;

use bigit_runner::client::Client;
use bigit_runner::executor::{Executor, JobEnv, PhaseError, StepResult};
use bigit_runner::job::{JobCtx, Outcome, RunnerSettings, run_job};
use bigit_runner::protocol::Step;
use bigit_runner::runner::{Pool, Shutdown, Tuning, poll_loop};
use bigit_runner::secret::Secret;
use common::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Writes canned output for each step; can block until aborted.
#[derive(Default)]
struct Fake {
    /// Exit code of the `script` step; `None` blocks until abort.
    script_exit: Option<i32>,
    /// Output chunks of the `script` step.
    chunks: Vec<Vec<u8>>,
    cleanups: Arc<AtomicUsize>,
    after_script_runs: Arc<AtomicUsize>,
}

struct FakeEnv {
    script_exit: Option<i32>,
    chunks: Vec<Vec<u8>>,
    cleanups: Arc<AtomicUsize>,
    after_script_runs: Arc<AtomicUsize>,
}

impl Executor for Fake {
    type Env = FakeEnv;
    fn kind(&self) -> &'static str {
        "fake"
    }
    async fn create(&self, _ctx: &JobCtx) -> Result<FakeEnv, PhaseError> {
        Ok(FakeEnv {
            script_exit: self.script_exit,
            chunks: self.chunks.clone(),
            cleanups: self.cleanups.clone(),
            after_script_runs: self.after_script_runs.clone(),
        })
    }
}

impl JobEnv for FakeEnv {
    async fn prepare(&mut self, _ctx: &JobCtx) -> Result<(), PhaseError> {
        Ok(())
    }
    async fn run_step(&mut self, ctx: &JobCtx, step: &Step, limit: Duration) -> StepResult {
        if step.name == "after_script" {
            self.after_script_runs.fetch_add(1, Ordering::SeqCst);
            ctx.trace.write(b"after_script output\n");
            return StepResult::Exit(0);
        }
        for c in &self.chunks {
            ctx.trace.write(c);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        match self.script_exit {
            Some(code) => StepResult::Exit(code),
            None => tokio::select! {
                _ = ctx.abort.aborted() => StepResult::Aborted,
                _ = tokio::time::sleep(limit) => StepResult::TimedOut,
            },
        }
    }
    async fn finish(&mut self, _ctx: &JobCtx, _succeeded: bool) -> Result<(), PhaseError> {
        Ok(())
    }
    async fn cleanup(self, _ctx: &JobCtx) {
        self.cleanups.fetch_add(1, Ordering::SeqCst);
    }
}

fn tuning() -> Tuning {
    Tuning {
        trace_interval: Duration::from_millis(100),
        keepalive_interval: Duration::from_millis(300),
        final_update_budget: Duration::from_secs(10),
        idle_delay: Duration::from_millis(50),
        max_backoff: Duration::from_secs(1),
    }
}

fn settings(mock: &Mock) -> Arc<RunnerSettings> {
    let t = tuning();
    Arc::new(RunnerSettings {
        name: "test".into(),
        client: Client::new(&mock.url(), None).unwrap(),
        server_url: mock.url(),
        ca_pem: None,
        builds_dir: "/builds".into(),
        trace_limit: 16 << 20,
        max_artifact_size: 1 << 30,
        max_extract_size: 1 << 30,
        max_job_timeout: None,
        keepalive_interval: t.keepalive_interval,
        trace_interval: t.trace_interval,
        final_update_budget: t.final_update_budget,
    })
}

fn payload(mock: &Mock, id: i64) -> bigit_runner::protocol::JobPayload {
    let v = job_json(id, &mock.url(), &["true"]);
    mock.with(|s| {
        s.job_tokens
            .insert(id, v["token"].as_str().unwrap().to_owned())
    });
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn successful_job_streams_a_masked_trace_and_reports_success() {
    let mock = start("127.0.0.1:0").await;
    let secret = b"hunter2-very-secret";
    let token = b"bgj_jobtoken1abcdef";
    // The secret and the job token are split across chunk boundaries.
    let mut chunks = vec![b"line one\nsecret=".to_vec()];
    chunks.push(secret[..5].to_vec());
    chunks.push(secret[5..].to_vec());
    chunks.push(b" token=bgj_jobt".to_vec());
    chunks.push(token[8..].to_vec());
    chunks.push(b" done\n".to_vec());
    let fake = Fake {
        script_exit: Some(0),
        chunks,
        ..Default::default()
    };
    let cleanups = fake.cleanups.clone();
    // The first trace patch is answered with 416: the runner must resend.
    mock.with(|s| s.fail_trace_with_416.insert(1, 1));
    let outcome = run_job(
        Arc::new(fake),
        settings(&mock),
        payload(&mock, 1),
        0,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(outcome, Outcome::Success);
    let trace = mock.trace(1);
    let text = String::from_utf8_lossy(&trace);
    assert!(!contains(&trace, secret), "{text}");
    assert!(!contains(&trace, token), "{text}");
    assert!(
        text.contains("secret=[MASKED] token=[MASKED] done"),
        "{text}"
    );
    assert!(text.contains("section_start:"), "{text}");
    assert!(text.contains(":step_script\r"), "{text}");
    assert!(text.contains("after_script output"));
    assert!(text.contains("Job succeeded"));
    let upd = mock.final_update(1).unwrap();
    assert_eq!(upd["state"], "success");
    assert_eq!(upd["exit_code"], 0);
    assert_eq!(
        upd["checksum"],
        format!("crc32:{:08x}", crc32fast::hash(&trace))
    );
    assert_eq!(cleanups.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn script_failure_reports_exit_code_and_runs_after_script() {
    let mock = start("127.0.0.1:0").await;
    let fake = Fake {
        script_exit: Some(3),
        chunks: vec![b"boom\n".to_vec()],
        ..Default::default()
    };
    let after = fake.after_script_runs.clone();
    let outcome = run_job(
        Arc::new(fake),
        settings(&mock),
        payload(&mock, 2),
        0,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(outcome, Outcome::ScriptFailure(3));
    let upd = mock.final_update(2).unwrap();
    assert_eq!(upd["state"], "failed");
    assert_eq!(upd["failure_reason"], "script_failure");
    assert_eq!(upd["exit_code"], 3);
    assert_eq!(
        after.load(Ordering::SeqCst),
        1,
        "after_script runs on failure"
    );
    assert!(String::from_utf8_lossy(&mock.trace(2)).contains("Job failed: exit code 3"));
}

#[tokio::test]
async fn server_cancellation_stops_the_job_within_seconds() {
    let mock = start("127.0.0.1:0").await;
    mock.with(|s| s.cancel_after_patches.insert(3, 1));
    let fake = Fake {
        script_exit: None,
        chunks: vec![b"working...\n".to_vec()],
        ..Default::default()
    };
    let cleanups = fake.cleanups.clone();
    let after = fake.after_script_runs.clone();
    let started = std::time::Instant::now();
    let outcome = run_job(
        Arc::new(fake),
        settings(&mock),
        payload(&mock, 3),
        0,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(
        outcome,
        Outcome::Aborted(bigit_runner::job::AbortReason::Canceled)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    let upd = mock.final_update(3).unwrap();
    assert_eq!(upd["state"], "canceled");
    assert_eq!(
        after.load(Ordering::SeqCst),
        1,
        "after_script runs on cancel"
    );
    assert!(String::from_utf8_lossy(&mock.trace(3)).contains("after_script output"));
    assert_eq!(cleanups.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn job_timeout_is_enforced() {
    let mock = start("127.0.0.1:0").await;
    let mut job = payload(&mock, 4);
    job.timeout = 1;
    let fake = Fake {
        script_exit: None,
        ..Default::default()
    };
    let after = fake.after_script_runs.clone();
    let outcome = run_job(
        Arc::new(fake),
        settings(&mock),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(
        outcome,
        Outcome::Aborted(bigit_runner::job::AbortReason::Timeout)
    );
    assert_eq!(
        after.load(Ordering::SeqCst),
        1,
        "after_script runs after a timeout"
    );
    let upd = mock.final_update(4).unwrap();
    assert_eq!(upd["state"], "failed");
    assert_eq!(upd["failure_reason"], "stuck_or_timeout_failure");
    assert!(
        String::from_utf8_lossy(&mock.trace(4)).contains("execution took longer than 1 seconds")
    );
}

#[tokio::test]
async fn keepalive_sends_running_state() {
    let mock = start("127.0.0.1:0").await;
    let mut job = payload(&mock, 5);
    job.timeout = 1;
    let fake = Fake {
        script_exit: None,
        ..Default::default()
    };
    run_job(
        Arc::new(fake),
        settings(&mock),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    let running = mock.with(|s| {
        s.updates
            .iter()
            .filter(|(j, u)| *j == 5 && u["state"] == "running")
            .count()
    });
    assert!(running >= 2, "keep-alive updates: {running}");
}

#[tokio::test]
async fn poll_loop_runs_jobs_and_shuts_down_gracefully() {
    let mock = start("127.0.0.1:0").await;
    mock.with(|s| s.jobs.push_back(job_json(10, &mock.url(), &["true"])));
    let shutdown = Shutdown::default();
    let pool = Pool::new(2, shutdown.clone(), tuning());
    let fake = Arc::new(Fake {
        script_exit: Some(0),
        chunks: vec![b"hi\n".to_vec()],
        ..Default::default()
    });
    let poller = tokio::spawn(poll_loop(
        fake,
        settings(&mock),
        Secret::new("bgr_testrunnertoken"),
        vec!["docker".into()],
        pool.clone(),
    ));
    // Wait until the job is done, then stop.
    for _ in 0..100 {
        if mock.final_update(10).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    shutdown.graceful.cancel();
    tokio::time::timeout(Duration::from_secs(5), poller)
        .await
        .expect("poller stops")
        .unwrap();
    pool.jobs.close();
    pool.jobs.wait().await;
    assert_eq!(mock.final_update(10).unwrap()["state"], "success");
    let reqs = mock.with(|s| s.job_requests.clone());
    assert!(reqs.len() >= 2);
    assert_eq!(reqs[0]["capacity"], 2);
    assert_eq!(reqs[0]["executors"][0], "docker");
    // The cursor from the first answer is echoed afterwards.
    assert_eq!(reqs[1]["last_update"], "cursor-1");
    assert_eq!(pool.metrics.jobs_success.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn forced_shutdown_aborts_running_jobs_as_system_failure() {
    let mock = start("127.0.0.1:0").await;
    mock.with(|s| s.jobs.push_back(job_json(11, &mock.url(), &["sleep 999"])));
    let shutdown = Shutdown::default();
    let pool = Pool::new(1, shutdown.clone(), tuning());
    let fake = Arc::new(Fake {
        script_exit: None,
        ..Default::default()
    });
    let cleanups = fake.cleanups.clone();
    let after = fake.after_script_runs.clone();
    let poller = tokio::spawn(poll_loop(
        fake,
        settings(&mock),
        Secret::new("bgr_testrunnertoken"),
        vec!["docker".into()],
        pool.clone(),
    ));
    for _ in 0..100 {
        if pool.metrics.jobs_running.load(Ordering::Relaxed) == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(pool.metrics.jobs_running.load(Ordering::Relaxed), 1);
    // Graceful: the job keeps running, no new requests.
    shutdown.graceful.cancel();
    poller.await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(mock.final_update(11).is_none(), "job still running");
    // Forced: the job is aborted, cleaned up and reported.
    shutdown.force.cancel();
    pool.jobs.close();
    tokio::time::timeout(Duration::from_secs(10), pool.jobs.wait())
        .await
        .unwrap();
    let upd = mock.final_update(11).unwrap();
    assert_eq!(upd["state"], "failed");
    assert_eq!(upd["failure_reason"], "runner_system_failure");
    assert_eq!(cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(
        after.load(Ordering::SeqCst),
        0,
        "no after_script on a forced stop"
    );
}

#[tokio::test]
async fn revoked_job_token_stops_the_job() {
    let mock = start("127.0.0.1:0").await;
    let job = payload(&mock, 12);
    // The server forgets the token: trace and keep-alive get 403.
    mock.with(|s| s.job_tokens.insert(12, "bgj_other".into()));
    let fake = Fake {
        script_exit: None,
        chunks: vec![b"x\n".to_vec()],
        ..Default::default()
    };
    let started = std::time::Instant::now();
    let outcome = run_job(
        Arc::new(fake),
        settings(&mock),
        job,
        0,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(
        outcome,
        Outcome::Aborted(bigit_runner::job::AbortReason::JobGone)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn register_verify_unregister_round_trip() {
    use bigit_runner::protocol::RegisterRequest;
    let mock = start("127.0.0.1:0").await;
    let client = Client::new(&mock.url(), None).unwrap();
    let resp = client
        .register(&RegisterRequest {
            registration_token: Secret::new("bgrt_testregistration"),
            description: "build-01".into(),
            tags: vec!["docker".into()],
            run_untagged: false,
            executors: vec!["docker".into()],
            max_concurrent: 4,
            version: "0.1.0".into(),
            platform: "linux".into(),
            architecture: "amd64".into(),
        })
        .await
        .unwrap();
    assert_eq!(resp.id, 12);
    assert_eq!(resp.token.expose(), "bgr_testrunnertoken");
    client.verify(&resp.token).await.unwrap();
    assert!(client.verify(&Secret::new("bgr_wrong")).await.is_err());
    client.unregister(&resp.token).await.unwrap();
    mock.with(|s| {
        assert_eq!(s.registered.len(), 1);
        assert_eq!(s.verified, 1);
        assert_eq!(s.unregistered, 1);
    });
    let bad = client
        .register(&RegisterRequest {
            registration_token: Secret::new("bgrt_wrong"),
            description: "x".into(),
            tags: vec![],
            run_untagged: true,
            executors: vec!["shell".into()],
            max_concurrent: 1,
            version: "0.1.0".into(),
            platform: "linux".into(),
            architecture: "amd64".into(),
        })
        .await;
    assert_eq!(bad.unwrap_err().status().map(|s| s.as_u16()), Some(403));
}

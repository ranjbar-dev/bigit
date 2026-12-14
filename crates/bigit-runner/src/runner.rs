//! The `run` daemon: job polling, concurrency, graceful shutdown.

use crate::client::{Client, JobResponse};
use crate::config::{Config, ExecutorKind, RunnerConfig};
use crate::executor::Executor;
use crate::executor::docker::DockerExecutor;
use crate::job::{RunnerSettings, run_job};
use crate::metrics::Metrics;
use crate::protocol::JobRequest;
use crate::secret::Secret;
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Shutdown signals: `graceful` stops taking new jobs; `force` aborts running
/// jobs (reported as `runner_system_failure`) after their cleanup.
#[derive(Clone, Default)]
pub struct Shutdown {
    pub graceful: CancellationToken,
    pub force: CancellationToken,
}

/// Timing knobs; the defaults follow CI_SPEC.md §5.
#[derive(Debug, Clone)]
pub struct Tuning {
    pub trace_interval: Duration,
    pub keepalive_interval: Duration,
    pub final_update_budget: Duration,
    /// Minimum time between two job requests when the server answers 204 at once.
    pub idle_delay: Duration,
    pub max_backoff: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            trace_interval: Duration::from_secs(3),
            keepalive_interval: Duration::from_secs(30),
            final_update_budget: Duration::from_secs(300),
            idle_delay: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
        }
    }
}

/// Random value in `0..n` (job ids and jitter do not need a CSPRNG API).
fn random_below(n: u64) -> u64 {
    if n == 0 {
        0
    } else {
        (uuid::Uuid::new_v4().as_u128() as u64) % n
    }
}

/// `d` ± 25 %.
pub fn jitter(d: Duration) -> Duration {
    let ms = d.as_millis() as u64;
    let spread = ms / 2;
    Duration::from_millis(ms - ms / 4 + random_below(spread + 1))
}

/// Exponential backoff with jitter for failed requests.
pub struct Backoff {
    next: Duration,
    max: Duration,
}

impl Backoff {
    pub fn new(max: Duration) -> Backoff {
        Backoff {
            next: Duration::from_secs(1),
            max,
        }
    }
    pub fn reset(&mut self) {
        self.next = Duration::from_secs(1);
    }
    pub fn next_delay(&mut self) -> Duration {
        let d = jitter(self.next.min(self.max));
        self.next = (self.next * 2).min(self.max);
        d
    }
}

/// Free concurrency slots, handed to jobs as their `concurrent id`.
pub struct Slots(Mutex<BTreeSet<usize>>);

impl Slots {
    pub fn new(n: usize) -> Slots {
        Slots(Mutex::new((0..n).collect()))
    }
    pub fn take(&self) -> usize {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        s.pop_first().unwrap_or(0)
    }
    pub fn put(&self, slot: usize) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(slot);
    }
}

/// State shared by all poll loops.
pub struct Pool {
    pub sem: Arc<Semaphore>,
    pub slots: Arc<Slots>,
    pub jobs: TaskTracker,
    pub metrics: Arc<Metrics>,
    pub shutdown: Shutdown,
    pub tuning: Tuning,
}

impl Pool {
    pub fn new(concurrent: usize, shutdown: Shutdown, tuning: Tuning) -> Arc<Pool> {
        Arc::new(Pool {
            sem: Arc::new(Semaphore::new(concurrent)),
            slots: Arc::new(Slots::new(concurrent)),
            jobs: TaskTracker::new(),
            metrics: Arc::new(Metrics::default()),
            shutdown,
            tuning,
        })
    }
}

pub fn settings(
    r: &RunnerConfig,
    client: Client,
    ca_pem: Option<String>,
    tuning: &Tuning,
) -> RunnerSettings {
    RunnerSettings {
        name: r.name.clone(),
        client,
        server_url: r.url.clone(),
        ca_pem,
        builds_dir: r.builds_dir(),
        trace_limit: r.trace_limit.0,
        max_artifact_size: r.max_artifact_size.0,
        max_extract_size: r.max_extract_size.0,
        max_job_timeout: r.max_job_timeout,
        keepalive_interval: tuning.keepalive_interval,
        trace_interval: tuning.trace_interval,
        final_update_budget: tuning.final_update_budget,
    }
}

async fn sleep_or(d: Duration, stop: &CancellationToken) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(d) => true,
        _ = stop.cancelled() => false,
    }
}

/// Requests jobs for one runner until a graceful shutdown starts.
pub async fn poll_loop<E: Executor>(
    exec: Arc<E>,
    settings: Arc<RunnerSettings>,
    token: Secret,
    executors: Vec<String>,
    pool: Arc<Pool>,
) {
    let stop = pool.shutdown.graceful.clone();
    let force = pool.shutdown.force.clone();
    let mut last_update: Option<String> = None;
    let mut backoff = Backoff::new(pool.tuning.max_backoff);
    loop {
        if stop.is_cancelled() {
            break;
        }
        let permit = tokio::select! {
            p = pool.sem.clone().acquire_owned() => match p {
                Ok(p) => p,
                Err(_) => break,
            },
            _ = stop.cancelled() => break,
        };
        let capacity = pool.sem.available_permits() as u32 + 1;
        let req = JobRequest {
            token: token.clone(),
            last_update: last_update.clone(),
            executors: executors.clone(),
            capacity,
        };
        let started = tokio::time::Instant::now();
        // An in-flight request is allowed to finish on a graceful shutdown, so
        // a job the server already assigned is not lost.
        let res = tokio::select! {
            r = settings.client.request_job(&req) => r,
            _ = force.cancelled() => break,
        };
        match res {
            Ok(JobResponse::Job {
                job,
                last_update: lu,
            }) => {
                backoff.reset();
                if lu.is_some() {
                    last_update = lu;
                }
                let slot = pool.slots.take();
                let (exec, settings, pool2) = (exec.clone(), settings.clone(), pool.clone());
                tracing::info!(runner = %settings.name, job_id = job.id, "received job");
                pool.metrics.jobs_running.fetch_add(1, Ordering::Relaxed);
                pool.jobs.spawn(async move {
                    let _permit = permit;
                    let force = pool2.shutdown.force.clone();
                    let outcome = run_job(exec, settings, *job, slot, force).await;
                    pool2.slots.put(slot);
                    pool2.metrics.jobs_running.fetch_sub(1, Ordering::Relaxed);
                    pool2.metrics.record(outcome.label());
                });
            }
            Ok(JobResponse::NoJob { last_update: lu }) => {
                drop(permit);
                backoff.reset();
                if lu.is_some() {
                    last_update = lu;
                }
                // The server long-polls; if it answered at once, do not spin.
                if started.elapsed() < pool.tuning.idle_delay
                    && !sleep_or(jitter(pool.tuning.idle_delay), &stop).await
                {
                    break;
                }
            }
            Err(e) => {
                drop(permit);
                pool.metrics.request_errors.fetch_add(1, Ordering::Relaxed);
                let delay = backoff.next_delay();
                match e.status().map(|s| s.as_u16()) {
                    Some(401 | 403) => tracing::error!(
                        runner = %settings.name,
                        "the server rejected the runner token; re-register this runner"
                    ),
                    _ => {
                        tracing::warn!(runner = %settings.name, error = %e, retry_in_ms = delay.as_millis() as u64, "job request failed")
                    }
                }
                if !sleep_or(delay, &stop).await {
                    break;
                }
            }
        }
    }
    tracing::info!(runner = %settings.name, "stopped requesting jobs");
}

/// Runs every configured runner until shutdown.
pub async fn run(cfg: Config, shutdown: Shutdown, tuning: Tuning) -> anyhow::Result<()> {
    if cfg.runners.is_empty() {
        anyhow::bail!("no runners configured; run `bigit-runner register` first");
    }
    let pool = Pool::new(cfg.concurrent as usize, shutdown.clone(), tuning.clone());
    let stop_metrics = CancellationToken::new();
    if !cfg.listen_metrics.is_empty() {
        let addr: std::net::SocketAddr = cfg.listen_metrics.parse()?;
        let (m, s) = (pool.metrics.clone(), stop_metrics.clone());
        tokio::spawn(async move {
            if let Err(e) = crate::metrics::serve(addr, m, s).await {
                tracing::warn!(error = %e, %addr, "metrics listener failed");
            }
        });
    }
    let pollers = TaskTracker::new();
    for r in &cfg.runners {
        let ca = r.read_ca()?;
        let client = Client::new(&r.url, ca.as_deref())?;
        let token = r.read_token()?;
        let ca_pem = ca.map(|c| String::from_utf8_lossy(&c).into_owned());
        let settings = Arc::new(settings(r, client, ca_pem, &tuning));
        let executors = vec![r.executor.as_str().to_owned()];
        match r.executor {
            ExecutorKind::Docker => {
                let exec = Arc::new(DockerExecutor::new(r).await?);
                let swept = exec.gc().await;
                if swept != Default::default() {
                    tracing::info!(runner = %r.name, containers = swept.containers, networks = swept.networks, volumes = swept.volumes, "removed leftovers of an earlier run");
                }
                pollers.spawn(poll_loop(exec, settings, token, executors, pool.clone()));
            }
            ExecutorKind::Agent => {
                let exec = Arc::new(crate::agent::AgentExecutor::new(r).await?);
                let swept = exec.gc().await;
                if swept != Default::default() {
                    tracing::info!(runner = %r.name, containers = swept.containers, networks = swept.networks, volumes = swept.volumes, "removed leftovers of an earlier run");
                }
                pollers.spawn(poll_loop(exec, settings, token, executors, pool.clone()));
            }
            #[cfg(unix)]
            ExecutorKind::Shell => {
                let exec = Arc::new(crate::executor::shell::ShellExecutor::new(r)?);
                pollers.spawn(poll_loop(exec, settings, token, executors, pool.clone()));
            }
            #[cfg(not(unix))]
            ExecutorKind::Shell => anyhow::bail!(
                "runner `{}`: executor `{}` is not supported on this platform",
                r.name,
                r.executor.as_str()
            ),
        }
        tracing::info!(runner = %r.name, executor = r.executor.as_str(), "runner started");
    }
    pollers.close();
    shutdown.graceful.cancelled().await;
    tracing::info!("shutting down: no new jobs are accepted");
    pollers.wait().await;
    pool.jobs.close();
    let running = pool.jobs.len();
    if running > 0 {
        tracing::info!(
            running,
            timeout_s = cfg.shutdown_timeout,
            "waiting for running jobs to finish"
        );
    }
    tokio::select! {
        _ = pool.jobs.wait() => {}
        _ = tokio::time::sleep(Duration::from_secs(cfg.shutdown_timeout)) => {
            tracing::warn!("shutdown timeout reached, canceling running jobs");
            shutdown.force.cancel();
        }
        _ = shutdown.force.cancelled() => {
            tracing::warn!("forced shutdown, canceling running jobs");
        }
    }
    // Aborted jobs still clean up their containers and report their state.
    if tokio::time::timeout(
        tuning.final_update_budget + Duration::from_secs(60),
        pool.jobs.wait(),
    )
    .await
    .is_err()
    {
        tracing::error!("jobs did not finish their cleanup in time");
    }
    stop_metrics.cancel();
    tracing::info!("runner stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitter_stays_in_range() {
        for _ in 0..1000 {
            let d = jitter(Duration::from_millis(1000));
            assert!(d >= Duration::from_millis(750) && d <= Duration::from_millis(1250));
        }
    }

    #[test]
    fn backoff_grows_and_caps() {
        let mut b = Backoff::new(Duration::from_secs(8));
        let seq: Vec<u64> = (0..6).map(|_| b.next_delay().as_millis() as u64).collect();
        assert!(seq[0] <= 1250);
        assert!(seq[3] >= 6000 && seq[3] <= 10000);
        assert!(seq[5] <= 10000);
        b.reset();
        assert!(b.next_delay() <= Duration::from_millis(1250));
    }

    #[test]
    fn slots_are_reused() {
        let s = Slots::new(2);
        let a = s.take();
        let b = s.take();
        assert_ne!(a, b);
        s.put(a);
        assert_eq!(s.take(), a);
    }
}

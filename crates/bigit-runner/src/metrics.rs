//! Prometheus metrics on a loopback address (CI_SPEC.md §6: `:9252`, local only).

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub struct Metrics {
    pub jobs_running: AtomicU64,
    pub jobs_success: AtomicU64,
    pub jobs_failed: AtomicU64,
    pub jobs_canceled: AtomicU64,
    pub request_errors: AtomicU64,
}

impl Metrics {
    pub fn record(&self, label: &str) {
        let c = match label {
            "success" => &self.jobs_success,
            "canceled" => &self.jobs_canceled,
            _ => &self.jobs_failed,
        };
        c.fetch_add(1, Ordering::Relaxed);
    }

    pub fn render(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "# HELP bigit_runner_info Runner version.");
        let _ = writeln!(s, "# TYPE bigit_runner_info gauge");
        let _ = writeln!(
            s,
            "bigit_runner_info{{version=\"{}\"}} 1",
            env!("CARGO_PKG_VERSION")
        );
        let _ = writeln!(
            s,
            "# HELP bigit_runner_jobs_running Jobs currently running."
        );
        let _ = writeln!(s, "# TYPE bigit_runner_jobs_running gauge");
        let _ = writeln!(
            s,
            "bigit_runner_jobs_running {}",
            self.jobs_running.load(Ordering::Relaxed)
        );
        let _ = writeln!(s, "# HELP bigit_runner_jobs_total Finished jobs by result.");
        let _ = writeln!(s, "# TYPE bigit_runner_jobs_total counter");
        for (label, v) in [
            ("success", &self.jobs_success),
            ("failed", &self.jobs_failed),
            ("canceled", &self.jobs_canceled),
        ] {
            let _ = writeln!(
                s,
                "bigit_runner_jobs_total{{result=\"{label}\"}} {}",
                v.load(Ordering::Relaxed)
            );
        }
        let _ = writeln!(
            s,
            "# HELP bigit_runner_request_errors_total Failed job requests to the server."
        );
        let _ = writeln!(s, "# TYPE bigit_runner_request_errors_total counter");
        let _ = writeln!(
            s,
            "bigit_runner_request_errors_total {}",
            self.request_errors.load(Ordering::Relaxed)
        );
        s
    }
}

/// Serves `GET /metrics` until `stop` is cancelled. The address was validated
/// to be loopback by the config.
pub async fn serve(
    addr: std::net::SocketAddr,
    metrics: Arc<Metrics>,
    stop: tokio_util::sync::CancellationToken,
) -> std::io::Result<()> {
    use axum::routing::get;
    let app = axum::Router::new().route(
        "/metrics",
        get(move || {
            let m = metrics.clone();
            async move {
                (
                    [(
                        axum::http::header::CONTENT_TYPE,
                        "text/plain; version=0.0.4",
                    )],
                    m.render(),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move { stop.cancelled().await })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_counters() {
        let m = Metrics::default();
        m.record("success");
        m.record("failed");
        m.record("canceled");
        m.jobs_running.store(2, Ordering::Relaxed);
        let s = m.render();
        assert!(s.contains("bigit_runner_jobs_total{result=\"success\"} 1"));
        assert!(s.contains("bigit_runner_jobs_running 2"));
    }
}

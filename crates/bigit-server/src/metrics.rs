//! Prometheus metrics (docs/DEPLOYMENT.md §10).
//!
//! The API router records every request by method, route template and status code
//! ([`layer`]); route templates come from the router (`/api/v1/projects/{id}`), never from
//! the request path, so labels hold no user data and their number is bounded. Git smart
//! HTTP and LFS (the router's fallback) are recorded as `git`, anything else unmatched as
//! `unmatched`.
//!
//! The text exposition is served on a separate listener, `BIGIT__METRICS__LISTEN`
//! (unset: no listener). It answers only `GET /metrics` and is meant for the internal
//! Docker network: Caddy never routes to it and no port is published. Access control is
//! that network placement, as for `/internal/*`; there is no user or policy check.
use axum::{
    Extension, Router,
    extract::{MatchedPath, Request},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use bigit_db::PgPool;
use std::{
    collections::HashMap,
    fmt::Write as _,
    path::PathBuf,
    sync::{
        Arc, LazyLock, OnceLock, RwLock,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Upper bounds of the latency histogram, in seconds.
const BUCKETS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0,
];

#[derive(Default)]
struct Series {
    buckets: [AtomicU64; BUCKETS.len()],
    count: AtomicU64,
    sum_micros: AtomicU64,
}

#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Key {
    method: &'static str,
    route: Arc<str>,
    status: u16,
}

#[derive(Default)]
struct Registry {
    series: RwLock<HashMap<Key, Arc<Series>>>,
    in_flight: AtomicI64,
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::default);
static STARTED: LazyLock<f64> = LazyLock::new(|| {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default()
});

impl Registry {
    fn observe(&self, key: Key, seconds: f64) {
        let existing = self.series.read().ok().and_then(|m| m.get(&key).cloned());
        let series = match existing {
            Some(s) => s,
            None => match self.series.write() {
                Ok(mut m) => m.entry(key).or_default().clone(),
                Err(_) => return,
            },
        };
        for (bound, bucket) in BUCKETS.iter().zip(&series.buckets) {
            if seconds <= *bound {
                bucket.fetch_add(1, Ordering::Relaxed);
            }
        }
        series.count.fetch_add(1, Ordering::Relaxed);
        series
            .sum_micros
            .fetch_add((seconds * 1e6) as u64, Ordering::Relaxed);
    }

    fn render(&self, out: &mut String) {
        let mut rows: Vec<(Key, Arc<Series>)> = match self.series.read() {
            Ok(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            Err(_) => Vec::new(),
        };
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        out.push_str(
            "# HELP bigit_http_request_duration_seconds Time to answer an HTTP request (API router).\n\
             # TYPE bigit_http_request_duration_seconds histogram\n",
        );
        for (key, s) in &rows {
            let labels = format!(
                "method=\"{}\",route=\"{}\",status=\"{}\"",
                key.method,
                escape(&key.route),
                key.status
            );
            for (bound, bucket) in BUCKETS.iter().zip(&s.buckets) {
                let _ = writeln!(
                    out,
                    "bigit_http_request_duration_seconds_bucket{{{labels},le=\"{bound}\"}} {}",
                    bucket.load(Ordering::Relaxed)
                );
            }
            let count = s.count.load(Ordering::Relaxed);
            let _ = writeln!(
                out,
                "bigit_http_request_duration_seconds_bucket{{{labels},le=\"+Inf\"}} {count}"
            );
            let _ = writeln!(
                out,
                "bigit_http_request_duration_seconds_sum{{{labels}}} {}",
                s.sum_micros.load(Ordering::Relaxed) as f64 / 1e6
            );
            let _ = writeln!(
                out,
                "bigit_http_request_duration_seconds_count{{{labels}}} {count}"
            );
        }
        let _ = writeln!(
            out,
            "# HELP bigit_http_requests_in_flight Requests being answered.\n\
             # TYPE bigit_http_requests_in_flight gauge\n\
             bigit_http_requests_in_flight {}",
            self.in_flight.load(Ordering::Relaxed)
        );
    }
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn method(m: &Method) -> &'static str {
    match *m {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        Method::OPTIONS => "OPTIONS",
        _ => "other",
    }
}

/// The route template, filled in by the inner layer once the router has matched.
#[derive(Clone, Default)]
struct Matched(Arc<OnceLock<Arc<str>>>);

async fn capture(path: Option<MatchedPath>, request: Request, next: Next) -> Response {
    if let (Some(path), Some(slot)) = (path, request.extensions().get::<Matched>()) {
        let _ = slot.0.set(Arc::from(path.as_str()));
    }
    next.run(request).await
}

struct InFlight;
impl InFlight {
    fn enter() -> Self {
        REGISTRY.in_flight.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for InFlight {
    fn drop(&mut self) {
        REGISTRY.in_flight.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn track(mut request: Request, next: Next) -> Response {
    let start = Instant::now();
    let _guard = InFlight::enter();
    let method = method(request.method());
    let git = request.uri().path().contains(".git/") || request.uri().path().ends_with(".git");
    let matched = Matched::default();
    request.extensions_mut().insert(matched.clone());
    let response = next.run(request).await;
    let route = matched
        .0
        .get()
        .cloned()
        .unwrap_or_else(|| Arc::from(if git { "git" } else { "unmatched" }));
    REGISTRY.observe(
        Key {
            method,
            route,
            status: response.status().as_u16(),
        },
        start.elapsed().as_secs_f64(),
    );
    response
}

/// Records request metrics for every route of `router` (call once, on the full router).
pub(crate) fn layer(router: Router) -> Router {
    router
        .route_layer(middleware::from_fn(capture))
        .layer(middleware::from_fn(track))
}

/// Starts the metrics listener when `BIGIT__METRICS__LISTEN` is set.
pub(crate) async fn serve(pool: PgPool) -> anyhow::Result<()> {
    let Ok(address) = std::env::var("BIGIT__METRICS__LISTEN") else {
        return Ok(());
    };
    let address: std::net::SocketAddr = address
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid BIGIT__METRICS__LISTEN"))?;
    LazyLock::force(&STARTED);
    let listener = tokio::net::TcpListener::bind(address).await?;
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, router(pool)).await {
            tracing::error!(error = %e, "metrics listener failed");
        }
    });
    Ok(())
}

fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/metrics", get(scrape))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(Extension(pool))
}

fn volumes() -> [(&'static str, PathBuf); 2] {
    let var = |k: &str, d: &str| PathBuf::from(std::env::var(k).unwrap_or_else(|_| d.into()));
    [
        ("repos", var("BIGIT__REPO_ROOT", "/data/repos")),
        ("storage", var("BIGIT__STORAGE_ROOT", "/data/storage")),
    ]
}

async fn scrape(Extension(pool): Extension<PgPool>) -> Response {
    let mut out = String::with_capacity(16 * 1024);
    REGISTRY.render(&mut out);
    let _ = writeln!(
        out,
        "# HELP bigit_build_info Version of the running server.\n\
         # TYPE bigit_build_info gauge\n\
         bigit_build_info{{version=\"{}\"}} 1\n\
         # HELP process_start_time_seconds Start time of the process (Unix seconds).\n\
         # TYPE process_start_time_seconds gauge\n\
         process_start_time_seconds {}",
        env!("CARGO_PKG_VERSION"),
        *STARTED
    );
    let max = pool.options().get_max_connections();
    let size = pool.size();
    let idle = u32::try_from(pool.num_idle()).unwrap_or(u32::MAX);
    let _ = writeln!(
        out,
        "# HELP bigit_db_pool_connections Connections of the request pool by state.\n\
         # TYPE bigit_db_pool_connections gauge\n\
         bigit_db_pool_connections{{state=\"idle\"}} {idle}\n\
         bigit_db_pool_connections{{state=\"in_use\"}} {}\n\
         # HELP bigit_db_pool_max_connections Size limit of the request pool.\n\
         # TYPE bigit_db_pool_max_connections gauge\n\
         bigit_db_pool_max_connections {max}",
        size.saturating_sub(idle)
    );
    // Mirrors and imports refuse to run on a Git that cannot pin addresses (GIT-1).
    let git = tokio::task::spawn_blocking(bigit_git::remote::git_version_supported)
        .await
        .unwrap_or(false);
    let _ = writeln!(
        out,
        "# HELP bigit_git_remote_supported Whether the installed Git is new enough (2.37+) for mirrors and imports.\n\
         # TYPE bigit_git_remote_supported gauge\n\
         bigit_git_remote_supported {}",
        u8::from(git)
    );
    let stats = bigit_db::ops::queue_stats(&pool).await;
    let _ = writeln!(
        out,
        "# HELP bigit_db_up Whether the scrape could query PostgreSQL.\n\
         # TYPE bigit_db_up gauge\n\
         bigit_db_up {}",
        u8::from(stats.is_ok())
    );
    if let Ok(q) = stats {
        let _ = writeln!(
            out,
            "# HELP bigit_jobs Background jobs (worker queue) by state; queued counts due jobs only.\n\
             # TYPE bigit_jobs gauge\n\
             bigit_jobs{{state=\"queued\"}} {}\n\
             bigit_jobs{{state=\"running\"}} {}\n\
             # HELP bigit_jobs_oldest_due_seconds Age of the oldest due job that has not started.\n\
             # TYPE bigit_jobs_oldest_due_seconds gauge\n\
             bigit_jobs_oldest_due_seconds {}\n\
             # HELP bigit_search_queue Search index updates waiting.\n\
             # TYPE bigit_search_queue gauge\n\
             bigit_search_queue {}",
            q.queued_due, q.running, q.oldest_due_seconds, q.search_backlog
        );
    }
    let disks = tokio::task::spawn_blocking(|| {
        volumes().map(|(name, path)| (name, fs4::statvfs(path).ok()))
    })
    .await
    .unwrap_or_default();
    out.push_str(
        "# HELP bigit_volume_available_bytes Free space for unprivileged users on the data volume.\n\
         # TYPE bigit_volume_available_bytes gauge\n",
    );
    for (name, stats) in &disks {
        if let Some(s) = stats {
            let _ = writeln!(
                out,
                "bigit_volume_available_bytes{{volume=\"{name}\"}} {}",
                s.available_space()
            );
        }
    }
    out.push_str(
        "# HELP bigit_volume_size_bytes Size of the file system holding the data volume.\n\
         # TYPE bigit_volume_size_bytes gauge\n",
    );
    for (name, stats) in &disks {
        if let Some(s) = stats {
            let _ = writeln!(
                out,
                "bigit_volume_size_bytes{{volume=\"{name}\"}} {}",
                s.total_space()
            );
        }
    }
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        out,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use tower::ServiceExt;

    async fn body(r: Response) -> String {
        String::from_utf8(to_bytes(r.into_body(), 1 << 22).await.unwrap().to_vec()).unwrap()
    }

    #[test]
    fn histogram_and_escaping() {
        let registry = Registry::default();
        let key = Key {
            method: "GET",
            route: Arc::from("/a/{id}\"x"),
            status: 200,
        };
        registry.observe(key.clone(), 0.003);
        registry.observe(key.clone(), 0.2);
        registry.observe(key, 400.0);
        let mut out = String::new();
        registry.render(&mut out);
        let labels = r#"method="GET",route="/a/{id}\"x",status="200""#;
        assert!(out.contains(&format!(
            "bigit_http_request_duration_seconds_bucket{{{labels},le=\"0.005\"}} 1\n"
        )));
        assert!(out.contains(&format!(
            "bigit_http_request_duration_seconds_bucket{{{labels},le=\"0.25\"}} 2\n"
        )));
        assert!(out.contains(&format!(
            "bigit_http_request_duration_seconds_bucket{{{labels},le=\"300\"}} 2\n"
        )));
        assert!(out.contains(&format!(
            "bigit_http_request_duration_seconds_bucket{{{labels},le=\"+Inf\"}} 3\n"
        )));
        assert!(out.contains(&format!(
            "bigit_http_request_duration_seconds_count{{{labels}}} 3\n"
        )));
    }

    #[tokio::test]
    async fn requests_are_labelled_by_template_not_path() {
        let app = crate::routes::app();
        let secret = "private-group-name";
        for uri in [
            "/-/health".to_owned(),
            format!("/api/v1/projects/{secret}%2Fp/issues"),
            format!("/{secret}/p.git/info/refs?service=git-upload-pack"),
            format!("/{secret}/nothing-here"),
        ] {
            let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
            app.clone().oneshot(request).await.unwrap();
        }
        let mut out = String::new();
        REGISTRY.render(&mut out);
        assert!(out.contains(r#"method="GET",route="/-/health",status="200""#));
        assert!(
            out.contains(r#"route="/api/v1/projects/{id}/issues""#),
            "{out}"
        );
        assert!(out.contains(r#"route="git",status="401""#));
        assert!(out.contains(r#"route="unmatched",status="404""#));
        assert!(!out.contains(secret));
    }

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn scrape_reports_queue_pool_and_volumes(pool: PgPool) {
        bigit_db::enqueue(&pool, "send_email", serde_json::json!({}))
            .await
            .unwrap();
        let app = router(pool);
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/metrics")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert!(
            response.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/plain; version=0.0.4")
        );
        let text = body(response).await;
        assert!(text.contains("bigit_db_up 1\n"));
        assert!(text.contains("bigit_git_remote_supported 1\n"));
        assert!(text.contains("bigit_jobs{state=\"queued\"} 1\n"), "{text}");
        assert!(text.contains("bigit_db_pool_max_connections "));
        assert!(text.contains("# TYPE bigit_volume_available_bytes gauge\n"));
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let value = line.rsplit(' ').next().unwrap();
            assert!(value.parse::<f64>().is_ok(), "bad sample: {line}");
        }
        for uri in ["/", "/metrics/x", "/api/v1/projects"] {
            let r = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(r.status(), 404);
        }
        let post = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/metrics")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(post.status(), 405);
    }
}

//! In-process mock of the BiGit runner API (CI_SPEC.md §5) for tests.
#![allow(dead_code)]

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct MockState {
    pub runner_token: String,
    pub jobs: VecDeque<serde_json::Value>,
    pub job_requests: Vec<serde_json::Value>,
    /// Job token per job id.
    pub job_tokens: HashMap<i64, String>,
    pub traces: HashMap<i64, Vec<u8>>,
    pub trace_patches: HashMap<i64, usize>,
    /// Answer 416 to the first N trace patches of a job.
    pub fail_trace_with_416: HashMap<i64, usize>,
    /// After this many accepted patches, report `canceling`.
    pub cancel_after_patches: HashMap<i64, usize>,
    pub updates: Vec<(i64, serde_json::Value)>,
    pub uploads: Vec<Upload>,
    /// Artifact archives served for `GET /jobs/:id/artifacts`.
    pub artifacts: HashMap<i64, Vec<u8>>,
    pub cache: HashMap<(i64, String), Vec<u8>>,
    pub registered: Vec<serde_json::Value>,
    pub verified: usize,
    pub unregistered: usize,
    /// Bare repository served over dumb HTTP under `/<path>.git/`.
    pub git_root: Option<(String, PathBuf)>,
    pub git_requests: usize,
    pub git_unauthorized: usize,
    /// AI task results (`PUT /jobs/:id/ai_result`).
    pub ai_results: Vec<(i64, serde_json::Value)>,
}

#[derive(Debug, Clone)]
pub struct Upload {
    pub job_id: i64,
    pub query: String,
    pub file_name: String,
    pub data: Vec<u8>,
}

pub struct Mock {
    pub addr: SocketAddr,
    pub state: Arc<Mutex<MockState>>,
}

impl Mock {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut MockState) -> R) -> R {
        f(&mut self.state.lock().unwrap())
    }

    pub fn trace(&self, job: i64) -> Vec<u8> {
        self.with(|s| s.traces.get(&job).cloned().unwrap_or_default())
    }

    pub fn final_update(&self, job: i64) -> Option<serde_json::Value> {
        self.with(|s| {
            s.updates
                .iter()
                .rev()
                .find(|(j, u)| *j == job && u["state"] != "running")
                .map(|(_, u)| u.clone())
        })
    }
}

pub async fn start(bind: &str) -> Mock {
    let state = Arc::new(Mutex::new(MockState {
        runner_token: "bgr_testrunnertoken".into(),
        ..Default::default()
    }));
    let app = axum::Router::new()
        .fallback(handle)
        .layer(DefaultBodyLimit::disable())
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    Mock { addr, state }
}

fn status(code: StatusCode) -> Response {
    code.into_response()
}

fn job_token_ok(s: &MockState, job: i64, headers: &HeaderMap) -> bool {
    let given = headers
        .get("JOB-TOKEN")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    s.job_tokens.get(&job).is_some_and(|t| t == given)
}

fn any_job_token_ok(s: &MockState, headers: &HeaderMap) -> bool {
    let given = headers
        .get("JOB-TOKEN")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    s.job_tokens.values().any(|t| t == given)
}

async fn handle(
    State(state): State<Arc<Mutex<MockState>>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let resp = route(&state, &method, &uri, &headers, &body);
    match resp {
        Some(r) => r,
        None => {
            // No job: a short long-poll.
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            status(StatusCode::NO_CONTENT)
        }
    }
}

fn route(
    state: &Mutex<MockState>,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Option<Response> {
    let r = route_inner(state, method, uri, headers, body);
    (r.status().as_u16() != NO_JOB).then_some(r)
}

/// Internal marker status for "no job yet".
const NO_JOB: u16 = 299;

fn route_inner(
    state: &Mutex<MockState>,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let headers = headers.clone();
    let body = body.clone();
    let path = uri.path().to_owned();
    let query = uri.query().unwrap_or_default().to_owned();
    let mut s = state.lock().unwrap();
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();

    if let Some((prefix, root)) = s.git_root.clone()
        && path.starts_with(&format!("/{prefix}.git/"))
    {
        s.git_requests += 1;
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        // Any live job token of the mock may read the repository.
        let authorized = s.job_tokens.values().any(|t| {
            auth == format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!("gitlab-ci-token:{t}"))
            )
        });
        if !authorized {
            s.git_unauthorized += 1;
            return (
                StatusCode::UNAUTHORIZED,
                [("WWW-Authenticate", "Basic realm=\"bigit\"")],
            )
                .into_response();
        }
        let rel = &path[prefix.len() + 6..];
        if rel.contains("..") {
            return status(StatusCode::BAD_REQUEST);
        }
        return match std::fs::read(root.join(rel)) {
            Ok(data) => ([("Content-Type", "text/plain")], data).into_response(),
            Err(_) => status(StatusCode::NOT_FOUND),
        };
    }

    match (method.as_str(), parts.as_slice()) {
        ("POST", ["api", "v1", "runner", "register"]) => {
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            if v["registration_token"] != "bgrt_testregistration" {
                return status(StatusCode::FORBIDDEN);
            }
            s.registered.push(v);
            (
                StatusCode::CREATED,
                axum::Json(serde_json::json!({"id": 12, "token": "bgr_testrunnertoken"})),
            )
                .into_response()
        }
        ("POST", ["api", "v1", "runner", "verify"]) => {
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            if v["token"] != s.runner_token.as_str() {
                return status(StatusCode::FORBIDDEN);
            }
            s.verified += 1;
            status(StatusCode::OK)
        }
        ("DELETE", ["api", "v1", "runner"]) => {
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            if v["token"] != s.runner_token.as_str() {
                return status(StatusCode::FORBIDDEN);
            }
            s.unregistered += 1;
            status(StatusCode::NO_CONTENT)
        }
        ("POST", ["api", "v1", "runner", "jobs", "request"]) => {
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            if v["token"] != s.runner_token.as_str() {
                return status(StatusCode::FORBIDDEN);
            }
            s.job_requests.push(v);
            match s.jobs.pop_front() {
                Some(job) => {
                    let id = job["id"].as_i64().unwrap();
                    s.job_tokens
                        .insert(id, job["token"].as_str().unwrap().to_owned());
                    (
                        StatusCode::CREATED,
                        [("X-BiGit-Last-Update", "cursor-1")],
                        axum::Json(job),
                    )
                        .into_response()
                }
                None => status(StatusCode::from_u16(NO_JOB).unwrap()),
            }
        }
        ("PUT", ["api", "v1", "runner", "jobs", id, "ai_result"]) => {
            let id: i64 = id.parse().unwrap();
            if !job_token_ok(&s, id, &headers) {
                return status(StatusCode::FORBIDDEN);
            }
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            s.ai_results.push((id, v));
            axum::Json(serde_json::json!({"task_id": 1, "status": "succeeded"})).into_response()
        }
        ("PATCH", ["api", "v1", "runner", "jobs", id, "trace"]) => {
            let id: i64 = id.parse().unwrap();
            if !job_token_ok(&s, id, &headers) {
                return status(StatusCode::FORBIDDEN);
            }
            let range = headers
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let (start, end) = range
                .strip_prefix("bytes ")
                .and_then(|r| r.split_once('-'))
                .map(|(a, b)| (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()))
                .expect("Content-Range: bytes a-b");
            assert_eq!(end + 1 - start, body.len(), "inclusive end");
            let current = s.traces.get(&id).map_or(0, Vec::len);
            let fail = s.fail_trace_with_416.get(&id).copied().unwrap_or(0);
            if fail > 0 {
                s.fail_trace_with_416.insert(id, fail - 1);
                // Pretend we lost everything: ask to resend from 0... but only
                // as far back as we actually hold.
                return (
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [("Range", format!("0-{current}"))],
                )
                    .into_response();
            }
            if start != current {
                return (
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [("Range", format!("0-{current}"))],
                )
                    .into_response();
            }
            s.traces.entry(id).or_default().extend_from_slice(&body);
            let n = s.trace_patches.entry(id).or_default();
            *n += 1;
            let n = *n;
            let canceling = s
                .cancel_after_patches
                .get(&id)
                .is_some_and(|after| n >= *after);
            let len = s.traces[&id].len();
            (
                StatusCode::ACCEPTED,
                [
                    (
                        "Job-Status",
                        if canceling { "canceling" } else { "running" }.to_owned(),
                    ),
                    ("X-BiGit-Trace-Update-Interval", "1".to_owned()),
                    ("Range", format!("0-{len}")),
                ],
            )
                .into_response()
        }
        ("PUT", ["api", "v1", "runner", "jobs", id]) => {
            let id: i64 = id.parse().unwrap();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            if s.job_tokens.get(&id).map(String::as_str) != v["token"].as_str() {
                return status(StatusCode::FORBIDDEN);
            }
            let canceling = s
                .cancel_after_patches
                .get(&id)
                .is_some_and(|after| s.trace_patches.get(&id).copied().unwrap_or(0) >= *after);
            s.updates.push((id, v));
            (
                StatusCode::OK,
                [(
                    "Job-Status",
                    if canceling { "canceling" } else { "running" },
                )],
            )
                .into_response()
        }
        ("POST", ["api", "v1", "runner", "jobs", id, "artifacts"]) => {
            let id: i64 = id.parse().unwrap();
            if !job_token_ok(&s, id, &headers) {
                return status(StatusCode::FORBIDDEN);
            }
            let ct = headers
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            let (file_name, data) = parse_multipart(ct, &body);
            s.uploads.push(Upload {
                job_id: id,
                query,
                file_name,
                data,
            });
            status(StatusCode::CREATED)
        }
        ("GET", ["api", "v1", "runner", "jobs", id, "artifacts"]) => {
            let id: i64 = id.parse().unwrap();
            if !any_job_token_ok(&s, &headers) {
                return status(StatusCode::FORBIDDEN);
            }
            match s.artifacts.get(&id) {
                Some(d) => d.clone().into_response(),
                None => status(StatusCode::NOT_FOUND),
            }
        }
        ("GET", ["api", "v1", "runner", "cache", project, key]) => {
            if !any_job_token_ok(&s, &headers) {
                return status(StatusCode::FORBIDDEN);
            }
            let k = (project.parse().unwrap(), key.to_string());
            match s.cache.get(&k) {
                Some(d) => d.clone().into_response(),
                None => status(StatusCode::NOT_FOUND),
            }
        }
        ("PUT", ["api", "v1", "runner", "cache", project, key]) => {
            if !any_job_token_ok(&s, &headers) {
                return status(StatusCode::FORBIDDEN);
            }
            s.cache
                .insert((project.parse().unwrap(), key.to_string()), body.to_vec());
            status(StatusCode::CREATED)
        }
        _ => status(StatusCode::NOT_FOUND),
    }
}

/// Extracts the `file` part of a multipart body.
fn parse_multipart(content_type: &str, body: &[u8]) -> (String, Vec<u8>) {
    let boundary = content_type
        .split("boundary=")
        .nth(1)
        .expect("multipart boundary")
        .trim_matches('"');
    let delim = format!("--{boundary}");
    let text_pos = |hay: &[u8], needle: &[u8], from: usize| {
        hay[from..]
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|p| p + from)
    };
    let start = text_pos(body, delim.as_bytes(), 0).expect("first boundary");
    let headers_end = text_pos(body, b"\r\n\r\n", start).expect("part headers") + 4;
    let headers = String::from_utf8_lossy(&body[start..headers_end]).into_owned();
    assert!(headers.contains("name=\"file\""), "{headers}");
    let file_name = headers
        .split("filename=\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .unwrap_or_default()
        .to_owned();
    let end = text_pos(body, format!("\r\n{delim}").as_bytes(), headers_end).expect("end boundary");
    (file_name, body[headers_end..end].to_vec())
}

/// A job payload in the CI_SPEC §5 shape.
pub fn job_json(id: i64, base_url: &str, script: &[&str]) -> serde_json::Value {
    let token = format!("bgj_jobtoken{id}abcdef");
    let host = base_url.trim_start_matches("http://");
    serde_json::json!({
        "id": id,
        "token": token,
        "pipeline": {"id": 55, "iid": 12},
        "project": {"id": 7, "full_path": "team/api"},
        "git": {
            "repo_url": format!("http://gitlab-ci-token:{token}@{host}/team/api.git"),
            "ref": "main", "sha": "0000000000000000000000000000000000000000",
            "refspecs": [], "depth": 0, "strategy": "none", "submodule_strategy": "none"
        },
        "executor": "docker",
        "image": {"name": "alpine:3.21", "entrypoint": null, "pull_policy": []},
        "services": [],
        "steps": [
            {"name": "script", "script": script, "when": "on_success", "timeout": 3600},
            {"name": "after_script", "script": ["echo after-script-ran"], "when": "always", "timeout": 300}
        ],
        "variables": [
            {"key": "CI_JOB_ID", "value": id.to_string(), "masked": false, "file": false},
            {"key": "MY_SECRET", "value": "hunter2-very-secret", "masked": true, "file": false},
            {"key": "CI_JOB_TOKEN", "value": token, "masked": true, "file": false}
        ],
        "artifacts": [],
        "cache": [],
        "dependencies": [],
        "timeout": 3600,
        "features": {"trace_sections": true, "masking": true}
    })
}

pub fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Creates a bare repository with one commit and prepares it for dumb HTTP.
/// Returns (bare repo dir, commit sha). `None` when git is unavailable.
pub fn make_repo(dir: &std::path::Path) -> Option<(PathBuf, String)> {
    let git = |args: &[&str], cwd: &std::path::Path| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .ok()
            .filter(|o| o.status.success())
    };
    let work = dir.join("work");
    std::fs::create_dir_all(&work).ok()?;
    git(&["init", "-q", "-b", "main", "."], &work)?;
    std::fs::write(work.join("README.md"), "hello from the repo\n").ok()?;
    std::fs::create_dir_all(work.join("src")).ok()?;
    std::fs::write(work.join("src/lib.txt"), "lib\n").ok()?;
    git(&["add", "."], &work)?;
    git(&["commit", "-q", "-m", "init"], &work)?;
    let sha = String::from_utf8(git(&["rev-parse", "HEAD"], &work)?.stdout)
        .ok()?
        .trim()
        .to_owned();
    let bare = dir.join("api.git");
    git(
        &["clone", "-q", "--bare", work.to_str()?, bare.to_str()?],
        dir,
    )?;
    git(&["update-server-info"], &bare)?;
    Some((bare, sha))
}

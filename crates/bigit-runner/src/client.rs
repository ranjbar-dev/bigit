//! HTTP client for the runner protocol (CI_SPEC.md §5).
//!
//! The runner talks only to the BGit server it is configured for. TLS
//! certificate verification is always on (rustls with the webpki roots plus an
//! optional extra CA bundle), redirects are never followed so a token cannot be
//! sent to another origin, and every request has a timeout.
//!
//! `SafeClient` (SECURITY.md §4) guards requests to user-controlled targets.
//! The runner never fetches a user-supplied URL: the only origin is the
//! operator-configured server, which in production lives on the same host, so
//! the SSRF guard does not apply here.

use crate::protocol::*;
use crate::secret::Secret;
use futures_util::StreamExt;
use reqwest::{Method, StatusCode, header};
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub const USER_AGENT: &str = concat!("bigit-runner/", env!("CARGO_PKG_VERSION"));

/// Long-poll requests are held up to 50 s by the server.
const REQUEST_JOB_TIMEOUT: Duration = Duration::from_secs(65);
const SMALL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// No byte for this long on an upload or download aborts it.
const READ_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("request failed: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("server answered {status}: {message}")]
    Status { status: StatusCode, message: String },
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    TooLarge(String),
    #[error("invalid configuration: {0}")]
    Config(String),
}

impl ClientError {
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            ClientError::Status { status, .. } => Some(*status),
            ClientError::Transport(e) => e.status(),
            _ => None,
        }
    }

    /// The job is gone from the runner's point of view (token revoked, job
    /// finished or deleted).
    pub fn is_job_gone(&self) -> bool {
        matches!(
            self.status(),
            Some(StatusCode::FORBIDDEN | StatusCode::NOT_FOUND | StatusCode::GONE)
        )
    }
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: url::Url,
}

/// Outcome of a job request.
#[derive(Debug)]
pub enum JobResponse {
    Job {
        job: Box<JobPayload>,
        last_update: Option<String>,
    },
    NoJob {
        last_update: Option<String>,
    },
}

/// Outcome of a trace `PATCH`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraceResponse {
    /// `202`. `server_len` is the length the server reports through `Range`, if any.
    Accepted {
        remote: RemoteState,
        interval: Option<Duration>,
        server_len: Option<u64>,
    },
    /// `416`: resend from `server_len`.
    RangeMismatch { server_len: Option<u64> },
}

impl Client {
    /// Builds a client for `base_url` (already validated by the config).
    pub fn new(base_url: &str, extra_ca_pem: Option<&[u8]>) -> Result<Client, ClientError> {
        let base = crate::config::validate_server_url(base_url)
            .map_err(|e| ClientError::Config(e.to_string()))?;
        let mut builder = reqwest::Client::builder()
            .use_rustls_tls()
            .tls_built_in_root_certs(true)
            .min_tls_version(reqwest::tls::Version::TLS_1_2)
            .https_only(base.scheme() == "https")
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .user_agent(USER_AGENT);
        if let Some(pem) = extra_ca_pem {
            let certs = reqwest::Certificate::from_pem_bundle(pem)
                .map_err(|e| ClientError::Config(format!("invalid CA bundle: {e}")))?;
            if certs.is_empty() {
                return Err(ClientError::Config(
                    "the CA bundle contains no certificate".into(),
                ));
            }
            for c in certs {
                builder = builder.add_root_certificate(c);
            }
        }
        Ok(Client {
            http: builder.build()?,
            base,
        })
    }

    pub fn base_url(&self) -> &url::Url {
        &self.base
    }

    fn url(&self, path: &str) -> url::Url {
        let mut u = self.base.clone();
        let prefix = u.path().trim_end_matches('/').to_owned();
        u.set_path(&format!("{prefix}{path}"));
        u
    }

    fn req(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http.request(method, self.url(path))
    }

    pub async fn register(&self, req: &RegisterRequest) -> Result<RegisterResponse, ClientError> {
        let resp = self
            .req(Method::POST, REGISTER_PATH)
            .timeout(SMALL_REQUEST_TIMEOUT)
            .json(req)
            .send()
            .await?;
        let resp = ok(resp).await?;
        Ok(resp.json().await?)
    }

    pub async fn verify(&self, token: &Secret) -> Result<(), ClientError> {
        let resp = self
            .req(Method::POST, VERIFY_PATH)
            .timeout(SMALL_REQUEST_TIMEOUT)
            .json(&RunnerTokenRequest {
                token: token.clone(),
            })
            .send()
            .await?;
        ok(resp).await.map(drop)
    }

    pub async fn unregister(&self, token: &Secret) -> Result<(), ClientError> {
        let resp = self
            .req(Method::DELETE, UNREGISTER_PATH)
            .timeout(SMALL_REQUEST_TIMEOUT)
            .json(&RunnerTokenRequest {
                token: token.clone(),
            })
            .send()
            .await?;
        ok(resp).await.map(drop)
    }

    pub async fn request_job(&self, req: &JobRequest) -> Result<JobResponse, ClientError> {
        let resp = self
            .req(Method::POST, REQUEST_JOB_PATH)
            .timeout(REQUEST_JOB_TIMEOUT)
            .json(req)
            .send()
            .await?;
        let last_update = header_str(&resp, LAST_UPDATE_HEADER);
        match resp.status() {
            StatusCode::NO_CONTENT => Ok(JobResponse::NoJob { last_update }),
            StatusCode::CREATED => {
                let job: JobPayload = resp.json().await?;
                Ok(JobResponse::Job {
                    job: Box::new(job),
                    last_update,
                })
            }
            _ => Err(status_error(resp).await),
        }
    }

    pub async fn patch_trace(
        &self,
        job_id: i64,
        token: &Secret,
        start: u64,
        data: Vec<u8>,
    ) -> Result<TraceResponse, ClientError> {
        let len = data.len() as u64;
        let resp = self
            .req(Method::PATCH, &trace_path(job_id))
            .timeout(SMALL_REQUEST_TIMEOUT)
            .header(JOB_TOKEN_HEADER, token.expose())
            .header(header::CONTENT_RANGE, content_range(start, len))
            .header(header::CONTENT_TYPE, "text/plain")
            .body(data)
            .send()
            .await?;
        let server_len = header_str(&resp, header::RANGE.as_str())
            .as_deref()
            .and_then(parse_trace_range);
        match resp.status() {
            StatusCode::RANGE_NOT_SATISFIABLE => Ok(TraceResponse::RangeMismatch { server_len }),
            s if s.is_success() => {
                let interval = header_str(&resp, TRACE_INTERVAL_HEADER)
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .map(|s| Duration::from_secs(s.clamp(1, 60)));
                let mut remote =
                    header_str(&resp, JOB_STATUS_HEADER).map(|s| RemoteState::parse(&s));
                if remote.is_none() {
                    // API.md: `202 {remote_state: running|canceling}`.
                    let body = resp.bytes().await.unwrap_or_default();
                    remote = serde_json::from_slice::<TraceResponseBody>(&body)
                        .ok()
                        .and_then(|b| b.remote_state)
                        .map(|s| RemoteState::parse(&s));
                }
                Ok(TraceResponse::Accepted {
                    remote: remote.unwrap_or(RemoteState::Running),
                    interval,
                    server_len,
                })
            }
            _ => Err(status_error(resp).await),
        }
    }

    /// `PUT /runner/jobs/:id`. Returns the remote state when the server reports one.
    pub async fn update_job(
        &self,
        job_id: i64,
        update: &JobUpdate,
    ) -> Result<RemoteState, ClientError> {
        let resp = self
            .req(Method::PUT, &job_path(job_id))
            .timeout(SMALL_REQUEST_TIMEOUT)
            .json(update)
            .send()
            .await?;
        let remote = header_str(&resp, JOB_STATUS_HEADER)
            .map(|s| RemoteState::parse(&s))
            .unwrap_or(RemoteState::Running);
        ok(resp).await?;
        Ok(remote)
    }

    /// `PUT /runner/jobs/:id/ai_result`: an AI task's validated output. A 422 means the
    /// server rejected it (the task fails).
    pub async fn submit_ai_result(
        &self,
        job_id: i64,
        token: &Secret,
        body: &serde_json::Value,
    ) -> Result<(), ClientError> {
        let resp = self
            .req(Method::PUT, &format!("{}/ai_result", job_path(job_id)))
            .timeout(SMALL_REQUEST_TIMEOUT)
            .header(JOB_TOKEN_HEADER, token.expose())
            .json(body)
            .send()
            .await?;
        ok(resp).await?;
        Ok(())
    }

    /// `PUT /runner/jobs/:id/ai_usage`: the context and plan limits of an AI run.
    pub async fn report_ai_usage(
        &self,
        job_id: i64,
        token: &Secret,
        body: &bigit_core::ai::RunReport,
    ) -> Result<(), ClientError> {
        let resp = self
            .req(Method::PUT, &format!("{}/ai_usage", job_path(job_id)))
            .timeout(SMALL_REQUEST_TIMEOUT)
            .header(JOB_TOKEN_HEADER, token.expose())
            .json(body)
            .send()
            .await?;
        ok(resp).await?;
        Ok(())
    }

    /// Downloads a file attached to the chat of AI job `job_id`, refusing more than `max`
    /// bytes.
    pub async fn ai_attachment(
        &self,
        job_id: i64,
        file: i64,
        token: &Secret,
        dest: &Path,
        max: u64,
    ) -> Result<u64, ClientError> {
        let resp = self
            .req(
                Method::GET,
                &format!("{}/ai_attachments/{file}", job_path(job_id)),
            )
            .header(JOB_TOKEN_HEADER, token.expose())
            .send()
            .await?;
        let resp = ok(resp).await?;
        stream_to_file(resp, dest, max).await
    }

    /// Streams an artifact file to the server as multipart field `file`.
    pub async fn upload_artifact(
        &self,
        job_id: i64,
        token: &Secret,
        file: &Path,
        file_name: &str,
        query: &[(&str, &str)],
    ) -> Result<(), ClientError> {
        let f = tokio::fs::File::open(file).await?;
        let len = f.metadata().await?.len();
        let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(f));
        let part = reqwest::multipart::Part::stream_with_length(body, len)
            .file_name(file_name.to_owned())
            .mime_str("application/octet-stream")?;
        let form = reqwest::multipart::Form::new().part("file", part);
        let resp = self
            .req(Method::POST, &artifacts_path(job_id))
            .query(query)
            .header(JOB_TOKEN_HEADER, token.expose())
            .multipart(form)
            .send()
            .await?;
        if resp.status() == StatusCode::PAYLOAD_TOO_LARGE {
            return Err(ClientError::TooLarge(
                "the server refused the artifact: it exceeds the size limit".into(),
            ));
        }
        ok(resp).await.map(drop)
    }

    /// Downloads the artifacts archive of job `dep_id` to `dest`, refusing
    /// more than `max` bytes.
    pub async fn download_artifacts(
        &self,
        dep_id: i64,
        token: &Secret,
        dest: &Path,
        max: u64,
    ) -> Result<u64, ClientError> {
        let resp = self
            .req(Method::GET, &artifacts_path(dep_id))
            .header(JOB_TOKEN_HEADER, token.expose())
            .send()
            .await?;
        let resp = ok(resp).await?;
        stream_to_file(resp, dest, max).await
    }

    /// Fetches a cache archive. `Ok(None)` when the server has no entry.
    pub async fn cache_get(
        &self,
        project_id: i64,
        key: &str,
        token: &Secret,
        dest: &Path,
        max: u64,
    ) -> Result<Option<u64>, ClientError> {
        let resp = self
            .req(Method::GET, &cache_path(project_id, key))
            .header(JOB_TOKEN_HEADER, token.expose())
            .send()
            .await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let resp = ok(resp).await?;
        stream_to_file(resp, dest, max).await.map(Some)
    }

    /// Uploads a cache archive (zstd-compressed tar) from `file`.
    pub async fn cache_put(
        &self,
        project_id: i64,
        key: &str,
        token: &Secret,
        file: &Path,
    ) -> Result<(), ClientError> {
        let f = tokio::fs::File::open(file).await?;
        let len = f.metadata().await?.len();
        let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(f));
        let resp = self
            .req(Method::PUT, &cache_path(project_id, key))
            .header(JOB_TOKEN_HEADER, token.expose())
            .header(header::CONTENT_TYPE, "application/zstd")
            .header(header::CONTENT_LENGTH, len)
            .body(body)
            .send()
            .await?;
        ok(resp).await.map(drop)
    }
}

fn header_str(resp: &reqwest::Response, name: &str) -> Option<String> {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

async fn ok(resp: reqwest::Response) -> Result<reqwest::Response, ClientError> {
    if resp.status().is_success() {
        Ok(resp)
    } else {
        Err(status_error(resp).await)
    }
}

/// Builds an error from a non-success response with a short, printable body
/// excerpt (problem+json `detail`/`title` when present).
async fn status_error(resp: reqwest::Response) -> ClientError {
    let status = resp.status();
    let body = resp.bytes().await.unwrap_or_default();
    let message = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| {
            v.get("detail")
                .or_else(|| v.get("title"))
                .or_else(|| v.get("message"))
                .and_then(|m| m.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| {
            let text = String::from_utf8_lossy(&body[..body.len().min(200)]);
            text.chars().filter(|c| !c.is_control()).collect()
        });
    ClientError::Status { status, message }
}

async fn stream_to_file(
    resp: reqwest::Response,
    dest: &Path,
    max: u64,
) -> Result<u64, ClientError> {
    if let Some(len) = resp.content_length()
        && len > max
    {
        return Err(ClientError::TooLarge(format!(
            "download of {len} bytes exceeds the limit of {max} bytes"
        )));
    }
    let mut file = tokio::fs::File::create(dest).await?;
    let mut stream = resp.bytes_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total += chunk.len() as u64;
        if total > max {
            drop(file);
            let _ = tokio::fs::remove_file(dest).await;
            return Err(ClientError::TooLarge(format!(
                "download exceeds the limit of {max} bytes"
            )));
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    file.sync_all().await?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_urls_under_the_base_path() {
        let c = Client::new("https://bigit.example/sub/", None).unwrap();
        assert_eq!(
            c.url(REQUEST_JOB_PATH).as_str(),
            "https://bigit.example/sub/api/v1/runner/jobs/request"
        );
        let c = Client::new("https://bigit.example", None).unwrap();
        assert_eq!(
            c.url(&trace_path(3)).as_str(),
            "https://bigit.example/api/v1/runner/jobs/3/trace"
        );
    }

    #[test]
    fn refuses_plain_http_to_remote_hosts_and_bad_ca() {
        assert!(Client::new("http://bigit.example", None).is_err());
        assert!(Client::new("https://bigit.example", Some(b"not a pem")).is_err());
    }
}

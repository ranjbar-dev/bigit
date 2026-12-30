use axum::{
    Json, Router,
    extract::{FromRequestParts, Request},
    http::{HeaderValue, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use bigit_core::policy::{self, Action, Actor, Resource};
use serde_json::json;
use std::{marker::PhantomData, time::Duration};
use tower_http::{
    compression::CompressionLayer, limit::RequestBodyLimitLayer, timeout::TimeoutLayer,
};
use utoipa::OpenApi;
use uuid::Uuid;

struct AppError(StatusCode, Option<crate::identity::Refusal>);
impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let title = self.0.canonical_reason().unwrap_or("Request failed");
        let mut body = json!({
        "type":"about:blank","status":self.0.as_u16(),"title":title,"detail":title,"errors":{}
        });
        // A refusal adds its stable `code` and a precise `detail` (docs/API.md "Errors").
        if let Some(refusal) = self.1.filter(|r| r.status() == self.0) {
            body["code"] = refusal.code().into();
            body["detail"] = refusal.detail().into();
        }
        (
            self.0,
            [(header::CONTENT_TYPE, "application/problem+json")],
            Json(body),
        )
            .into_response()
    }
}

trait Target {
    const RESOURCE: Resource;
}
struct Health;
impl Target for Health {
    const RESOURCE: Resource = Resource::Liveness;
}
struct Schema;
impl Target for Schema {
    const RESOURCE: Resource = Resource::OpenApi;
}
struct Authorized<T>(PhantomData<T>);
impl<T: Target + Send, S: Sync> FromRequestParts<S> for Authorized<T> {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, AppError> {
        let actor = parts
            .extensions
            .get::<Actor>()
            .copied()
            .unwrap_or(Actor::Anonymous);
        policy::can(actor, Action::Read, T::RESOURCE)
            .then_some(Self(PhantomData))
            .ok_or(AppError(StatusCode::NOT_FOUND, None))
    }
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct Liveness {
    status: String,
}

#[utoipa::path(get,path="/-/health",responses((status=200,body=Liveness)))]
async fn health(_: Authorized<Health>) -> Json<Liveness> {
    Json(Liveness {
        status: "ok".into(),
    })
}
/// The whole API: what `GET /api/v1/openapi.json` serves and `bigit-server openapi` prints
/// for the web client. The authorization tests walk every operation in it.
pub(crate) fn openapi() -> utoipa::openapi::OpenApi {
    let mut schema = Api::openapi();
    schema.merge(bigit_server::contract::IdentityApi::openapi());
    schema.merge(bigit_server::people_api::PeopleApi::openapi());
    schema.merge(bigit_server::repository::RepositoryApi::openapi());
    schema.merge(bigit_server::planning::PlanningApi::openapi());
    schema.merge(bigit_server::code_review::MergeRequestApi::openapi());
    schema.merge(bigit_server::notifications::NotificationApi::openapi());
    schema.merge(bigit_server::pipelines::CiApi::openapi());
    schema.merge(bigit_server::registry_api::RegistryApi::openapi());
    schema.merge(bigit_server::packages_api::PackagesApi::openapi());
    schema.merge(bigit_server::integrations::IntegrationsApi::openapi());
    schema.merge(bigit_server::board_api::BoardApi::openapi());
    schema.merge(bigit_server::content_api::ContentApi::openapi());
    schema.merge(bigit_server::wiki_api::WikiApi::openapi());
    schema.merge(bigit_server::snippet_api::SnippetApi::openapi());
    schema.merge(bigit_server::remotes::RemotesApi::openapi());
    schema.merge(bigit_server::ai_api::AiApi::openapi());
    schema.merge(bigit_server::telegram_api::TelegramApi::openapi());
    schema.merge(bigit_server::mcp_api::McpApi::openapi());
    schema
}
#[utoipa::path(get,path="/api/v1/openapi.json",responses((status=200,body=Object)))]
async fn schema(_: Authorized<Schema>) -> Json<utoipa::openapi::OpenApi> {
    Json(openapi())
}

#[derive(Clone, serde::Serialize, utoipa::ToSchema)]
pub(crate) struct HostKey {
    pub fingerprint: String,
}

struct SshHelp;
impl Target for SshHelp {
    const RESOURCE: Resource = Resource::SshHostKey;
}

#[utoipa::path(get,path="/api/v1/ssh_host_key",responses((status=200,body=HostKey)))]
async fn host_key(
    _: Authorized<SshHelp>,
    axum::Extension(key): axum::Extension<HostKey>,
) -> Json<HostKey> {
    Json(key)
}

#[derive(OpenApi)]
#[openapi(
    paths(health, schema, host_key),
    components(schemas(Liveness, HostKey))
)]
pub struct Api;

async fn envelope(mut request: Request, next: Next) -> Result<Response, AppError> {
    let id = Uuid::new_v4().to_string();
    let value = HeaderValue::from_str(&id)
        .map_err(|_| AppError(StatusCode::INTERNAL_SERVER_ERROR, None))?;
    request.headers_mut().insert("x-request-id", value.clone());
    let window = crate::identity::RateWindow::default();
    request.extensions_mut().insert(window.clone());
    let problem = crate::identity::ProblemSlot::default();
    request.extensions_mut().insert(problem.clone());
    let method = request.method().clone();
    let mut response = next.run(request).await;
    let status = response.status();
    let refusal = problem.get().copied().filter(|r| r.status() == status);
    tracing::info!(
        request_id = %id,
        method = %method,
        status = status.as_u16(),
        problem = refusal.map(|r| r.code()),
        "request"
    );
    // Package clients (npm, cargo) read errors in their own format.
    let native = response
        .extensions()
        .get::<crate::packages::NativeBody>()
        .is_some();
    // Git LFS clients read the protocol's own error documents (lock conflicts carry the
    // existing lock).
    let lfs = response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v == "application/vnd.git-lfs+json");
    if !lfs && !native && (status.is_client_error() || status.is_server_error()) {
        let challenge = response.headers().get(header::WWW_AUTHENTICATE).cloned();
        let allow = response.headers().get(header::ALLOW).cloned();
        // Runner protocol state on 403/416 (CI_SPEC §5).
        let kept: Vec<_> = [
            "job-status",
            "range",
            "x-bigit-trace-update-interval",
            "retry-after",
        ]
        .into_iter()
        .filter_map(|k| response.headers().get(k).cloned().map(|v| (k, v)))
        .collect();
        response = AppError(status, refusal).into_response();
        for (k, v) in kept {
            response.headers_mut().insert(k, v);
        }
        if let Some(v) = challenge {
            response.headers_mut().insert(header::WWW_AUTHENTICATE, v);
        }
        if let Some(v) = allow {
            response.headers_mut().insert(header::ALLOW, v);
        }
    }
    let h = response.headers_mut();
    h.insert("x-request-id", value);
    if let Some(rate) = window.get() {
        h.insert("ratelimit-limit", HeaderValue::from(rate.limit));
        h.insert("ratelimit-remaining", HeaderValue::from(rate.remaining));
        h.insert("ratelimit-reset", HeaderValue::from(rate.reset_seconds));
        if !rate.allowed {
            h.insert(header::RETRY_AFTER, HeaderValue::from(rate.reset_seconds));
        }
    }
    let csp = format!(
        "default-src 'self'; script-src 'self' 'nonce-{}' 'strict-dynamic'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'",
        Uuid::new_v4().simple()
    );
    // Handlers serving user content (avatars) set a stricter sandbox policy themselves.
    if !h.contains_key(header::CONTENT_SECURITY_POLICY) {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_str(&csp)
                .map_err(|_| AppError(StatusCode::INTERNAL_SERVER_ERROR, None))?,
        );
    }
    for (key, val) in [
        (
            "strict-transport-security",
            "max-age=63072000; includeSubDomains; preload",
        ),
        ("x-content-type-options", "nosniff"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=()",
        ),
        ("referrer-policy", "strict-origin-when-cross-origin"),
        ("cross-origin-opener-policy", "same-origin"),
    ] {
        h.insert(key, HeaderValue::from_static(val));
    }
    // Only successful responses may opt into caching; everything else is no-store.
    if !(status.is_success() || status == StatusCode::NOT_MODIFIED)
        || !h.contains_key(header::CACHE_CONTROL)
    {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    Ok(response)
}

pub fn app() -> Router {
    let router = crate::identity::register(Router::new());
    let router = crate::admin::register(router);
    let router = crate::browse::register(router);
    let router = crate::namespaces::register(router);
    let router = crate::tokens::register(router);
    let router = crate::repo_tokens::register(router);
    let router = crate::ssh_keys::register(router);
    let router = crate::refs::register(router);
    let router = crate::issues::register(router);
    let router = crate::merge_requests::register(router);
    let router = crate::uploads::register(router);
    let router = crate::images::register(router);
    let router = crate::notify::register(router);
    let router = crate::telegram::register(router);
    let router = crate::mcp::register(router);
    let router = crate::events::register(router);
    let router = crate::ci::register(router);
    let router = crate::registry::register(router);
    let router = crate::webhooks::register(router);
    let router = crate::search::register(router);
    let router = crate::packages::register_api(router);
    let router = crate::boards::register(router);
    let router = crate::repository_edit::register(router);
    let router = crate::templates::register(router);
    let router = crate::releases::register(router);
    let router = crate::wiki::register(router);
    let router = crate::snippets::register(router);
    let router = crate::transport::lfs::register(router);
    let router = crate::mirrors::register(router);
    let router = crate::imports::register(router);
    let router = crate::ai::register(router);
    let router = router
        .route("/api/v1/ssh_host_key", get(host_key))
        .route("/-/health", get(health))
        .route("/api/v1/openapi.json", get(schema))
        .layer(RequestBodyLimitLayer::new(10 * 1024 * 1024))
        .layer(CompressionLayer::new())
        .layer(tower::limit::GlobalConcurrencyLimitLayer::new(128))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ));
    // The runner protocol streams artifacts and long-polls: outside the limits above.
    let router = crate::ci::runner::register(router);
    let router = crate::ai::register_runner(router);
    // Package uploads stream up to their own caps: outside the limits above too.
    let router = crate::packages::register(router);
    crate::metrics::layer(crate::transport::register(router)).layer(middleware::from_fn(envelope))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use tower::ServiceExt;
    #[tokio::test]
    async fn public_contract() {
        use Actor::*;
        for actor in [
            Anonymous, NonMember, Guest, Reporter, Developer, Maintainer, Owner, Admin,
        ] {
            for path in ["/-/health", "/api/v1/openapi.json", "/api/v1/ssh_host_key"] {
                let request = Request::builder()
                    .uri(path)
                    .extension(actor)
                    .extension(HostKey {
                        fingerprint: "SHA256:public".into(),
                    })
                    .header("x-request-id", "client")
                    .body(Body::empty())
                    .unwrap();
                let r = app().oneshot(request).await.unwrap();
                assert_eq!(r.status(), 200);
                assert_ne!(r.headers()["x-request-id"], "client");
                assert!(
                    r.headers()["content-security-policy"]
                        .to_str()
                        .unwrap()
                        .contains("frame-ancestors 'none'")
                );
                let body: serde_json::Value =
                    serde_json::from_slice(&to_bytes(r.into_body(), 1 << 20).await.unwrap())
                        .unwrap();
                if path == "/-/health" {
                    assert_eq!(body, json!({"status":"ok"}));
                } else if path == "/api/v1/ssh_host_key" {
                    assert_eq!(body, json!({"fingerprint":"SHA256:public"}));
                } else {
                    assert!(body["paths"]["/-/health"]["get"].is_object());
                }
            }
        }
    }

    #[tokio::test]
    async fn git_challenge_survives_problem_response() {
        let req = Request::builder()
            .uri("/team/repo.git/info/refs?service=git-upload-pack")
            .body(Body::empty())
            .unwrap();
        let res = app().oneshot(req).await.unwrap();
        assert_eq!(res.status(), 401);
        assert_eq!(
            res.headers()[header::WWW_AUTHENTICATE],
            r#"Basic realm="BGit""#
        );
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
    }

    #[tokio::test]
    async fn problem_responses() {
        for (path, size, status) in [("/unknown", 0, 404), ("/-/health", 10485761, 413)] {
            let req = Request::builder()
                .uri(path)
                .header("content-length", size)
                .body(Body::empty())
                .unwrap();
            let res = app().oneshot(req).await.unwrap();
            assert_eq!(res.status(), status);
            assert_eq!(
                res.headers()[header::CONTENT_TYPE],
                "application/problem+json"
            );
        }
    }
}

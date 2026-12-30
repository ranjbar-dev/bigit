//! Personal access tokens across the whole REST API (docs/API.md "Conventions",
//! SECURITY.md §2 "Tokens").
//!
//! Walks every operation of the served OpenAPI document, so a new route is covered as
//! soon as it is documented, and sends it once per credential: none, a browser session,
//! a token per scope, an expired token, a revoked token and a malformed one. Each route
//! is in one of three classes:
//! - **token routes** (the default): `read_api` or `api` for safe methods, `api` for the
//!   others. A token with the right scope gets exactly what the same user's session gets;
//!   a token without it 403; a dead or malformed token 401.
//! - **session routes** ([`SESSION_ONLY`]): sign-in, sudo, session management, password,
//!   email confirmation, notification settings, the event stream, every sudo-mode and
//!   administrator route. A live token is not a credential there: the answer is the
//!   anonymous one. A dead token gets that answer or 401.
//! - **own-credential routes** ([`OWN_CREDENTIALS`]): protocols with their own credentials
//!   (runner, trigger, registry token, package protocols, one-click unsubscribe). Only the
//!   universal rule is checked.
//!
//! Universal rule: a dead token, or one without an API scope, never gets more than an
//! anonymous caller.
use super::*;
use crate::identity::tests::TestSession;
use bigit_crypto::digest;
use secrecy::ExposeSecret;

/// Operations where tokens are not credentials (`METHOD path-template`; a trailing `*`
/// matches any suffix).
const SESSION_ONLY: &[&str] = &[
    // Public, pending sign-in and session lifecycle.
    "POST /api/v1/auth/*",
    "GET /api/v1/csrf",
    "GET /-/health",
    "GET /api/v1/openapi.json",
    "GET /api/v1/ssh_host_key",
    "GET /internal/registry/jwks",
    // Session-only by docs/API.md.
    "GET /-/events/stream",
    "GET /api/v1/user/notification_settings*",
    "PUT /api/v1/user/notification_settings",
    "* /api/v1/user/telegram*",
    "* /api/v1/user/mcp*",
    // Session management and credentials bound to the browser.
    "GET /api/v1/user/sessions",
    "DELETE /api/v1/user/sessions/{id}",
    "PUT /api/v1/user/password",
    "POST /api/v1/user/email/confirm",
    "GET /api/v1/user/webauthn",
    // Sudo mode (tokens never carry it).
    "POST /api/v1/user/email",
    "POST /api/v1/user/totp/*",
    "DELETE /api/v1/user/totp",
    "POST /api/v1/user/webauthn/*",
    "DELETE /api/v1/user/webauthn/{id}",
    "POST /api/v1/user/tokens",
    "DELETE /api/v1/user/tokens/{id}",
    "POST /api/v1/user/ssh_keys",
    "DELETE /api/v1/user/ssh_keys/{id}",
    "POST /api/v1/user/gpg_keys",
    "DELETE /api/v1/user/gpg_keys/{id}",
    "* /api/v1/projects/{id}/access_tokens*",
    "* /api/v1/projects/{id}/deploy_tokens*",
    // Values are shown only to a person who types their password.
    "POST /api/v1/projects/{id}/variables/{key}/reveal",
    "POST /api/v1/groups/{id}/variables/{key}/reveal",
    // Every administrator route (administrator in sudo mode).
    "* /api/v1/admin/*",
];

/// Protocol routes with their own credentials.
const OWN_CREDENTIALS: &[&str] = &[
    "* /api/v1/runner*",
    "POST /api/v1/mcp",
    "GET /-/registry/token",
    "POST /api/v1/projects/{id}/trigger/pipeline",
    "POST /api/v1/notifications/unsubscribe/{token}",
    // Package protocols: package scopes, deploy and job tokens, Basic auth.
    "* /api/v1/projects/{id}/packages/*",
];

fn matches(patterns: &[&str], method: &str, path: &str) -> bool {
    patterns.iter().any(|p| {
        let (m, template) = p.split_once(' ').unwrap();
        (m == "*" || m == method)
            && match template.strip_suffix('*') {
                Some(prefix) => path.starts_with(prefix),
                None => path == template,
            }
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Class {
    Token,
    Session,
    Own,
}

/// Fills a path template with values that reach the handlers: the test project and
/// group, and plausible values for every other parameter.
fn fill(template: &str, project: i64, group: i64, username: &str) -> String {
    let scope = if template.starts_with("/api/v1/groups/") {
        group
    } else {
        project
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let end = rest[start..].find('}').unwrap() + start;
        let value = match &rest[start + 1..end] {
            "id" | "project_id" => scope.to_string(),
            "sha" => "0".repeat(40),
            "ref" | "ref_name" | "tag" | "tag_name" | "name" | "slug" | "version" => "v1".into(),
            "file_path" | "path" | "artifact_path" | "file" | "filename" => "README.md".into(),
            "token" | "secret" | "trigger" => "a".repeat(43),
            "key" => "KEY".into(),
            "type" => "issue".into(),
            "username" => username.into(),
            _ => "1".into(),
        };
        out.push_str(&value);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// A fresh session of `user` for every request, so routes that end or rotate a session
/// cannot affect later requests.
async fn session_of(pool: &PgPool, user: i64) -> TestSession {
    let session = bigit_crypto::token().unwrap();
    let csrf = bigit_crypto::token().unwrap();
    sqlx::query!(
        "INSERT INTO sessions(user_id,token_hash,csrf_hash,mfa_verified,expires_at)
         VALUES ($1,$2,$3,true,now()+interval '1 day')",
        user,
        &digest(session.expose_secret())[..],
        &digest(csrf.expose_secret())[..]
    )
    .execute(pool)
    .await
    .unwrap();
    TestSession {
        user_id: user,
        cookie: format!(
            "__Host-bigit_session={}; __Host-bigit_csrf={}",
            session.expose_secret(),
            csrf.expose_secret()
        ),
        csrf: csrf.expose_secret().into(),
    }
}

/// Issues a token of `user` straight into the table: `state` is `live`, `expired` or
/// `revoked`.
pub(crate) async fn token_of(pool: &PgPool, user: i64, scopes: &[&str], state: &str) -> String {
    let raw = crate::tokens::issue_secret("bgt_").unwrap();
    let raw = raw.expose_secret();
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    sqlx::query!(
        "INSERT INTO personal_access_tokens(user_id,name,scopes,expires_at,token_prefix,token_hash,revoked_at,created_at)
         VALUES ($1,'walk',$2,CASE WHEN $4='expired' THEN now()-interval '1 day' ELSE now()+interval '1 day' END,
           $3,$5,CASE WHEN $4='revoked' THEN now() END,now()-interval '2 days')",
        user,
        &scopes,
        &raw[..8],
        state,
        &digest(raw)[..]
    )
    .execute(pool)
    .await
    .unwrap();
    raw.to_owned()
}

enum Credential<'a> {
    Anonymous,
    Session(&'a TestSession),
    /// Sent as `Authorization: Bearer` or, every other request, as `PRIVATE-TOKEN`.
    Token(&'a str, bool),
}

/// `app` is built once per test: building the router for every request would dominate
/// the walk's run time.
async fn send(app: &axum::Router, method: &str, uri: &str, credential: Credential<'_>) -> u16 {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    match credential {
        Credential::Anonymous => {}
        Credential::Session(s) => {
            builder = builder
                .header("origin", bigit_mail::origin())
                .header("cookie", &s.cookie)
                .header("x-csrf-token", &s.csrf);
        }
        // Token requests carry no Origin and no CSRF token: they need neither.
        Credential::Token(t, true) => {
            builder = builder.header("authorization", format!("Bearer {t}"))
        }
        Credential::Token(t, false) => builder = builder.header("private-token", t),
    }
    let body = if matches!(method, "GET" | "HEAD" | "DELETE") {
        Body::empty()
    } else {
        Body::from("{}")
    };
    app.clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap()
        .status()
        .as_u16()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn every_route_honours_token_scopes(
    options: sqlx::postgres::PgPoolOptions,
    connect: sqlx::postgres::PgConnectOptions,
) {
    let pool = crate::perf_tests::kept_pool(options, connect).await;
    let owner = crate::identity::tests::signed_in(&pool, false, false).await;
    let username = sqlx::query_scalar!(
        "SELECT username::text FROM users WHERE id=$1",
        owner.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .unwrap();
    let group = ok(request(
        &pool,
        "POST",
        "/groups",
        Some(&owner),
        None,
        json!({"name":"Walk","path":"walk"}),
    )
    .await)
    .await;
    let project = ok(request(
        &pool,
        "POST",
        "/projects",
        Some(&owner),
        None,
        json!({"name":"Code","path":"code","namespace_id":group["namespace_id"],"visibility":"private"}),
    )
    .await)
    .await;
    let (group, project) = (
        group["id"].as_i64().unwrap(),
        project["id"].as_i64().unwrap(),
    );

    let api = token_of(&pool, owner.user_id, &["api"], "live").await;
    let read_api = token_of(&pool, owner.user_id, &["read_api"], "live").await;
    let other_scopes = [
        "read_repository",
        "write_repository",
        "read_registry",
        "write_registry",
        "read_package",
        "write_package",
    ];
    let mut no_api = Vec::new();
    for scope in other_scopes {
        no_api.push(token_of(&pool, owner.user_id, &[scope], "live").await);
    }
    let expired = token_of(&pool, owner.user_id, &["api"], "expired").await;
    let revoked = token_of(&pool, owner.user_id, &["api"], "revoked").await;
    let malformed = "bgt_short".to_string();

    let schema: Value = {
        let r = request(&pool, "GET", "/openapi.json", None, None, Value::Null).await;
        serde_json::from_slice(&to_bytes(r.into_body(), 8 << 20).await.unwrap()).unwrap()
    };
    let mut operations = Vec::new();
    for (template, item) in schema["paths"].as_object().unwrap() {
        for method in ["get", "post", "put", "patch", "delete"] {
            if item.get(method).is_some() {
                operations.push((method.to_ascii_uppercase(), template.clone()));
            }
        }
    }
    assert!(operations.len() > 300, "the walk must cover the whole API");

    let app = routes::app().layer(Extension(pool.clone()));
    let mut failures = Vec::new();
    let mut counts = [0usize; 3];
    for (i, (method, template)) in operations.iter().enumerate() {
        let class = if matches(SESSION_ONLY, method, template) {
            Class::Session
        } else if matches(OWN_CREDENTIALS, method, template) {
            Class::Own
        } else {
            Class::Token
        };
        counts[class as usize] += 1;
        let uri = fill(template, project, group, &username);
        let bearer = i % 2 == 0;
        let anonymous = send(&app, method, &uri, Credential::Anonymous).await;
        let session = send(
            &app,
            method,
            &uri,
            Credential::Session(&session_of(&pool, owner.user_id).await),
        )
        .await;
        let as_token = |t| Credential::Token(t, bearer);
        let with_api = send(&app, method, &uri, as_token(&api)).await;
        let with_read = send(&app, method, &uri, as_token(&read_api)).await;
        let mut dead = Vec::new();
        for t in no_api.iter().chain([&expired, &revoked, &malformed]) {
            dead.push((t.as_str(), send(&app, method, &uri, as_token(t)).await));
        }
        let mut check = |ok: bool, what: String| {
            if !ok {
                failures.push(format!("{method} {template} ({class:?}): {what}"));
            }
        };
        let safe = method == "GET";
        // Universal: a token without an API scope, or a dead one, is never worth more than
        // no credential at all.
        for (t, status) in &dead {
            let label = if *t == expired {
                "expired"
            } else if *t == revoked {
                "revoked"
            } else if *t == malformed {
                "malformed"
            } else {
                "non-API scope"
            };
            check(
                !(200..300).contains(status) || (200..300).contains(&anonymous),
                format!("{label} token got {status} (anonymous {anonymous})"),
            );
        }
        match class {
            Class::Own => {}
            Class::Session => {
                for (label, status) in [("api", with_api), ("read_api", with_read)] {
                    check(
                        status == anonymous,
                        format!("{label} token got {status}, anonymous {anonymous}"),
                    );
                }
                // Routes behind the namespace extractor check the token before they ask
                // for sudo, so a dead one is refused outright.
                for (t, status) in &dead {
                    check(
                        *status == anonymous || *status == 401,
                        format!("token {} got {status}, anonymous {anonymous}", &t[..8]),
                    );
                }
            }
            Class::Token => {
                check(
                    with_api == session,
                    format!("api token got {with_api}, session {session}"),
                );
                let read_expected = if safe { session } else { 403 };
                check(
                    with_read == read_expected,
                    format!("read_api token got {with_read}, expected {read_expected}"),
                );
                for (t, status) in &dead {
                    let expected = if no_api.iter().any(|n| n == t) {
                        403
                    } else {
                        401
                    };
                    check(
                        *status == expected,
                        format!("token {} got {status}, expected {expected}", &t[..8]),
                    );
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} operations (token {}, session {}, own {}) broke the token rules:\n{}",
        failures.len(),
        operations.len(),
        counts[0],
        counts[1],
        counts[2],
        failures.join("\n")
    );
    // The walk used the live tokens: their use is recorded, once.
    let used = sqlx::query_scalar!(
        "SELECT count(*) FROM personal_access_tokens WHERE user_id=$1 AND last_used_at IS NOT NULL",
        owner.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(used.unwrap_or(0) >= 2);
    pool.close().await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn current_user_accepts_tokens(
    options: sqlx::postgres::PgPoolOptions,
    connect: sqlx::postgres::PgConnectOptions,
) {
    let pool = crate::perf_tests::kept_pool(options, connect).await;
    let app = routes::app().layer(Extension(pool.clone()));
    let s = crate::identity::tests::signed_in(&pool, false, false).await;
    for (scopes, method, path, status) in [
        (&["read_api"][..], "GET", "/user", 200),
        (&["api"][..], "GET", "/user", 200),
        (&["read_repository"][..], "GET", "/user", 403),
        (&["read_api"][..], "PATCH", "/user", 403),
        // A token is never a session: no sudo, no session list.
        (&["api"][..], "POST", "/auth/sudo", 403),
        (&["api"][..], "GET", "/user/sessions", 401),
        // Sudo-mode routes answer as for an anonymous caller (no Origin: 403).
        (&["api"][..], "POST", "/user/tokens", 403),
    ] {
        let token = token_of(&pool, s.user_id, scopes, "live").await;
        let uri = format!("/api/v1{path}");
        let got = send(&app, method, &uri, Credential::Token(&token, true)).await;
        assert_eq!(got, status, "{scopes:?} {method} {path}");
    }
    let token = token_of(&pool, s.user_id, &["read_api"], "live").await;
    let r = request(&pool, "GET", "/user", None, Some(&token), Value::Null).await;
    assert_eq!(ok(r).await["id"], s.user_id);
    // Use is recorded at most every ten minutes, not on every request.
    let before = sqlx::query_scalar!(
        "SELECT last_used_at::text FROM personal_access_tokens WHERE token_hash=$1",
        &digest(&token)[..]
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(before.is_some());
    request(&pool, "GET", "/user", None, Some(&token), Value::Null).await;
    let after = sqlx::query_scalar!(
        "SELECT last_used_at::text FROM personal_access_tokens WHERE token_hash=$1",
        &digest(&token)[..]
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(before, after);
    // Blocked users and due 2FA enrollment make the token unusable.
    sqlx::query!("UPDATE users SET state='blocked' WHERE id=$1", s.user_id)
        .execute(&pool)
        .await
        .unwrap();
    let r = request(&pool, "GET", "/user", None, Some(&token), Value::Null).await;
    assert_eq!(r.status(), 401);
    pool.close().await;
}

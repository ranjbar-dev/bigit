//! Registry against a real Postgres and the process's temporary storage root: the token
//! service and its authorization matrix, JWT verification, the OCI distribution protocol,
//! caps, garbage collection (including the race with a concurrent push), cleanup
//! policies, scans with a fake scanner, cosign verification for both key types and the
//! signed-image policy, and the UI API's authorization matrix.
//!
//! Every test pushes content containing a fresh UUID: blob files are shared by all tests
//! of the process (content-addressed), databases are not.
use super::{Registry, Scanner, State, tasks};
use crate::identity::tests::{TestSession, argon_serial, signed_in};
use axum::{
    Extension,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_db::{PgPool, namespaces as ns};
use bigit_registry::{
    Digest, cosign, manifest,
    token::{self as jwt, Access, Action, Principal},
};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tower::ServiceExt;

const SERVICE: &str = "registry.test";

fn signing_key() -> String {
    use p256::{elliptic_curve::Generate, pkcs8::EncodePrivateKey};
    p256::SecretKey::generate()
        .to_pkcs8_pem(p256::pkcs8::LineEnding::LF)
        .unwrap()
        .to_string()
}

fn registry() -> Registry {
    Arc::new(State::new(&signing_key(), None, SERVICE.into(), &bigit_mail::origin()).unwrap())
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
    fn code(&self) -> String {
        self.json()["errors"][0]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
}

async fn reply(resp: axum::response::Response) -> Reply {
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = to_bytes(resp.into_body(), 1 << 26).await.unwrap().to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

/// A request to the registry listener.
async fn oci(
    pool: &PgPool,
    reg: &Registry,
    method: &str,
    path: &str,
    token: Option<&str>,
    headers: &[(&str, String)],
    body: Vec<u8>,
) -> Reply {
    let mut b = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    for (k, v) in headers {
        b = b.header(*k, v);
    }
    reply(
        super::oci::router(reg.clone(), pool.clone())
            .oneshot(b.body(Body::from(body)).unwrap())
            .await
            .unwrap(),
    )
    .await
}

/// A request to the API router (the token endpoint, JWKS and the UI API).
async fn http(
    pool: &PgPool,
    reg: Option<&Registry>,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    headers: &[(&str, String)],
    body: Value,
) -> Reply {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("origin", bigit_mail::origin())
        .header("content-type", "application/json");
    if let Some(s) = session {
        b = b
            .header("cookie", &s.cookie)
            .header("x-csrf-token", &s.csrf);
    }
    for (k, v) in headers {
        b = b.header(*k, v);
    }
    let mut app = crate::routes::app().layer(Extension(pool.clone()));
    if let Some(r) = reg {
        app = app.layer(Extension(r.clone()));
    }
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    reply(app.oneshot(b.body(body).unwrap()).await.unwrap()).await
}

fn basic(login: &str, secret: &str) -> (&'static str, String) {
    (
        "authorization",
        format!("Basic {}", STANDARD.encode(format!("{login}:{secret}"))),
    )
}

/// Ask the token endpoint; returns the status, the token and the granted access.
async fn token(
    pool: &PgPool,
    reg: &Registry,
    login: &str,
    secret: &str,
    scopes: &[&str],
) -> (StatusCode, Option<String>, Vec<Value>) {
    let mut query = format!("service={SERVICE}");
    for s in scopes {
        query.push_str(&format!("&scope={s}"));
    }
    let r = http(
        pool,
        Some(reg),
        "GET",
        &format!("/-/registry/token?{query}"),
        None,
        &[basic(login, secret)],
        Value::Null,
    )
    .await;
    let token = r.json()["token"].as_str().map(str::to_owned);
    let access = token
        .as_deref()
        .map(|t| {
            let payload = t.split('.').nth(1).unwrap();
            let claims: Value = serde_json::from_slice(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(payload)
                    .unwrap(),
            )
            .unwrap();
            claims["access"].as_array().cloned().unwrap_or_default()
        })
        .unwrap_or_default();
    (r.status, token, access)
}

fn actions(access: &[Value], name: &str) -> Vec<String> {
    access
        .iter()
        .filter(|a| a["name"] == name)
        .flat_map(|a| a["actions"].as_array().cloned().unwrap_or_default())
        .map(|a| a.as_str().unwrap().to_owned())
        .collect()
}

/// A personal access token for `user`.
async fn pat(pool: &PgPool, user: i64, scopes: &[&str]) -> String {
    let secret = format!("bgt_{}", uuid::Uuid::new_v4().simple());
    let hash = bigit_crypto::digest(&secret);
    let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_owned()).collect();
    let expires = time::OffsetDateTime::now_utc().unix_timestamp() + 86_400;
    bigit_db::tokens::issue(
        pool,
        user,
        "registry",
        &scopes,
        expires,
        &secret[..8],
        &hash,
    )
    .await
    .unwrap()
    .unwrap();
    secret
}

/// A deploy token (bot user) for `project`.
async fn deploy_token(pool: &PgPool, project: i64, scopes: &[&str]) -> String {
    let secret = format!("bgd_{}", uuid::Uuid::new_v4().simple());
    let hash = bigit_crypto::digest(&secret);
    let bot = format!("deploy_{}", uuid::Uuid::new_v4().simple());
    let user = sqlx::query!(
        "INSERT INTO users(username,email,name,is_bot,state) VALUES($1::text,$1::text||'@bots.test',$1::text,true,'active') RETURNING id",
        bot
    )
    .fetch_one(pool)
    .await
    .unwrap()
    .id;
    let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_owned()).collect();
    sqlx::query!(
        "INSERT INTO repository_tokens(project_id,user_id,kind,name,token_hash,token_prefix,scopes,expires_at)
 VALUES($1,$2,'deploy','deploy',$3,$4,$5,now()+interval '1 day')",
        project,
        user,
        &hash[..],
        &secret[..8],
        &scopes
    )
    .execute(pool)
    .await
    .unwrap();
    secret
}

/// A running CI job of `project` started by `user`, and its `CI_JOB_TOKEN`.
async fn job_token(pool: &PgPool, project: i64, user: i64) -> (i64, String) {
    let pipeline = sqlx::query!(
        "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
 VALUES($1,1,'main',repeat('a',40),'push','running','{}',$2) RETURNING id",
        project,
        user
    )
    .fetch_one(pool)
    .await
    .unwrap()
    .id;
    let stage = sqlx::query!(
        "INSERT INTO ci_stages(pipeline_id,name,position,status) VALUES($1,'build',0,'running') RETURNING id",
        pipeline
    )
    .fetch_one(pool)
    .await
    .unwrap()
    .id;
    let job = sqlx::query!(
        "INSERT INTO ci_jobs(pipeline_id,project_id,stage_id,stage_position,name,status,when_,spec,user_id)
 VALUES($1,$2,$3,0,'build','running','on_success','{}',$4) RETURNING id",
        pipeline,
        project,
        stage,
        user
    )
    .fetch_one(pool)
    .await
    .unwrap()
    .id;
    let secret = format!("bgj_{}", uuid::Uuid::new_v4().simple());
    let hash = bigit_crypto::digest(&secret);
    let mut conn = pool.acquire().await.unwrap();
    bigit_db::ci::runners::issue_job_token(
        &mut conn,
        job,
        project,
        user,
        &hash,
        &secret[..8],
        3600,
    )
    .await
    .unwrap();
    (job, secret)
}

struct Fixture {
    group: i64,
    project: i64,
    path: String,
    owner: TestSession,
    maintainer: TestSession,
    developer: TestSession,
    reporter: TestSession,
    guest: TestSession,
    outsider: TestSession,
}

async fn fixture(pool: &PgPool) -> Fixture {
    let owner = signed_in(pool, false, false).await;
    let group_path = format!("g{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let group = ns::create_group(pool, owner.user_id, None, group_path.clone(), &group_path)
        .await
        .unwrap();
    let group_id = group.id;
    let project = ns::create_project(
        pool,
        owner.user_id,
        group,
        "App".into(),
        "app",
        "private".into(),
    )
    .await
    .unwrap();
    let mut users = Vec::new();
    for level in [40, 30, 20, 10] {
        let user = signed_in(pool, false, false).await;
        ns::add_member(pool, owner.user_id, "group", group_id, user.user_id, level)
            .await
            .unwrap()
            .unwrap();
        users.push(user);
    }
    let guest = users.pop().unwrap();
    let reporter = users.pop().unwrap();
    let developer = users.pop().unwrap();
    let maintainer = users.pop().unwrap();
    Fixture {
        group: group_id,
        project: project.id,
        path: project.full_path,
        owner,
        maintainer,
        developer,
        reporter,
        guest,
        outsider: signed_in(pool, false, false).await,
    }
}

fn scope(name: &str, actions: &str) -> String {
    format!("repository:{name}:{actions}")
}

/// A token with exactly `actions` on `name` (bypassing the token endpoint).
fn direct(
    reg: &Registry,
    name: &str,
    project: i64,
    actions: &[Action],
    principal: Principal,
) -> String {
    let set: BTreeSet<Action> = actions.iter().copied().collect();
    super::token::sign(
        reg,
        "test",
        vec![Access::repository(name, project, &set)],
        principal,
        300,
    )
    .unwrap()
    .0
}

fn user(id: i64) -> Principal {
    Principal {
        user_id: Some(id),
        job_id: None,
        scanner: false,
    }
}

/// An image: config, one layer and the manifest.
struct Image {
    config: Vec<u8>,
    layer: Vec<u8>,
    manifest: Vec<u8>,
    digest: Digest,
}

fn descriptor(media_type: &str, bytes: &[u8]) -> Value {
    json!({"mediaType": media_type, "digest": Digest::of(bytes).to_string(), "size": bytes.len()})
}

fn image(arch: &str) -> Image {
    let unique = uuid::Uuid::new_v4().to_string();
    let config = serde_json::to_vec(&json!({
        "architecture": arch, "os": "linux", "created": "2026-01-01T00:00:00Z",
        "config": {"Labels": {"build": unique}},
        "rootfs": {"type": "layers", "diff_ids": []}
    }))
    .unwrap();
    let layer = format!("layer-{unique}").into_bytes();
    let manifest = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "mediaType": manifest::OCI_MANIFEST,
        "config": descriptor(manifest::OCI_CONFIG, &config),
        "layers": [descriptor("application/vnd.oci.image.layer.v1.tar+gzip", &layer)]
    }))
    .unwrap();
    Image {
        digest: Digest::of(&manifest),
        config,
        layer,
        manifest,
    }
}

async fn push_blob(pool: &PgPool, reg: &Registry, token: &str, name: &str, bytes: &[u8]) -> Reply {
    let digest = Digest::of(bytes);
    oci(
        pool,
        reg,
        "POST",
        &format!("/v2/{name}/blobs/uploads/?digest={digest}"),
        Some(token),
        &[("content-type", "application/octet-stream".into())],
        bytes.to_vec(),
    )
    .await
}

async fn put_manifest(
    pool: &PgPool,
    reg: &Registry,
    token: &str,
    name: &str,
    reference: &str,
    media_type: &str,
    bytes: &[u8],
) -> Reply {
    oci(
        pool,
        reg,
        "PUT",
        &format!("/v2/{name}/manifests/{reference}"),
        Some(token),
        &[("content-type", media_type.into())],
        bytes.to_vec(),
    )
    .await
}

async fn push_image(
    pool: &PgPool,
    reg: &Registry,
    token: &str,
    name: &str,
    tag: &str,
    img: &Image,
) {
    for blob in [&img.config, &img.layer] {
        let r = push_blob(pool, reg, token, name, blob).await;
        assert_eq!(
            r.status,
            StatusCode::CREATED,
            "{}",
            String::from_utf8_lossy(&r.body)
        );
    }
    let r = put_manifest(
        pool,
        reg,
        token,
        name,
        tag,
        manifest::OCI_MANIFEST,
        &img.manifest,
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
}

// ---------------------------------------------------------------------------------------
// Token service.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn token_authorization_matrix(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let all = scope(&name, "pull,push,delete");
    // Anonymous: a Basic challenge, never a token (no anonymous pulls).
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("/-/registry/token?service={SERVICE}&scope={all}"),
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.header("www-authenticate").unwrap().starts_with("Basic "));
    // Unknown service.
    let secret = pat(&pool, f.maintainer.user_id, &["write_registry"]).await;
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        "/-/registry/token?service=other.test",
        None,
        &[basic("x", &secret)],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // Roles: Reporter pull, Developer push, Maintainer delete; others nothing.
    for (who, expected) in [
        (&f.outsider, vec![]),
        (&f.guest, vec![]),
        (&f.reporter, vec!["pull"]),
        (&f.developer, vec!["pull", "push"]),
        (&f.maintainer, vec!["pull", "push", "delete"]),
        (&f.owner, vec!["pull", "push", "delete"]),
    ] {
        let secret = pat(&pool, who.user_id, &["write_registry"]).await;
        let (status, token, access) = token(&pool, &reg, "anyone", &secret, &[&all]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(token.is_some());
        let mut got = actions(&access, &name);
        got.sort();
        let mut want: Vec<String> = expected.iter().map(|s| (*s).to_owned()).collect();
        want.sort();
        assert_eq!(got, want);
    }
    // Scopes limit tokens: read_registry pulls only; read_api is not a registry scope.
    let read = pat(&pool, f.maintainer.user_id, &["read_registry"]).await;
    let (_, _, access) = token(&pool, &reg, "x", &read, &[&all]).await;
    assert_eq!(actions(&access, &name), ["pull"]);
    let api = pat(&pool, f.maintainer.user_id, &["read_api"]).await;
    assert_eq!(
        token(&pool, &reg, "x", &api, &[&all]).await.0,
        StatusCode::UNAUTHORIZED
    );
    // Unknown tokens are rejected.
    assert_eq!(
        token(
            &pool,
            &reg,
            "x",
            "bgt_00000000000000000000000000000000",
            &[&all]
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    // Deploy tokens: their scopes, their project only.
    let deploy = deploy_token(&pool, f.project, &["read_registry"]).await;
    let other = fixture(&pool).await;
    let foreign = format!("{}/web", other.path);
    let (_, _, access) = token(
        &pool,
        &reg,
        "deploy",
        &deploy,
        &[&all, &scope(&foreign, "pull")],
    )
    .await;
    assert_eq!(actions(&access, &name), ["pull"]);
    assert!(actions(&access, &foreign).is_empty());
    // CI_JOB_TOKEN: only as gitlab-ci-token; pull and push to its own project.
    let (_, job) = job_token(&pool, f.project, f.developer.user_id).await;
    assert_eq!(
        token(&pool, &reg, "someone", &job, &[&all]).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (_, _, access) = token(
        &pool,
        &reg,
        "gitlab-ci-token",
        &job,
        &[&all, &scope(&foreign, "pull")],
    )
    .await;
    assert_eq!(actions(&access, &name), ["pull", "push"]);
    assert!(actions(&access, &foreign).is_empty());
    // Password login for an account without a second factor.
    let _argon = argon_serial().await;
    let username = sqlx::query!(
        "SELECT username::text AS \"u!\" FROM users WHERE id=$1",
        f.reporter.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .u;
    let hash = bigit_crypto::hash_password(SecretString::from("correct horse battery"))
        .await
        .unwrap();
    sqlx::query!(
        "UPDATE users SET password_hash=$2 WHERE id=$1",
        f.reporter.user_id,
        secrecy::ExposeSecret::expose_secret(&hash)
    )
    .execute(&pool)
    .await
    .unwrap();
    let (status, _, access) = token(&pool, &reg, &username, "correct horse battery", &[&all]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(actions(&access, &name), ["pull"]);
    assert_eq!(
        token(&pool, &reg, &username, "wrong", &[&all]).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn jwt_verification_and_jwks(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    // /v2/ without a token: the Bearer challenge.
    let r = oci(&pool, &reg, "GET", "/v2/", None, &[], vec![]).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let challenge = r.header("www-authenticate").unwrap().to_owned();
    assert!(challenge.contains(&format!(
        "realm=\"{}/-/registry/token\"",
        bigit_mail::origin()
    )));
    assert!(challenge.contains(&format!("service=\"{SERVICE}\"")));
    assert_eq!(r.code(), "UNAUTHORIZED");
    assert_eq!(
        r.header("docker-distribution-api-version"),
        Some("registry/2.0")
    );
    // A repository request without a token names the needed scope.
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/tags/list"),
        None,
        &[],
        vec![],
    )
    .await;
    assert!(
        r.header("www-authenticate")
            .unwrap()
            .contains(&format!("scope=\"repository:{name}:pull\""))
    );
    let good = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull],
        user(f.reporter.user_id),
    );
    assert_eq!(
        oci(&pool, &reg, "GET", "/v2/", Some(&good), &[], vec![])
            .await
            .status,
        StatusCode::OK
    );
    // A token from another key, a tampered one and an alg=none one are refused.
    let other = registry();
    let forged = direct(
        &other,
        &name,
        f.project,
        &[Action::Pull],
        user(f.reporter.user_id),
    );
    assert_eq!(
        oci(&pool, &reg, "GET", "/v2/", Some(&forged), &[], vec![])
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let parts: Vec<&str> = good.split('.').collect();
    let none = format!(
        "{}.{}.",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#),
        parts[1]
    );
    assert_eq!(
        oci(&pool, &reg, "GET", "/v2/", Some(&none), &[], vec![])
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let tampered = format!("{}.{}x.{}", parts[0], parts[1], parts[2]);
    assert_eq!(
        oci(&pool, &reg, "GET", "/v2/", Some(&tampered), &[], vec![])
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    // A token for one repository grants nothing on another, nor on the same name once it
    // resolves to another project.
    let elsewhere = format!("{}/other", f.path);
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{elsewhere}/tags/list"),
        Some(&good),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let wrong_project = direct(
        &reg,
        &name,
        f.project + 1000,
        &[Action::Pull],
        user(f.reporter.user_id),
    );
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/tags/list"),
        Some(&wrong_project),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    // JWKS: the current key, kid = RFC 7638 thumbprint.
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        "/internal/registry/jwks",
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let keys = r.json()["keys"].as_array().cloned().unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["kid"], reg.issuer.kid());
    assert_eq!(keys[0]["kid"], jwt::thumbprint(&reg.issuer.verifying_key()));
    assert_eq!(keys[0]["alg"], "ES256");
    // Without a configured key the registry endpoints do not exist.
    let r = http(
        &pool,
        None,
        "GET",
        "/internal/registry/jwks",
        None,
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------------------
// Protocol.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn push_pull_and_content_management(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let pull = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull],
        user(f.reporter.user_id),
    );
    let img = image("amd64");
    // Monolithic config upload; chunked layer upload with a status check.
    assert_eq!(
        push_blob(&pool, &reg, &push, &name, &img.config)
            .await
            .status,
        StatusCode::CREATED
    );
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{name}/blobs/uploads/"),
        Some(&push),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    let location = r.header("location").unwrap().to_owned();
    assert_eq!(r.header("range"), Some("0-0"));
    let (a, b) = img.layer.split_at(5);
    let r = oci(
        &pool,
        &reg,
        "PATCH",
        &location,
        Some(&push),
        &[
            ("content-range", format!("0-{}", a.len() - 1)),
            ("content-length", a.len().to_string()),
        ],
        a.to_vec(),
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    assert_eq!(r.header("range"), Some("0-4"));
    // Out-of-order chunks are refused and change nothing.
    let r = oci(
        &pool,
        &reg,
        "PATCH",
        &location,
        Some(&push),
        &[("content-range", "9-10".into())],
        b"xx".to_vec(),
    )
    .await;
    assert_eq!(r.status, StatusCode::RANGE_NOT_SATISFIABLE);
    let r = oci(&pool, &reg, "GET", &location, Some(&push), &[], vec![]).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(r.header("range"), Some("0-4"));
    // A reader cannot write to the upload.
    let r = oci(
        &pool,
        &reg,
        "PATCH",
        &location,
        Some(&pull),
        &[],
        b.to_vec(),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = oci(
        &pool,
        &reg,
        "PATCH",
        &location,
        Some(&push),
        &[],
        b.to_vec(),
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    let digest = Digest::of(&img.layer);
    let r = oci(
        &pool,
        &reg,
        "PUT",
        &format!("{location}?digest={digest}"),
        Some(&push),
        &[],
        vec![],
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    assert_eq!(
        r.header("docker-content-digest"),
        Some(digest.to_string().as_str())
    );
    // A wrong digest fails the upload.
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{name}/blobs/uploads/?digest={}", Digest::of(b"other")),
        Some(&push),
        &[],
        b"content".to_vec(),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.code(), "DIGEST_INVALID");
    // Blob reads: whole, ranged, HEAD.
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/blobs/{digest}"),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body, img.layer);
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/blobs/{digest}"),
        Some(&pull),
        &[("range", "bytes=2-4".into())],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(r.body, img.layer[2..5]);
    assert_eq!(
        r.header("content-range"),
        Some(format!("bytes 2-4/{}", img.layer.len()).as_str())
    );
    let r = oci(
        &pool,
        &reg,
        "HEAD",
        &format!("/v2/{name}/blobs/{digest}"),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.header("content-length"),
        Some(img.layer.len().to_string().as_str())
    );
    // Schema 1 and manifests naming missing blobs are refused.
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        "old",
        "application/vnd.docker.distribution.manifest.v1+prettyjws",
        br#"{"schemaVersion":1}"#,
    )
    .await;
    assert_eq!(r.code(), "MANIFEST_INVALID");
    let missing = serde_json::to_vec(&json!({
        "schemaVersion": 2, "mediaType": manifest::OCI_MANIFEST,
        "config": descriptor(manifest::OCI_CONFIG, &img.config),
        "layers": [descriptor("application/vnd.oci.image.layer.v1.tar", b"never uploaded")]
    }))
    .unwrap();
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        "broken",
        manifest::OCI_MANIFEST,
        &missing,
    )
    .await;
    assert_eq!(r.code(), "MANIFEST_BLOB_UNKNOWN");
    // Manifest by tag; reads by tag and digest.
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        "v1",
        manifest::OCI_MANIFEST,
        &img.manifest,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(
        r.header("docker-content-digest"),
        Some(img.digest.to_string().as_str())
    );
    for reference in ["v1".to_owned(), img.digest.to_string()] {
        let r = oci(
            &pool,
            &reg,
            "GET",
            &format!("/v2/{name}/manifests/{reference}"),
            Some(&pull),
            &[],
            vec![],
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.body, img.manifest);
        assert_eq!(r.header("content-type"), Some(manifest::OCI_MANIFEST));
        let r = oci(
            &pool,
            &reg,
            "HEAD",
            &format!("/v2/{name}/manifests/{reference}"),
            Some(&pull),
            &[],
            vec![],
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.is_empty());
    }
    // Tags with pagination.
    for t in ["v2", "v3"] {
        put_manifest(
            &pool,
            &reg,
            &push,
            &name,
            t,
            manifest::OCI_MANIFEST,
            &img.manifest,
        )
        .await;
    }
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/tags/list?n=2"),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.json()["tags"], json!(["v1", "v2"]));
    assert!(r.header("link").unwrap().contains("last=v2"));
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/tags/list?n=2&last=v2"),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.json()["tags"], json!(["v3"]));
    assert!(r.header("link").is_none());
    // Referrers: a subject's artifacts, filtered by artifactType; OCI-Subject on push.
    let empty = b"{}".to_vec();
    push_blob(&pool, &reg, &push, &name, &empty).await;
    let note = format!("note-{}", uuid::Uuid::new_v4()).into_bytes();
    push_blob(&pool, &reg, &push, &name, &note).await;
    let artifact = serde_json::to_vec(&json!({
        "schemaVersion": 2, "mediaType": manifest::OCI_MANIFEST,
        "artifactType": "application/vnd.example.sbom",
        "config": descriptor(manifest::OCI_EMPTY, &empty),
        "layers": [descriptor("text/plain", &note)],
        "subject": descriptor(manifest::OCI_MANIFEST, &img.manifest)
    }))
    .unwrap();
    let artifact_digest = Digest::of(&artifact);
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        &artifact_digest.to_string(),
        manifest::OCI_MANIFEST,
        &artifact,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(
        r.header("oci-subject"),
        Some(img.digest.to_string().as_str())
    );
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/referrers/{}", img.digest),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(
        r.json()["manifests"][0]["digest"],
        artifact_digest.to_string()
    );
    assert_eq!(
        r.json()["manifests"][0]["artifactType"],
        "application/vnd.example.sbom"
    );
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/referrers/{}?artifactType=other", img.digest),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.json()["manifests"], json!([]));
    assert_eq!(r.header("oci-filters-applied"), Some("artifactType"));
    // Blobs are per repository: another repository of the same project cannot read the
    // layer until it is mounted, and mounting needs pull on the source.
    let api = format!("{}/api", f.path);
    let both = super::token::sign(
        &reg,
        "test",
        vec![
            Access::repository(
                &api,
                f.project,
                &BTreeSet::from([Action::Pull, Action::Push]),
            ),
            Access::repository(&name, f.project, &BTreeSet::from([Action::Pull])),
        ],
        user(f.developer.user_id),
        300,
    )
    .unwrap()
    .0;
    let only_api = direct(
        &reg,
        &api,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{api}/blobs/{digest}"),
        Some(&only_api),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.code(), "BLOB_UNKNOWN");
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{api}/blobs/uploads/?mount={digest}&from={name}"),
        Some(&only_api),
        &[],
        vec![],
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "the token never asked for the source"
    );
    let refused = super::token::sign(
        &reg,
        "test",
        vec![
            Access::repository(
                &api,
                f.project,
                &BTreeSet::from([Action::Pull, Action::Push]),
            ),
            Access::repository(&name, f.project, &BTreeSet::new()),
        ],
        user(f.developer.user_id),
        300,
    )
    .unwrap()
    .0;
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{api}/blobs/uploads/?mount={digest}&from={name}"),
        Some(&refused),
        &[],
        vec![],
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::ACCEPTED,
        "pull on the source refused: a plain upload"
    );
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{api}/blobs/uploads/?mount={digest}&from={name}"),
        Some(&both),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{api}/blobs/{digest}"),
        Some(&only_api),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    // An anonymous mount request is challenged for both repositories.
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{api}/blobs/uploads/?mount={digest}&from={name}"),
        None,
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.header("www-authenticate").unwrap().contains(&format!(
        "scope=\"repository:{api}:pull,push repository:{name}:pull\""
    )));
    // The catalog is disabled.
    let r = oci(&pool, &reg, "GET", "/v2/_catalog", Some(&pull), &[], vec![]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // Deletes need the delete action.
    let r = oci(
        &pool,
        &reg,
        "DELETE",
        &format!("/v2/{name}/manifests/v3"),
        Some(&push),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let delete = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Delete],
        user(f.maintainer.user_id),
    );
    let r = oci(
        &pool,
        &reg,
        "DELETE",
        &format!("/v2/{name}/manifests/v3"),
        Some(&delete),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/manifests/v3"),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.code(), "MANIFEST_UNKNOWN");
    // A blob a manifest uses cannot be deleted; after the manifest goes, it can.
    let r = oci(
        &pool,
        &reg,
        "DELETE",
        &format!("/v2/{name}/blobs/{digest}"),
        Some(&delete),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.code(), "DENIED");
    let r = oci(
        &pool,
        &reg,
        "DELETE",
        &format!("/v2/{name}/manifests/{}", img.digest),
        Some(&delete),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/manifests/v1"),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.code(), "MANIFEST_UNKNOWN", "tags go with their manifest");
    let r = oci(
        &pool,
        &reg,
        "DELETE",
        &format!("/v2/{name}/blobs/{digest}"),
        Some(&delete),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    let r = oci(
        &pool,
        &reg,
        "HEAD",
        &format!("/v2/{name}/blobs/{digest}"),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // Deletes are audited.
    let audited = sqlx::query!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE action IN ('registry.manifest_delete','registry.tag_delete') AND entity_id=$1"#,
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .n;
    assert_eq!(audited, 2);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn caps_and_registry_switch(pool: PgPool) {
    let mut state =
        State::new(&signing_key(), None, SERVICE.into(), &bigit_mail::origin()).unwrap();
    state.max_blob = 16;
    let reg: Registry = Arc::new(state);
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    // Blob size cap, declared and streamed.
    let big = vec![7u8; 32];
    let r = push_blob(&pool, &reg, &push, &name, &big).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(r.code(), "SIZE_INVALID");
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{name}/blobs/uploads/"),
        Some(&push),
        &[],
        vec![],
    )
    .await;
    let location = r.header("location").unwrap().to_owned();
    let stream = Body::from_stream(futures_util::stream::iter(vec![Ok::<_, std::io::Error>(
        axum::body::Bytes::from(big.clone()),
    )]));
    let resp = super::oci::router(reg.clone(), pool.clone())
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri(&location)
                .header("authorization", format!("Bearer {push}"))
                .body(stream)
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    // The upload survives at its last good offset.
    let r = oci(&pool, &reg, "GET", &location, Some(&push), &[], vec![]).await;
    assert_eq!(r.header("range"), Some("0-0"));
    // Manifest size cap.
    let huge = vec![b' '; manifest::MAX_MANIFEST_BYTES + 1];
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        "huge",
        manifest::OCI_MANIFEST,
        &huge,
    )
    .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    // Invalid names and digests.
    let r = oci(
        &pool,
        &reg,
        "GET",
        "/v2/UPPER/case/tags/list",
        Some(&push),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.code(), "NAME_INVALID");
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/blobs/sha512:{}", "a".repeat(128)),
        Some(&push),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.code(), "DIGEST_INVALID");
    // With the registry switched off the repository is unknown, even with a token.
    sqlx::query!(
        "UPDATE projects SET registry_enabled=false WHERE id=$1",
        f.project
    )
    .execute(&pool)
    .await
    .unwrap();
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/tags/list"),
        Some(&push),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.code(), "NAME_UNKNOWN");
    let secret = pat(&pool, f.maintainer.user_id, &["write_registry"]).await;
    let (_, _, access) = token(&pool, &reg, "x", &secret, &[&scope(&name, "pull")]).await;
    assert!(access.is_empty());
}

// ---------------------------------------------------------------------------------------
// Garbage collection and cleanup.

async fn blob_file_exists(digest: &Digest) -> bool {
    use bigit_storage::{Storage, StorageKey};
    crate::uploads::storage()
        .await
        .unwrap()
        .exists(&StorageKey::registry_blob(&digest.sha256()))
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn garbage_collection_and_the_push_race(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let kept = image("amd64");
    let dropped = image("arm64");
    push_image(&pool, &reg, &push, &name, "kept", &kept).await;
    push_image(&pool, &reg, &push, &name, "dropped", &dropped).await;
    // An abandoned upload session.
    oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{name}/blobs/uploads/"),
        Some(&push),
        &[],
        vec![],
    )
    .await;
    // Within the grace period nothing is collected.
    let delete = direct(
        &reg,
        &name,
        f.project,
        &[Action::Delete],
        user(f.maintainer.user_id),
    );
    oci(
        &pool,
        &reg,
        "DELETE",
        &format!("/v2/{name}/manifests/dropped"),
        Some(&delete),
        &[],
        vec![],
    )
    .await;
    let none = tasks::gc(&pool, tasks::GRACE_S).await.unwrap().unwrap();
    assert_eq!((none.manifests, none.blobs), (0, 0));
    // Past it, the untagged image goes, the tagged one stays.
    sqlx::query!("UPDATE registry_manifests SET referenced_at=now()-interval '2 days'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!("UPDATE registry_blob_links SET referenced_at=now()-interval '2 days'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!("UPDATE registry_blobs SET last_referenced_at=now()-interval '2 days'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!("UPDATE registry_uploads SET updated_at=now()-interval '2 days'")
        .execute(&pool)
        .await
        .unwrap();
    let done = tasks::gc(&pool, 3600).await.unwrap().unwrap();
    assert_eq!(done.manifests, 1);
    assert_eq!(done.blobs, 3, "config, layer and the manifest's own blob");
    assert_eq!(done.uploads, 1);
    assert!(!blob_file_exists(&Digest::of(&dropped.layer)).await);
    assert!(blob_file_exists(&Digest::of(&kept.layer)).await);
    let pull = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull],
        user(f.reporter.user_id),
    );
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/manifests/kept"),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    // The race: an old orphaned blob is being linked again by a push that holds the
    // digest lock. GC waits for the lock, re-checks the fencing timestamp and keeps it.
    let orphan = format!("orphan-{}", uuid::Uuid::new_v4()).into_bytes();
    push_blob(&pool, &reg, &push, &name, &orphan).await;
    let digest = Digest::of(&orphan).to_string();
    sqlx::query!("DELETE FROM registry_blob_links WHERE digest=$1", digest)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!(
        "UPDATE registry_blobs SET last_referenced_at=now()-interval '2 days' WHERE digest=$1",
        digest
    )
    .execute(&pool)
    .await
    .unwrap();
    let repository = bigit_db::registry::repository_id(&pool, f.project, "web")
        .await
        .unwrap()
        .unwrap();
    let mut pushing = pool.begin().await.unwrap();
    bigit_db::registry::lock_digest(&mut pushing, &digest)
        .await
        .unwrap();
    let collector = {
        let pool = pool.clone();
        tokio::spawn(async move { tasks::gc(&pool, 3600).await.unwrap().unwrap() })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        !collector.is_finished(),
        "GC waits for the push's digest lock"
    );
    bigit_db::registry::store_blob(&mut pushing, repository, &digest, orphan.len() as i64)
        .await
        .unwrap();
    pushing.commit().await.unwrap();
    let raced = collector.await.unwrap();
    assert_eq!(raced.blobs, 0);
    assert!(blob_file_exists(&Digest::of(&orphan)).await);
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/blobs/{digest}"),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.body, orphan);
    // A push that failed after its file was in place leaves a file without a row. GC
    // removes it once it is old enough, and keeps old files that have a row.
    let lost = Digest::of(format!("lost-{}", uuid::Uuid::new_v4()).as_bytes());
    let file = |d: &Digest| {
        let hex = d.sha256().to_hex();
        crate::uploads::root()
            .join("registry/blobs/sha256")
            .join(&hex[..2])
            .join(hex)
    };
    std::fs::create_dir_all(file(&lost).parent().unwrap()).unwrap();
    std::fs::write(file(&lost), b"lost").unwrap();
    tasks::gc(&pool, 3600).await.unwrap().unwrap();
    assert!(blob_file_exists(&lost).await, "within the grace period");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    for digest in [&lost, &Digest::of(&kept.layer)] {
        std::fs::File::options()
            .write(true)
            .open(file(digest))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let swept = tasks::gc(&pool, 3600).await.unwrap().unwrap();
    assert_eq!(swept.orphans, 1);
    assert!(!blob_file_exists(&lost).await);
    assert!(blob_file_exists(&Digest::of(&kept.layer)).await);
    // Only one collector runs at a time.
    let mut held = pool.acquire().await.unwrap();
    assert!(
        bigit_db::registry::maintenance::try_gc_lock(&mut held)
            .await
            .unwrap()
    );
    assert!(tasks::gc(&pool, 3600).await.unwrap().is_none());
    bigit_db::registry::maintenance::gc_unlock(&mut held)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn cleanup_policies_and_dry_run(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let img = image("amd64");
    push_image(&pool, &reg, &push, &name, "latest", &img).await;
    for (i, t) in ["dev-1", "dev-2", "dev-3", "release-1"].iter().enumerate() {
        put_manifest(
            &pool,
            &reg,
            &push,
            &name,
            t,
            manifest::OCI_MANIFEST,
            &img.manifest,
        )
        .await;
        sqlx::query!(
            "UPDATE registry_tags SET pushed_at=now()-make_interval(days=>100-$2::int) WHERE name=$1",
            t,
            i as i32
        )
        .execute(&pool)
        .await
        .unwrap();
    }
    let path = format!("/api/v1/projects/{}/registry/cleanup_policy", f.project);
    let policy = json!({"enabled": true, "cadence": "7d", "keep_n": 1, "older_than": "30d",
        "name_regex": "dev-.*|latest", "name_regex_keep": null});
    // Maintainer only; hidden from non-members.
    for (who, status) in [
        (None, 404),
        (Some(&f.outsider), 404),
        (Some(&f.reporter), 403),
        (Some(&f.developer), 403),
    ] {
        let r = http(
            &pool,
            Some(&reg),
            "POST",
            &format!("{path}/dry_run"),
            who,
            &[],
            policy.clone(),
        )
        .await;
        assert_eq!(r.status.as_u16(), status);
        let r = http(&pool, Some(&reg), "PUT", &path, who, &[], policy.clone()).await;
        assert_eq!(r.status.as_u16(), status);
    }
    // Invalid values and unsafe patterns are refused.
    for bad in [
        json!({"enabled": true, "cadence": "2d", "keep_n": 1, "older_than": null, "name_regex": ".*", "name_regex_keep": null}),
        json!({"enabled": true, "cadence": "1d", "keep_n": 3, "older_than": null, "name_regex": ".*", "name_regex_keep": null}),
        json!({"enabled": true, "cadence": "1d", "keep_n": null, "older_than": "8d", "name_regex": ".*", "name_regex_keep": null}),
        json!({"enabled": true, "cadence": "1d", "keep_n": null, "older_than": null, "name_regex": "(", "name_regex_keep": null}),
        json!({"enabled": true, "cadence": "1d", "keep_n": null, "older_than": null, "name_regex": "a".repeat(300), "name_regex_keep": null}),
    ] {
        let r = http(
            &pool,
            Some(&reg),
            "PUT",
            &path,
            Some(&f.maintainer),
            &[],
            bad,
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    // Dry run: newest dev tag kept (keep_n), `latest` always kept, release untouched.
    let r = http(
        &pool,
        Some(&reg),
        "POST",
        &format!("{path}/dry_run"),
        Some(&f.maintainer),
        &[],
        policy.clone(),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let mut names: Vec<String> = r.json()["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["dev-1", "dev-2"]);
    assert_eq!(r.json()["tags"][0]["repository_path"], name);
    // Nothing was deleted by the dry run.
    assert_eq!(
        sqlx::query!(r#"SELECT count(*) AS "n!" FROM registry_tags"#)
            .fetch_one(&pool)
            .await
            .unwrap()
            .n,
        5
    );
    let r = http(
        &pool,
        Some(&reg),
        "PUT",
        &path,
        Some(&f.maintainer),
        &[],
        policy,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.json()["next_run_at"].is_string());
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &path,
        Some(&f.maintainer),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.json()["older_than"], "30d");
    // A due run deletes, records and audits.
    sqlx::query!("UPDATE registry_cleanup_policies SET next_run_at=now()")
        .execute(&pool)
        .await
        .unwrap();
    tasks::cleanup_due(&pool).await;
    let mut left: Vec<String> = sqlx::query!(r#"SELECT name AS "name!" FROM registry_tags"#)
        .fetch_all(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    left.sort();
    assert_eq!(left, ["dev-3", "latest", "release-1"]);
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &path,
        Some(&f.maintainer),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.json()["last_run_deleted"], 2);
    let audited = sqlx::query!(r#"SELECT count(*) AS "n!" FROM audit_events WHERE action IN ('registry.cleanup','registry.cleanup_policy')"#)
        .fetch_one(&pool)
        .await
        .unwrap()
        .n;
    assert_eq!(audited, 2, "the policy change and the run");
}

// ---------------------------------------------------------------------------------------
// Scanning.

struct FakeScanner {
    answer: Result<Vec<u8>, String>,
    calls: AtomicUsize,
}

impl Scanner for FakeScanner {
    fn scan<'a>(
        &'a self,
        image: &'a str,
        _token: &'a SecretString,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + 'a>> {
        assert!(image.contains("@sha256:"));
        self.calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.answer.clone();
        Box::pin(async move { answer })
    }
}

fn scanning(answer: Result<Vec<u8>, String>) -> Registry {
    let mut state =
        State::new(&signing_key(), None, SERVICE.into(), &bigit_mail::origin()).unwrap();
    state.scanner = Some(Arc::new(FakeScanner {
        answer,
        calls: AtomicUsize::new(0),
    }));
    Arc::new(state)
}

fn report() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "SchemaVersion": 2,
        "Trivy": {"Version": "0.60.0"},
        "Results": [{
            "Target": "alpine 3.19",
            "Vulnerabilities": [
                {"VulnerabilityID": "CVE-2024-0001", "PkgName": "openssl", "InstalledVersion": "3.0", "FixedVersion": "3.1", "Severity": "CRITICAL", "Title": "bad", "PrimaryURL": "https://example.test/1"},
                {"VulnerabilityID": "CVE-2024-0002", "PkgName": "zlib", "InstalledVersion": "1.2", "Severity": "HIGH", "PrimaryURL": "javascript:alert(1)"},
                {"VulnerabilityID": "CVE-2024-0003", "PkgName": "musl", "InstalledVersion": "1.2", "Severity": "LOW"},
                {"VulnerabilityID": "CVE-2024-0004", "PkgName": "busybox", "InstalledVersion": "1.36", "Severity": "HIGH"}
            ]
        }]
    }))
    .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn scans_findings_and_failures(pool: PgPool) {
    let reg = scanning(Ok(report()));
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let img = image("amd64");
    push_image(&pool, &reg, &push, &name, "v1", &img).await;
    let repo = bigit_db::registry::repository_id(&pool, f.project, "web")
        .await
        .unwrap()
        .unwrap();
    let base = format!(
        "/api/v1/projects/{}/registry/repositories/{repo}/tags/v1",
        f.project
    );
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/scan"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.json()["summary"]["status"], "pending");
    let scanner = reg.scanner.clone().unwrap();
    assert!(
        tasks::scan_one(&pool, &reg, scanner.as_ref())
            .await
            .unwrap()
    );
    assert!(
        !tasks::scan_one(&pool, &reg, scanner.as_ref())
            .await
            .unwrap()
    );
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/scan"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    let s = &r.json()["summary"];
    assert_eq!(s["status"], "done");
    assert_eq!(
        (
            s["critical"].as_i64(),
            s["high"].as_i64(),
            s["low"].as_i64()
        ),
        (Some(1), Some(2), Some(1))
    );
    assert_eq!(s["scanner_version"], "0.60.0");
    // Findings, most severe first, filtered and paginated.
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/vulnerabilities?per_page=2"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let page = r.json();
    assert_eq!(page[0]["vulnerability_id"], "CVE-2024-0001");
    assert_eq!(page[0]["url"], "https://example.test/1");
    assert_eq!(page.as_array().unwrap().len(), 2);
    let next = r.header("x-next-cursor").unwrap().to_owned();
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/vulnerabilities?per_page=2&cursor={next}"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.json().as_array().unwrap().len(), 2);
    assert_eq!(r.json()[1]["severity"], "LOW");
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/vulnerabilities?severity=HIGH"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    let high = r.json();
    assert_eq!(high.as_array().unwrap().len(), 2);
    assert!(
        high.as_array()
            .unwrap()
            .iter()
            .all(|v| v["severity"] == "HIGH")
    );
    assert!(
        high[0]["url"].is_null() || high[1]["url"].is_null(),
        "non-https URLs are dropped"
    );
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/vulnerabilities?severity=EVIL"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // Findings are hidden from non-members; rescans need Developer.
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/vulnerabilities"),
        Some(&f.outsider),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = http(
        &pool,
        Some(&reg),
        "POST",
        &format!("{base}/scan"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = http(
        &pool,
        Some(&reg),
        "POST",
        &format!("{base}/scan"),
        Some(&f.developer),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    assert_eq!(r.json()["summary"]["status"], "pending");
    // A failing scanner: retried with back-off, failed after three attempts.
    let failing = scanning(Err("unable to pull".into()));
    let bad = failing.scanner.clone().unwrap();
    for attempt in 1..=3 {
        sqlx::query!("UPDATE image_scans SET requested_at=now()")
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            tasks::scan_one(&pool, &failing, bad.as_ref())
                .await
                .unwrap(),
            "attempt {attempt}"
        );
    }
    let row = sqlx::query!("SELECT status,error FROM image_scans")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.status, "failed");
    assert_eq!(row.error.as_deref(), Some("unable to pull"));
    sqlx::query!("UPDATE image_scans SET requested_at=now()")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        !tasks::scan_one(&pool, &failing, bad.as_ref())
            .await
            .unwrap(),
        "no fourth attempt"
    );
    // An invalid report fails the attempt.
    let garbage = scanning(Ok(b"not json".to_vec()));
    let g = garbage.scanner.clone().unwrap();
    http(
        &pool,
        Some(&reg),
        "POST",
        &format!("{base}/scan"),
        Some(&f.developer),
        &[],
        Value::Null,
    )
    .await;
    assert!(tasks::scan_one(&pool, &garbage, g.as_ref()).await.unwrap());
    let row = sqlx::query!("SELECT status,error FROM image_scans")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.status, "pending");
    assert_eq!(
        row.error.as_deref(),
        Some("the scanner returned an invalid report")
    );
}

// ---------------------------------------------------------------------------------------
// Signing.

fn signature_payload(digest: &Digest) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "critical": {
            "identity": {"docker-reference": "registry.test/team/web"},
            "image": {"docker-manifest-digest": digest.to_string()},
            "type": "cosign container image signature"
        },
        "optional": {"nonce": uuid::Uuid::new_v4().to_string()}
    }))
    .unwrap()
}

enum Signer {
    Ecdsa(p256::ecdsa::SigningKey),
    Ed25519(ed25519_dalek::SigningKey),
}

impl Signer {
    fn ecdsa() -> Self {
        use p256::elliptic_curve::Generate;
        Self::Ecdsa(p256::ecdsa::SigningKey::from(&p256::SecretKey::generate()))
    }
    fn ed25519() -> Self {
        let seed: [u8; 32] = Digest::of(uuid::Uuid::new_v4().as_bytes()).sha256().0;
        Self::Ed25519(ed25519_dalek::SigningKey::from_bytes(&seed))
    }
    fn public_pem(&self) -> String {
        match self {
            Self::Ecdsa(k) => jwt::public_pem(k.verifying_key()).unwrap(),
            Self::Ed25519(k) => {
                use ed25519_dalek::pkcs8::EncodePublicKey;
                k.verifying_key()
                    .to_public_key_pem(ed25519_dalek::pkcs8::spki::der::pem::LineEnding::LF)
                    .unwrap()
            }
        }
    }
    fn sign(&self, payload: &[u8]) -> String {
        match self {
            Self::Ecdsa(k) => {
                use p256::ecdsa::signature::Signer as _;
                let sig: p256::ecdsa::DerSignature = k.sign(payload);
                STANDARD.encode(sig.as_bytes())
            }
            Self::Ed25519(k) => {
                use ed25519_dalek::Signer as _;
                STANDARD.encode(k.sign(payload).to_bytes())
            }
        }
    }
}

/// Push a cosign signature for `subject`: as the legacy `.sig` tag or an OCI 1.1 referrer.
async fn push_signature(
    pool: &PgPool,
    reg: &Registry,
    token: &str,
    name: &str,
    subject: &Image,
    signer: &Signer,
    referrer: bool,
) -> Digest {
    let payload = signature_payload(&subject.digest);
    push_blob(pool, reg, token, name, &payload).await;
    let mut layer = descriptor(cosign::SIMPLE_SIGNING, &payload);
    layer["annotations"] = json!({ (cosign::SIGNATURE_ANNOTATION): signer.sign(&payload) });
    let body = if referrer {
        let empty = b"{}".to_vec();
        push_blob(pool, reg, token, name, &empty).await;
        json!({
            "schemaVersion": 2, "mediaType": manifest::OCI_MANIFEST,
            "artifactType": cosign::SIGNATURE_ARTIFACT,
            "config": descriptor(manifest::OCI_EMPTY, &empty),
            "layers": [layer],
            "subject": descriptor(manifest::OCI_MANIFEST, &subject.manifest)
        })
    } else {
        let config = serde_json::to_vec(&json!({"architecture": "", "os": "", "rootfs": {"type": "layers", "diff_ids": []}, "n": uuid::Uuid::new_v4().to_string()})).unwrap();
        push_blob(pool, reg, token, name, &config).await;
        json!({
            "schemaVersion": 2, "mediaType": manifest::OCI_MANIFEST,
            "config": descriptor(manifest::OCI_CONFIG, &config),
            "layers": [layer]
        })
    };
    let bytes = serde_json::to_vec(&body).unwrap();
    let digest = Digest::of(&bytes);
    let reference = if referrer {
        digest.to_string()
    } else {
        cosign::legacy_tag(&subject.digest, "sig")
    };
    let r = put_manifest(
        pool,
        reg,
        token,
        name,
        &reference,
        manifest::OCI_MANIFEST,
        &bytes,
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    digest
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn cosign_verification_and_signed_image_policy(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let pull = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull],
        user(f.reporter.user_id),
    );
    let ecdsa = Signer::ecdsa();
    let ed = Signer::ed25519();
    let stranger = Signer::ecdsa();
    let keys = format!("/api/v1/projects/{}/signing_keys", f.project);
    // Key management: Maintainer only, audited; invalid keys refused; duplicates conflict.
    let body = json!({"name": "release", "public_key": ecdsa.public_pem()});
    for (who, status) in [
        (None, 404),
        (Some(&f.outsider), 404),
        (Some(&f.reporter), 403),
        (Some(&f.developer), 403),
    ] {
        assert_eq!(
            http(&pool, Some(&reg), "POST", &keys, who, &[], body.clone())
                .await
                .status
                .as_u16(),
            status
        );
    }
    let r = http(
        &pool,
        Some(&reg),
        "POST",
        &keys,
        Some(&f.maintainer),
        &[],
        body.clone(),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.json()["algorithm"], "ecdsa-p256");
    let ecdsa_id = r.json()["id"].as_i64().unwrap();
    assert_eq!(
        http(
            &pool,
            Some(&reg),
            "POST",
            &keys,
            Some(&f.maintainer),
            &[],
            body
        )
        .await
        .status,
        StatusCode::CONFLICT
    );
    let r = http(&pool, Some(&reg), "POST", &keys, Some(&f.maintainer), &[], json!({"name": "bad", "public_key": "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n"})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // The Ed25519 key is trusted at group level (inherited by the project).
    let group = f.group;
    let group_keys = format!("/api/v1/groups/{group}/signing_keys");
    let r = http(
        &pool,
        Some(&reg),
        "POST",
        &group_keys,
        Some(&f.developer),
        &[],
        json!({"name": "ci", "public_key": ed.public_pem()}),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = http(
        &pool,
        Some(&reg),
        "POST",
        &group_keys,
        Some(&f.maintainer),
        &[],
        json!({"name": "ci", "public_key": ed.public_pem()}),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.json()["algorithm"], "ed25519");
    assert_eq!(r.json()["scope"], "group");
    // Images: signed with ECDSA (legacy tag), with Ed25519 (referrer), by an untrusted
    // key, and unsigned.
    let legacy = image("amd64");
    let modern = image("arm64");
    let untrusted = image("s390x");
    let unsigned = image("riscv64");
    for (tag, img) in [
        ("legacy", &legacy),
        ("modern", &modern),
        ("untrusted", &untrusted),
        ("unsigned", &unsigned),
    ] {
        push_image(&pool, &reg, &push, &name, tag, img).await;
    }
    let legacy_sig = push_signature(&pool, &reg, &push, &name, &legacy, &ecdsa, false).await;
    push_signature(&pool, &reg, &push, &name, &modern, &ed, true).await;
    push_signature(&pool, &reg, &push, &name, &untrusted, &stranger, false).await;
    tasks::signatures(&pool).await;
    let repo = bigit_db::registry::repository_id(&pool, f.project, "web")
        .await
        .unwrap()
        .unwrap();
    let tags = format!(
        "/api/v1/projects/{}/registry/repositories/{repo}/tags",
        f.project
    );
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{tags}?per_page=100"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    let badge = |t: &str| {
        r.json()
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["name"] == t)
            .unwrap()["signature"]["status"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(badge("legacy"), "verified");
    assert_eq!(badge("modern"), "verified");
    assert_eq!(badge("untrusted"), "unknown_key");
    assert_eq!(badge("unsigned"), "unsigned");
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{tags}/legacy/signatures"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.json()[0]["signature_digest"], legacy_sig.to_string());
    assert_eq!(r.json()[0]["key_name"], "release");
    // require_signed_images: unsigned and untrusted pulls are denied (and audited).
    let settings = format!("/api/v1/projects/{}/registry/settings", f.project);
    assert_eq!(
        http(
            &pool,
            Some(&reg),
            "PUT",
            &settings,
            Some(&f.developer),
            &[],
            json!({"require_signed_images": true})
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    let r = http(
        &pool,
        Some(&reg),
        "PUT",
        &settings,
        Some(&f.maintainer),
        &[],
        json!({"require_signed_images": true}),
    )
    .await;
    assert_eq!(r.json()["require_signed_images"], true);
    let get = |tag: String, token: String| {
        let (pool, reg, name) = (pool.clone(), reg.clone(), name.clone());
        async move {
            oci(
                &pool,
                &reg,
                "GET",
                &format!("/v2/{name}/manifests/{tag}"),
                Some(&token),
                &[],
                vec![],
            )
            .await
        }
    };
    assert_eq!(
        get("legacy".into(), pull.clone()).await.status,
        StatusCode::OK
    );
    assert_eq!(
        get("modern".into(), pull.clone()).await.status,
        StatusCode::OK
    );
    for t in ["untrusted", "unsigned"] {
        let r = get(t.into(), pull.clone()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_eq!(r.code(), "DENIED");
    }
    // Signature artifacts themselves stay pullable (cosign verify reads them).
    assert_eq!(
        get(cosign::legacy_tag(&legacy.digest, "sig"), pull.clone())
            .await
            .status,
        StatusCode::OK
    );
    // The scanner and a CI job of a running pipeline are exempt.
    let scanner = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull],
        Principal {
            user_id: None,
            job_id: None,
            scanner: true,
        },
    );
    assert_eq!(get("unsigned".into(), scanner).await.status, StatusCode::OK);
    let (job, _) = job_token(&pool, f.project, f.developer.user_id).await;
    let ci = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull],
        Principal {
            user_id: Some(f.developer.user_id),
            job_id: Some(job),
            scanner: false,
        },
    );
    assert_eq!(
        get("unsigned".into(), ci.clone()).await.status,
        StatusCode::OK
    );
    sqlx::query!("UPDATE ci_jobs SET status='success' WHERE id=$1", job)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        get("unsigned".into(), ci).await.status,
        StatusCode::FORBIDDEN
    );
    // A signature pushed now is verified at pull time.
    push_signature(&pool, &reg, &push, &name, &unsigned, &ecdsa, false).await;
    assert_eq!(
        get("unsigned".into(), pull.clone()).await.status,
        StatusCode::OK
    );
    // Removing the key revokes its verifications at once.
    let r = http(
        &pool,
        Some(&reg),
        "DELETE",
        &format!("{keys}/{ecdsa_id}"),
        Some(&f.maintainer),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(
        get("legacy".into(), pull.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(get("modern".into(), pull).await.status, StatusCode::OK);
    let audited = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE action='registry.pull_denied') AS "denied!",
 count(*) FILTER (WHERE action LIKE 'registry.signing_key_%') AS "keys!" FROM audit_events"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(audited.denied >= 4);
    assert_eq!(audited.keys, 3);
}

// ---------------------------------------------------------------------------------------
// UI API authorization matrix.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn api_authorization_matrix(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let img = image("amd64");
    push_image(&pool, &reg, &push, &name, "v1", &img).await;
    push_image(&pool, &reg, &push, &name, "v2", &img).await;
    let repo = bigit_db::registry::repository_id(&pool, f.project, "web")
        .await
        .unwrap()
        .unwrap();
    let base = format!("/api/v1/projects/{}/registry", f.project);
    let reads = [
        format!("{base}/repositories"),
        format!("{base}/repositories/{repo}"),
        format!("{base}/repositories/{repo}/tags"),
        format!("{base}/repositories/{repo}/tags/v1"),
        format!("{base}/repositories/{repo}/tags/v1/scan"),
        format!("{base}/repositories/{repo}/tags/v1/signatures"),
        format!("{base}/settings"),
    ];
    for path in &reads {
        for (who, status) in [
            (None, 404),
            (Some(&f.outsider), 404),
            (Some(&f.guest), 404),
            (Some(&f.reporter), 200),
        ] {
            let r = http(&pool, Some(&reg), "GET", path, who, &[], Value::Null).await;
            assert_eq!(r.status.as_u16(), status, "GET {path}");
        }
    }
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/repositories/{repo}/tags/v1"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    let detail = r.json();
    assert_eq!(
        detail["tag"]["location"],
        format!("{}/{name}:v1", crate::ci::registry_host())
    );
    assert_eq!(detail["tag"]["platforms"][0]["architecture"], "amd64");
    assert_eq!(detail["config"]["os"], "linux");
    assert_eq!(detail["layers"].as_array().unwrap().len(), 2);
    assert_eq!(detail["tag"]["pushed_by"]["id"], f.developer.user_id);
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/repositories"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.json()[0]["tags_count"], 2);
    assert_eq!(r.json()[0]["path"], name);
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/settings"),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    assert!(r.json()["storage_size"].as_i64().unwrap() > 0);
    // Maintainer-only writes.
    let tag = format!("{base}/repositories/{repo}/tags/v2");
    for (who, status) in [
        (None, 404),
        (Some(&f.outsider), 404),
        (Some(&f.guest), 404),
        (Some(&f.reporter), 403),
        (Some(&f.developer), 403),
        (Some(&f.maintainer), 204),
    ] {
        assert_eq!(
            http(&pool, Some(&reg), "DELETE", &tag, who, &[], Value::Null)
                .await
                .status
                .as_u16(),
            status
        );
    }
    for (who, status) in [(Some(&f.reporter), 403), (Some(&f.developer), 403)] {
        let r = http(
            &pool,
            Some(&reg),
            "PUT",
            &format!("{base}/settings"),
            who,
            &[],
            json!({"registry_enabled": false}),
        )
        .await;
        assert_eq!(r.status.as_u16(), status);
        let r = http(
            &pool,
            Some(&reg),
            "GET",
            &format!("{base}/cleanup_policy"),
            who,
            &[],
            Value::Null,
        )
        .await;
        assert_eq!(r.status.as_u16(), status);
    }
    // Instance keys and GC: administrators in sudo mode only.
    let admin = signed_in(&pool, true, true).await;
    let plain_admin = signed_in(&pool, true, false).await;
    for (who, status) in [
        (None, 404),
        (Some(&f.owner), 404),
        (Some(&plain_admin), 403),
        (Some(&admin), 200),
    ] {
        let r = http(
            &pool,
            Some(&reg),
            "GET",
            "/api/v1/admin/signing_keys",
            who,
            &[],
            Value::Null,
        )
        .await;
        assert!(
            r.status.as_u16() == status || (status == 403 && r.status.as_u16() == 404),
            "{} {status}",
            r.status
        );
    }
    let r = http(
        &pool,
        Some(&reg),
        "POST",
        "/api/v1/admin/registry/gc",
        Some(&f.owner),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = http(
        &pool,
        Some(&reg),
        "POST",
        "/api/v1/admin/registry/gc",
        Some(&admin),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    // Deleting the repository: Maintainer, audited, gone from the registry.
    let path = format!("{base}/repositories/{repo}");
    assert_eq!(
        http(
            &pool,
            Some(&reg),
            "DELETE",
            &path,
            Some(&f.developer),
            &[],
            Value::Null
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http(
            &pool,
            Some(&reg),
            "DELETE",
            &path,
            Some(&f.maintainer),
            &[],
            Value::Null
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        http(
            &pool,
            Some(&reg),
            "GET",
            &path,
            Some(&f.maintainer),
            &[],
            Value::Null
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    let audited = sqlx::query!(r#"SELECT count(*) AS "n!" FROM audit_events WHERE action IN ('registry.repository_delete','registry.tag_delete')"#)
        .fetch_one(&pool)
        .await
        .unwrap()
        .n;
    assert_eq!(audited, 2);
    // Disabling the registry hides the pages.
    http(
        &pool,
        Some(&reg),
        "PUT",
        &format!("{base}/settings"),
        Some(&f.maintainer),
        &[],
        json!({"registry_enabled": false}),
    )
    .await;
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("{base}/repositories"),
        Some(&f.maintainer),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[test]
fn job_and_deploy_permissions() {
    use super::token::{Who, permitted};
    let target = |level: i16, archived: bool| bigit_db::registry::Target {
        id: 7,
        full_path: "g/p".into(),
        visibility: "private".into(),
        archived,
        registry_enabled: true,
        require_signed_images: false,
        level,
    };
    let all = BTreeSet::from([Action::Pull, Action::Push, Action::Delete]);
    let job = |project: i64| Who::Project {
        user: 1,
        username: "u".into(),
        kind: "job".into(),
        project,
        read: true,
        write: true,
        job: Some(3),
    };
    assert_eq!(
        permitted(&job(7), &target(30, false), &all),
        BTreeSet::from([Action::Pull, Action::Push])
    );
    assert_eq!(
        permitted(&job(7), &target(20, false), &all),
        BTreeSet::from([Action::Pull])
    );
    assert!(permitted(&job(8), &target(50, false), &all).is_empty());
    assert_eq!(
        permitted(&job(7), &target(30, true), &all),
        BTreeSet::from([Action::Pull])
    );
    let deploy = Who::Project {
        user: 2,
        username: "d".into(),
        kind: "deploy".into(),
        project: 7,
        read: true,
        write: true,
        job: None,
    };
    assert_eq!(
        permitted(&deploy, &target(0, false), &all),
        BTreeSet::from([Action::Pull, Action::Push])
    );
}

// ---------------------------------------------------------------------------------------
// Security review fixes (DECISIONS.md, "Security review fixes: registry, import,
// operations").

/// A runnable image dressed up as a cosign signature (`artifactType` set to the cosign
/// signature type): pushed, tagged, then pulled while the project requires signatures.
fn spoofed_signature(arch: &str) -> Image {
    let mut img = image(arch);
    let manifest = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "mediaType": manifest::OCI_MANIFEST,
        "artifactType": cosign::SIGNATURE_ARTIFACT,
        "config": descriptor(manifest::OCI_CONFIG, &img.config),
        "layers": [descriptor("application/vnd.oci.image.layer.v1.tar+gzip", &img.layer)]
    }))
    .unwrap();
    img.digest = Digest::of(&manifest);
    img.manifest = manifest;
    img
}

/// REG-1 and REG-3: only content a runtime cannot run is exempt from the signed-image
/// policy; the spoofed image is refused (by tag, by digest and through the blob
/// endpoint), audited and scanned, while real cosign signatures stay pullable.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn spoofed_signature_artifacts_are_not_exempt(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let pull = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull],
        user(f.reporter.user_id),
    );
    let signer = Signer::ecdsa();
    let r = http(
        &pool,
        Some(&reg),
        "POST",
        &format!("/api/v1/projects/{}/signing_keys", f.project),
        Some(&f.maintainer),
        &[],
        json!({"name": "release", "public_key": signer.public_pem()}),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let signed = image("amd64");
    push_image(&pool, &reg, &push, &name, "signed", &signed).await;
    let legacy_sig = push_signature(&pool, &reg, &push, &name, &signed, &signer, false).await;
    let referrer_sig = push_signature(&pool, &reg, &push, &name, &signed, &signer, true).await;
    let spoof = spoofed_signature("arm64");
    for blob in [&spoof.config, &spoof.layer] {
        assert_eq!(
            push_blob(&pool, &reg, &push, &name, blob).await.status,
            StatusCode::CREATED
        );
    }
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        "spoof",
        manifest::OCI_MANIFEST,
        &spoof.manifest,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let repo = bigit_db::registry::repository_id(&pool, f.project, "web")
        .await
        .unwrap()
        .unwrap();
    // Classified by content: not a supply-chain artifact, and queued for a scan.
    let row = sqlx::query!(
        "SELECT m.supply_chain,(SELECT s.status FROM image_scans s WHERE s.repository_id=m.repository_id AND s.manifest_digest=m.digest) AS status
 FROM registry_manifests m WHERE m.repository_id=$1 AND m.digest=$2",
        repo,
        spoof.digest.to_string()
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!row.supply_chain);
    assert_eq!(row.status.as_deref(), Some("pending"));
    for sig in [&legacy_sig, &referrer_sig] {
        let supply = sqlx::query_scalar!(
            "SELECT supply_chain FROM registry_manifests WHERE repository_id=$1 AND digest=$2",
            repo,
            sig.to_string()
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(supply, "a real cosign signature is a supply-chain artifact");
    }
    let r = http(
        &pool,
        Some(&reg),
        "PUT",
        &format!("/api/v1/projects/{}/registry/settings", f.project),
        Some(&f.maintainer),
        &[],
        json!({"require_signed_images": true}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let denied = || async {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM audit_events WHERE action='registry.pull_denied'"#
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let get = |path: String| {
        let (pool, reg, pull) = (pool.clone(), reg.clone(), pull.clone());
        async move { oci(&pool, &reg, "GET", &path, Some(&pull), &[], vec![]).await }
    };
    // The spoofed image: refused by tag, by digest and as a blob, each audited.
    for path in [
        format!("/v2/{name}/manifests/spoof"),
        format!("/v2/{name}/manifests/{}", spoof.digest),
        format!("/v2/{name}/blobs/{}", spoof.digest),
    ] {
        let before = denied().await;
        let r = get(path.clone()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(r.code(), "DENIED", "{path}");
        assert_eq!(denied().await, before + 1, "{path} is audited");
    }
    // A blob that is not a manifest is still served (layers are reached via a manifest).
    let r = get(format!("/v2/{name}/blobs/{}", Digest::of(&spoof.layer))).await;
    assert_eq!(r.status, StatusCode::OK);
    // The signed image and its signatures stay pullable, also through the blob endpoint.
    for path in [
        format!("/v2/{name}/manifests/signed"),
        format!("/v2/{name}/blobs/{}", signed.digest),
        format!(
            "/v2/{name}/manifests/{}",
            cosign::legacy_tag(&signed.digest, "sig")
        ),
        format!("/v2/{name}/manifests/{referrer_sig}"),
        format!("/v2/{name}/blobs/{legacy_sig}"),
    ] {
        let r = get(path.clone()).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
    }
    // A real signature artifact tagged like an image is still not runnable: allowed.
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/referrers/{}", signed.digest),
        Some(&pull),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["manifests"].as_array().unwrap().len(), 1);
    // The migration re-judges manifests stored under the old rule: the spoofed image
    // (recorded as exempt, unscanned and "checked") loses the exemption, gets checked
    // again and is queued for a scan; real signatures keep theirs.
    sqlx::query!(
        "UPDATE registry_manifests SET supply_chain=true,signatures_checked_at=now() WHERE repository_id=$1 AND digest=$2",
        repo,
        spoof.digest.to_string()
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!("DELETE FROM image_scans WHERE repository_id=$1", repo)
        .execute(&pool)
        .await
        .unwrap();
    let migration =
        include_str!("../../../bigit-db/migrations/20261214110000_security_registry.sql");
    let reclassify = &migration[migration.find("WITH demoted").unwrap()..];
    sqlx::raw_sql(reclassify).execute(&pool).await.unwrap();
    let rows = sqlx::query!(
        r#"SELECT m.digest,m.supply_chain,(m.signatures_checked_at IS NULL) AS "unchecked!",
 (SELECT s.status FROM image_scans s WHERE s.repository_id=m.repository_id AND s.manifest_digest=m.digest) AS status
 FROM registry_manifests m WHERE m.repository_id=$1"#,
        repo
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let find = |d: &Digest| rows.iter().find(|r| r.digest == d.to_string()).unwrap();
    let spoofed = find(&spoof.digest);
    assert!(!spoofed.supply_chain && spoofed.unchecked);
    assert_eq!(spoofed.status.as_deref(), Some("pending"));
    for sig in [&legacy_sig, &referrer_sig] {
        let row = find(sig);
        assert!(row.supply_chain && row.status.is_none());
    }
}

/// REG-4: descriptor sizes must match the stored content.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn manifest_descriptor_sizes_must_match(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let img = image("amd64");
    push_image(&pool, &reg, &push, &name, "v1", &img).await;
    let mut layer = descriptor("application/vnd.oci.image.layer.v1.tar+gzip", &img.layer);
    layer["size"] = json!(img.layer.len() + 1000);
    let lying = serde_json::to_vec(&json!({
        "schemaVersion": 2, "mediaType": manifest::OCI_MANIFEST,
        "config": descriptor(manifest::OCI_CONFIG, &img.config),
        "layers": [layer]
    }))
    .unwrap();
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        "lying",
        manifest::OCI_MANIFEST,
        &lying,
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.code(), "MANIFEST_INVALID");
    // One digest listed with two sizes.
    let twice = serde_json::to_vec(&json!({
        "schemaVersion": 2, "mediaType": manifest::OCI_MANIFEST,
        "config": descriptor(manifest::OCI_CONFIG, &img.config),
        "layers": [descriptor("application/vnd.oci.image.layer.v1.tar+gzip", &img.layer), layer]
    }))
    .unwrap();
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        "twice",
        manifest::OCI_MANIFEST,
        &twice,
    )
    .await;
    assert_eq!(r.code(), "MANIFEST_INVALID");
    // An index whose child descriptor lies about the child's size.
    let mut child = descriptor(manifest::OCI_MANIFEST, &img.manifest);
    child["size"] = json!(img.manifest.len() - 1);
    let index = serde_json::to_vec(&json!({
        "schemaVersion": 2, "mediaType": manifest::OCI_INDEX, "manifests": [child]
    }))
    .unwrap();
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        "index",
        manifest::OCI_INDEX,
        &index,
    )
    .await;
    assert_eq!(r.code(), "MANIFEST_INVALID");
    for tag in ["lying", "twice", "index"] {
        let r = oci(
            &pool,
            &reg,
            "GET",
            &format!("/v2/{name}/manifests/{tag}"),
            Some(&push),
            &[],
            vec![],
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{tag}");
    }
    // Truthful descriptors still work.
    let index = serde_json::to_vec(&json!({
        "schemaVersion": 2, "mediaType": manifest::OCI_INDEX,
        "manifests": [descriptor(manifest::OCI_MANIFEST, &img.manifest)]
    }))
    .unwrap();
    let r = put_manifest(
        &pool,
        &reg,
        &push,
        &name,
        "index",
        manifest::OCI_INDEX,
        &index,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
}

/// REG-5: an upload session belongs to the user who started it.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn upload_sessions_are_bound_to_their_creator(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let token = |who: i64| {
        direct(
            &reg,
            &name,
            f.project,
            &[Action::Pull, Action::Push],
            user(who),
        )
    };
    let (mine, theirs) = (token(f.developer.user_id), token(f.maintainer.user_id));
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{name}/blobs/uploads/"),
        Some(&mine),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    let location = r.header("location").unwrap().to_owned();
    let data = format!("chunk-{}", uuid::Uuid::new_v4()).into_bytes();
    let digest = Digest::of(&data);
    // Another user allowed to push to the repository cannot see, write, finish or cancel.
    for (method, path, body) in [
        ("GET", location.clone(), vec![]),
        ("PATCH", location.clone(), data.clone()),
        ("PUT", format!("{location}?digest={digest}"), data.clone()),
        ("DELETE", location.clone(), vec![]),
    ] {
        let r = oci(&pool, &reg, method, &path, Some(&theirs), &[], body).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{method}");
        assert_eq!(r.code(), "BLOB_UPLOAD_UNKNOWN", "{method}");
    }
    // Anonymous requests are challenged.
    for (method, path) in [
        ("GET", location.clone()),
        ("PATCH", location.clone()),
        ("PUT", format!("{location}?digest={digest}")),
    ] {
        let r = oci(&pool, &reg, method, &path, None, &[], data.clone()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method}");
        assert!(r.header("www-authenticate").is_some());
    }
    // The creator carries on undisturbed.
    let r = oci(
        &pool,
        &reg,
        "PATCH",
        &location,
        Some(&mine),
        &[],
        data.clone(),
    )
    .await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    let r = oci(
        &pool,
        &reg,
        "PUT",
        &format!("{location}?digest={digest}"),
        Some(&mine),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
}

/// REG-2: a lease is fenced: a holder whose lease ran out can neither record a size nor
/// finish the upload once another request took it over.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn upload_leases_are_fenced(pool: PgPool) {
    use bigit_db::registry as db;
    let f = fixture(&pool).await;
    let repository = db::ensure_repository(&pool, f.project, "web")
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4().simple().to_string();
    let user = f.developer.user_id;
    db::create_upload(&pool, &id, repository, Some(user))
        .await
        .unwrap();
    let (first, second) = (
        uuid::Uuid::new_v4().simple().to_string(),
        uuid::Uuid::new_v4().simple().to_string(),
    );
    assert!(
        db::lease_upload(&pool, &id, repository, user, &first)
            .await
            .unwrap()
            .is_some()
    );
    // Held: nobody else gets it, not even the creator's next request.
    assert!(
        db::lease_upload(&pool, &id, repository, user, &second)
            .await
            .unwrap()
            .is_none()
    );
    assert!(db::extend_lease(&pool, &id, &first).await.unwrap());
    // The first lease runs out and the second request takes over.
    sqlx::query!(
        "UPDATE registry_uploads SET busy_until=now()-interval '1 second' WHERE id=$1",
        id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(!db::extend_lease(&pool, &id, &first).await.unwrap());
    assert!(
        db::lease_upload(&pool, &id, repository, user, &second)
            .await
            .unwrap()
            .is_some()
    );
    // The stale holder changes nothing.
    assert!(
        !db::release_upload(&pool, &id, &first, 999, None)
            .await
            .unwrap()
    );
    let mut conn = pool.acquire().await.unwrap();
    assert!(!db::finish_upload(&mut conn, &id, &first).await.unwrap());
    assert!(
        db::release_upload(&pool, &id, &second, 5, None)
            .await
            .unwrap()
    );
    let upload = db::upload(&pool, &id, repository, user)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(upload.size, 5);
    // Another user never sees the session.
    assert!(
        db::upload(&pool, &id, repository, f.maintainer.user_id)
            .await
            .unwrap()
            .is_none()
    );
}

/// REG-2: finishing an upload while another request appends to it never stores bytes
/// other than the ones verified against the digest (the content-addressed blob is shared
/// across projects, so a poisoned one would serve every image that uses it).
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn finishing_races_with_appends(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    for round in 0..12 {
        let r = oci(
            &pool,
            &reg,
            "POST",
            &format!("/v2/{name}/blobs/uploads/"),
            Some(&push),
            &[],
            vec![],
        )
        .await;
        let location = r.header("location").unwrap().to_owned();
        let good = format!("good-{round}-{}", uuid::Uuid::new_v4()).into_bytes();
        let r = oci(
            &pool,
            &reg,
            "PATCH",
            &location,
            Some(&push),
            &[],
            good.clone(),
        )
        .await;
        assert_eq!(r.status, StatusCode::ACCEPTED);
        let digest = Digest::of(&good);
        let evil = vec![b'X'; 256 * 1024];
        let finish = format!("{location}?digest={digest}");
        let put = oci(&pool, &reg, "PUT", &finish, Some(&push), &[], vec![]);
        let patch = oci(&pool, &reg, "PATCH", &location, Some(&push), &[], evil);
        let (put, patch) = tokio::join!(put, patch);
        if put.status == StatusCode::CREATED {
            // Whatever the PATCH did, the blob under the digest is exactly what was hashed.
            let stored = super::oci::read_blob(&digest, 1 << 20)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stored, good, "round {round}: the stored blob was changed");
            assert_ne!(patch.status, StatusCode::ACCEPTED, "round {round}");
        } else {
            // The PATCH went first (the PUT found the upload busy, or no longer matching
            // the digest): nothing was stored for it.
            assert!(
                put.code() == "DIGEST_INVALID" || put.code() == "BLOB_UPLOAD_INVALID",
                "round {round}: {}",
                String::from_utf8_lossy(&put.body)
            );
        }
        let r = oci(
            &pool,
            &reg,
            "GET",
            &format!("/v2/{name}/blobs/{digest}"),
            Some(&push),
            &[],
            vec![],
        )
        .await;
        if r.status == StatusCode::OK {
            assert_eq!(r.body, good);
        }
    }
}

/// REG-6: a project's registry storage is capped at upload finalisation and on mounts;
/// blobs it already links cost nothing.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn registry_storage_quota(pool: PgPool) {
    let mut state =
        State::new(&signing_key(), None, SERVICE.into(), &bigit_mail::origin()).unwrap();
    state.project_quota = 100;
    let reg: Registry = Arc::new(state);
    let f = fixture(&pool).await;
    let other = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let source = format!("{}/lib", other.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let blob = |n: u8| {
        let mut b = format!("{}-", uuid::Uuid::new_v4().simple()).into_bytes();
        b.resize(60, n);
        b
    };
    let (first, second) = (blob(b'a'), blob(b'b'));
    assert_eq!(
        push_blob(&pool, &reg, &push, &name, &first).await.status,
        StatusCode::CREATED
    );
    // 60 + 60 > 100: refused, and the session is gone.
    let r = push_blob(&pool, &reg, &push, &name, &second).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(r.code(), "DENIED");
    // A chunked upload is refused at the final PUT the same way.
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!("/v2/{name}/blobs/uploads/"),
        Some(&push),
        &[],
        vec![],
    )
    .await;
    let location = r.header("location").unwrap().to_owned();
    oci(
        &pool,
        &reg,
        "PATCH",
        &location,
        Some(&push),
        &[],
        second.clone(),
    )
    .await;
    let r = oci(
        &pool,
        &reg,
        "PUT",
        &format!("{location}?digest={}", Digest::of(&second)),
        Some(&push),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.code(), "DENIED");
    let r = oci(&pool, &reg, "GET", &location, Some(&push), &[], vec![]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // The same blob again, or in another repository of the project, costs nothing.
    assert_eq!(
        push_blob(&pool, &reg, &push, &name, &first).await.status,
        StatusCode::CREATED
    );
    let api_name = format!("{}/api", f.path);
    let api = direct(
        &reg,
        &api_name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    assert_eq!(
        push_blob(&pool, &reg, &api, &api_name, &first).await.status,
        StatusCode::CREATED
    );
    // A mount from another project counts like an upload.
    let other_push = direct(
        &reg,
        &source,
        other.project,
        &[Action::Pull, Action::Push],
        user(other.developer.user_id),
    );
    assert_eq!(
        push_blob(&pool, &reg, &other_push, &source, &second)
            .await
            .status,
        StatusCode::CREATED
    );
    let set = BTreeSet::from([Action::Pull, Action::Push]);
    let both = super::token::sign(
        &reg,
        "test",
        vec![
            jwt::Access::repository(&name, f.project, &set),
            jwt::Access::repository(&source, other.project, &BTreeSet::from([Action::Pull])),
        ],
        Principal {
            user_id: Some(f.developer.user_id),
            job_id: None,
            scanner: false,
        },
        300,
    )
    .unwrap()
    .0;
    let r = oci(
        &pool,
        &reg,
        "POST",
        &format!(
            "/v2/{name}/blobs/uploads/?mount={}&from={source}",
            Digest::of(&second)
        ),
        Some(&both),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(r.code(), "DENIED");
    // The settings report the quota.
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &format!("/api/v1/projects/{}/registry/settings", f.project),
        Some(&f.reporter),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.json()["quota_bytes"], 100);
    assert_eq!(r.json()["storage_size"], 60);
}

/// Authorization cases the review found missing: anonymous registry reads and writes,
/// and the registry settings for anonymous users and outsiders.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn anonymous_and_outsider_registry_access(pool: PgPool) {
    let reg = registry();
    let f = fixture(&pool).await;
    let name = format!("{}/web", f.path);
    let push = direct(
        &reg,
        &name,
        f.project,
        &[Action::Pull, Action::Push],
        user(f.developer.user_id),
    );
    let img = image("amd64");
    push_image(&pool, &reg, &push, &name, "v1", &img).await;
    let layer = Digest::of(&img.layer);
    for (method, path) in [
        ("GET", format!("/v2/{name}/blobs/{layer}")),
        ("HEAD", format!("/v2/{name}/blobs/{layer}")),
        ("GET", format!("/v2/{name}/manifests/v1")),
        ("GET", format!("/v2/{name}/manifests/{}", img.digest)),
        ("POST", format!("/v2/{name}/blobs/uploads/")),
    ] {
        let r = oci(&pool, &reg, method, &path, None, &[], vec![]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {path}");
        assert!(
            r.header("www-authenticate")
                .is_some_and(|c| c.contains(&format!("repository:{name}:"))),
            "{method} {path}"
        );
    }
    // An outsider's token for the name grants nothing (it names another project).
    let outsider = direct(
        &reg,
        &name,
        f.project + 1_000_000,
        &[Action::Pull],
        user(f.outsider.user_id),
    );
    let r = oci(
        &pool,
        &reg,
        "GET",
        &format!("/v2/{name}/blobs/{layer}"),
        Some(&outsider),
        &[],
        vec![],
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let settings = format!("/api/v1/projects/{}/registry/settings", f.project);
    for who in [None, Some(&f.outsider), Some(&f.guest)] {
        let r = http(
            &pool,
            Some(&reg),
            "PUT",
            &settings,
            who,
            &[],
            json!({"require_signed_images": true}),
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    }
    let r = http(
        &pool,
        Some(&reg),
        "GET",
        &settings,
        Some(&f.maintainer),
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(r.json()["require_signed_images"], false);
}

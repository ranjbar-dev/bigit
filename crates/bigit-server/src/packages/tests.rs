//! Package registry tests against a real Postgres and a per-process storage directory:
//! the authorization matrix of every protocol and token type, npm, cargo and generic
//! round trips and refusals, the UI API, and the storage cleanup.
use super::Settings;
use crate::identity::tests::{TestSession, signed_in};
use axum::{
    Extension,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_db::{PgPool, namespaces as ns};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use sha1::Digest as _;
use std::io::Write;
use tower::ServiceExt;

const ORIGIN: &str = "http://bigit.test";

pub(super) fn settings() -> Settings {
    Settings {
        origin: ORIGIN.into(),
        npm_bytes: 1 << 20,
        cargo_bytes: 1 << 20,
        generic_bytes: 64 << 10,
        quota: 10 << 20,
    }
}

pub(super) struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
    pub fn code(&self) -> u16 {
        self.status.as_u16()
    }
}

/// A request to the API router.
pub(super) async fn call(
    pool: &PgPool,
    settings: &Settings,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Vec<u8>,
) -> Reply {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("origin", bigit_mail::origin());
    for (k, v) in headers {
        b = b.header(*k, v);
    }
    let app = crate::routes::app()
        .layer(Extension(settings.clone()))
        .layer(Extension(pool.clone()));
    let resp = app
        .oneshot(b.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = to_bytes(resp.into_body(), 1 << 26).await.unwrap().to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

/// A UI request with a session.
async fn ui(
    pool: &PgPool,
    method: &str,
    path: &str,
    s: Option<&TestSession>,
    body: Value,
) -> Reply {
    let mut headers = vec![("content-type", "application/json".to_owned())];
    if let Some(s) = s {
        headers.push(("cookie", s.cookie.clone()));
        headers.push(("x-csrf-token", s.csrf.clone()));
    }
    let body = if body.is_null() {
        Vec::new()
    } else {
        body.to_string().into_bytes()
    };
    call(pool, &settings(), method, path, &headers, body).await
}

pub(super) fn bearer(token: &str) -> Vec<(&'static str, String)> {
    vec![("authorization", format!("Bearer {token}"))]
}

pub(super) async fn pat(pool: &PgPool, user: i64, scopes: &[&str]) -> String {
    let secret = format!("bgt_{}", uuid::Uuid::new_v4().simple());
    let hash = bigit_crypto::digest(&secret);
    let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_owned()).collect();
    let expires = time::OffsetDateTime::now_utc().unix_timestamp() + 86_400;
    bigit_db::tokens::issue(
        pool,
        user,
        "packages",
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

/// A deploy (`kind = deploy`) or project (`kind = project`) token with a bot user; a
/// project token's bot is a member at `level`.
pub(super) async fn repo_token(
    pool: &PgPool,
    project: i64,
    kind: &str,
    scopes: &[&str],
    level: i16,
) -> String {
    let prefix = if kind == "deploy" { "bgd_" } else { "bgp_" };
    let secret = format!("{prefix}{}", uuid::Uuid::new_v4().simple());
    let hash = bigit_crypto::digest(&secret);
    let bot = format!("bot_{}", uuid::Uuid::new_v4().simple());
    let user = sqlx::query!(
        "INSERT INTO users(username,email,name,is_bot,state) VALUES($1::text,$1::text||'@bots.test',$1::text,true,'active') RETURNING id",
        bot
    )
    .fetch_one(pool)
    .await
    .unwrap()
    .id;
    if kind == "project" {
        sqlx::query!(
            "INSERT INTO members(source_type,source_id,user_id,access_level) VALUES('project',$1,$2,$3)",
            project,
            user,
            level
        )
        .execute(pool)
        .await
        .unwrap();
    }
    let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_owned()).collect();
    sqlx::query!(
        "INSERT INTO repository_tokens(project_id,user_id,kind,name,token_hash,token_prefix,scopes,expires_at)
 VALUES($1,$2,$3,'token',$4,$5,$6,now()+interval '1 day')",
        project,
        user,
        kind,
        &hash[..],
        &secret[..8],
        &scopes
    )
    .execute(pool)
    .await
    .unwrap();
    secret
}

/// A running CI job of `project` started by `user`, its pipeline and `CI_JOB_TOKEN`.
pub(super) async fn job_token(pool: &PgPool, project: i64, user: i64) -> (i64, String) {
    let pipeline = sqlx::query!(
        "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
 VALUES($1,(SELECT coalesce(max(iid),0)+1 FROM ci_pipelines WHERE project_id=$1),'main',repeat('a',40),'push','running','{}',$2) RETURNING id",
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
    (pipeline, secret)
}

pub(super) struct Fixture {
    pub group: String,
    pub project: i64,
    /// A project of another group the members below cannot see.
    pub other: i64,
    pub maintainer: TestSession,
    pub developer: TestSession,
    pub reporter: TestSession,
    pub guest: TestSession,
    pub outsider: TestSession,
}

pub(super) async fn fixture(pool: &PgPool) -> Fixture {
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
    let outsider = signed_in(pool, false, false).await;
    let other_path = format!("o{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let other_group = ns::create_group(
        pool,
        outsider.user_id,
        None,
        other_path.clone(),
        &other_path,
    )
    .await
    .unwrap();
    let other = ns::create_project(
        pool,
        outsider.user_id,
        other_group,
        "Other".into(),
        "other",
        "private".into(),
    )
    .await
    .unwrap();
    let guest = users.pop().unwrap();
    let reporter = users.pop().unwrap();
    let developer = users.pop().unwrap();
    let maintainer = users.pop().unwrap();
    Fixture {
        group: group_path,
        project: project.id,
        other: other.id,
        maintainer,
        developer,
        reporter,
        guest,
        outsider,
    }
}

/// A raw ustar header.
fn header(path: &[u8], size: u64, flag: u8) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..path.len()].copy_from_slice(path);
    h[100..107].copy_from_slice(b"0000644");
    h[108..115].copy_from_slice(b"0000000");
    h[116..123].copy_from_slice(b"0000000");
    h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    h[136..147].copy_from_slice(b"00000000000");
    h[156] = flag;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
    h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    h
}

/// A gzip tar of regular files.
pub(super) fn tgz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (path, data) in entries {
        tar.extend_from_slice(&header(path.as_bytes(), data.len() as u64, b'0'));
        tar.extend_from_slice(data);
        tar.resize(tar.len().div_ceil(512) * 512, 0);
    }
    tar.extend_from_slice(&[0u8; 1024]);
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

fn sha256_hex(bytes: &[u8]) -> String {
    super::hex(&sha2::Sha256::digest(bytes))
}

// ---------------------------------------------------------------------------------------
// npm

fn npm_tarball(name: &str, version: &str, salt: &str) -> Vec<u8> {
    let manifest = json!({"name": name, "version": version, "main": "index.js"}).to_string();
    tgz(&[
        ("package/package.json", manifest.as_bytes()),
        (
            "package/README.md",
            format!("# {name}\n\nFrom the tarball.").as_bytes(),
        ),
        (
            "package/index.js",
            format!("module.exports = '{salt}';").as_bytes(),
        ),
    ])
}

/// What `npm publish` sends.
fn npm_body(name: &str, version: &str, tarball: &[u8], integrity: Option<String>) -> Vec<u8> {
    let sha512 = sha2::Sha512::digest(tarball);
    let sha1 = sha1::Sha1::digest(tarball);
    let integrity = integrity.unwrap_or_else(|| format!("sha512-{}", STANDARD.encode(sha512)));
    let file = format!("{name}-{version}.tgz");
    json!({
        "_id": name,
        "name": name,
        "description": "demo",
        "dist-tags": {"latest": version},
        "versions": {version: {
            "name": name, "version": version, "main": "index.js",
            "readme": "# Hello\n\nFrom the manifest.",
            "dist": {"integrity": integrity, "shasum": super::hex(&sha1), "tarball": format!("http://x/{file}")}
        }},
        "access": null,
        "_attachments": {file: {"content_type": "application/octet-stream", "data": STANDARD.encode(tarball), "length": tarball.len()}}
    })
    .to_string()
    .into_bytes()
}

fn npm_path(project: i64, name: &str) -> String {
    format!(
        "/api/v1/projects/{project}/packages/npm/{}",
        name.replacen('/', "%2f", 1)
    )
}

async fn npm_publish(pool: &PgPool, project: i64, token: &str, name: &str, version: &str) -> Reply {
    let tarball = npm_tarball(name, version, &uuid::Uuid::new_v4().to_string());
    let mut h = bearer(token);
    h.push(("content-type", "application/json".into()));
    call(
        pool,
        &settings(),
        "PUT",
        &npm_path(project, name),
        &h,
        npm_body(name, version, &tarball, None),
    )
    .await
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn npm_round_trip(pool: PgPool) {
    let f = fixture(&pool).await;
    let s = settings();
    let dev = pat(&pool, f.developer.user_id, &["write_package"]).await;
    let name = format!("@{}/demo", f.group);
    let tarball = npm_tarball(&name, "1.0.0", "one");
    let mut h = bearer(&dev);
    h.push(("content-type", "application/json".into()));
    let path = npm_path(f.project, &name);
    let r = call(
        &pool,
        &s,
        "PUT",
        &path,
        &h,
        npm_body(&name, "1.0.0", &tarball, None),
    )
    .await;
    assert_eq!(r.code(), 200, "{:?}", r.json());

    // Packument: tarball URL under the registry used, integrity, readme, tags.
    let r = call(&pool, &s, "GET", &path, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.code(), 200);
    let doc = r.json();
    let v = &doc["versions"]["1.0.0"];
    let tarball_url = v["dist"]["tarball"].as_str().unwrap().to_owned();
    assert_eq!(
        tarball_url,
        format!(
            "{ORIGIN}/api/v1/projects/{}/packages/npm/{name}/-/demo-1.0.0.tgz",
            f.project
        )
    );
    assert_eq!(
        v["dist"]["integrity"],
        format!("sha512-{}", STANDARD.encode(sha2::Sha512::digest(&tarball)))
    );
    assert_eq!(
        v["dist"]["shasum"],
        super::hex(&sha1::Sha1::digest(&tarball))
    );
    assert_eq!(doc["dist-tags"]["latest"], "1.0.0");
    assert_eq!(doc["readme"], "# Hello\n\nFrom the manifest.");
    assert!(v.get("readme").is_none());
    let etag = r.header("etag").unwrap().to_owned();
    let mut cond = bearer(&dev);
    cond.push(("if-none-match", etag.clone()));
    let r = call(&pool, &s, "GET", &path, &cond, Vec::new()).await;
    assert_eq!(r.code(), 304);

    // Abbreviated packument.
    let mut ab = bearer(&dev);
    ab.push((
        "accept",
        "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8".into(),
    ));
    let r = call(&pool, &s, "GET", &path, &ab, Vec::new()).await;
    assert_eq!(r.code(), 200);
    assert_eq!(
        r.header("content-type"),
        Some("application/vnd.npm.install-v1+json")
    );
    assert!(r.json()["versions"]["1.0.0"]["dist"]["tarball"].is_string());
    assert!(r.json().get("readme").is_none());

    // Tarball download: exact bytes, attachment, nosniff, ETag.
    let tpath = tarball_url.strip_prefix(ORIGIN).unwrap().to_owned();
    let r = call(&pool, &s, "GET", &tpath, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.code(), 200);
    assert_eq!(r.body, tarball);
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert!(
        r.header("content-disposition")
            .unwrap()
            .starts_with("attachment;")
    );
    assert_eq!(
        r.header("etag"),
        Some(format!("\"{}\"", sha256_hex(&tarball)).as_str())
    );

    // The instance registry finds it through the scope.
    let ipath = format!("/api/v1/packages/npm/{}", name.replacen('/', "%2f", 1));
    let r = call(&pool, &s, "GET", &ipath, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.code(), 200);
    assert_eq!(
        r.json()["versions"]["1.0.0"]["dist"]["tarball"],
        format!("{ORIGIN}/api/v1/packages/npm/{name}/-/demo-1.0.0.tgz")
    );
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("/api/v1/packages/npm/{name}/-/demo-1.0.0.tgz"),
        &bearer(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.body, tarball);

    // Re-publishing a version is refused, in npm's error format.
    let r = call(
        &pool,
        &s,
        "PUT",
        &path,
        &h,
        npm_body(&name, "1.0.0", &npm_tarball(&name, "1.0.0", "two"), None),
    )
    .await;
    assert_eq!(r.code(), 403);
    assert!(
        r.json()["error"]
            .as_str()
            .unwrap()
            .contains("already published")
    );

    // Integrity mismatch.
    let other = npm_tarball(&name, "1.1.0", "x");
    let wrong = format!(
        "sha512-{}",
        STANDARD.encode(sha2::Sha512::digest(b"something else"))
    );
    let r = call(
        &pool,
        &s,
        "PUT",
        &path,
        &h,
        npm_body(&name, "1.1.0", &other, Some(wrong)),
    )
    .await;
    assert_eq!(r.code(), 400);
    assert!(r.json()["error"].as_str().unwrap().contains("integrity"));

    // package.json inside the tarball must agree.
    let liar = npm_tarball(&name, "9.9.9", "x");
    let r = call(
        &pool,
        &s,
        "PUT",
        &path,
        &h,
        npm_body(&name, "1.2.0", &liar, None),
    )
    .await;
    assert_eq!(r.code(), 400);

    // Path traversal and absolute paths in the tarball.
    for evil in ["package/../../etc/passwd", "/etc/passwd"] {
        let bad = tgz(&[
            (
                "package/package.json",
                json!({"name": name, "version": "1.3.0"})
                    .to_string()
                    .as_bytes(),
            ),
            (evil, b"x"),
        ]);
        let r = call(
            &pool,
            &s,
            "PUT",
            &path,
            &h,
            npm_body(&name, "1.3.0", &bad, None),
        )
        .await;
        assert_eq!(r.code(), 400, "{evil}");
    }

    // Not gzip at all.
    let r = call(
        &pool,
        &s,
        "PUT",
        &path,
        &h,
        npm_body(&name, "1.3.0", b"plain text", None),
    )
    .await;
    assert_eq!(r.code(), 400);

    // Names: unscoped, wrong scope for the project, invalid characters, bad versions.
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!("/api/v1/projects/{}/packages/npm/demo", f.project),
        &h,
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 404);
    let foreign = "@elsewhere/demo";
    let r = call(
        &pool,
        &s,
        "PUT",
        &npm_path(f.project, foreign),
        &h,
        npm_body(foreign, "1.0.0", &npm_tarball(foreign, "1.0.0", "x"), None),
    )
    .await;
    assert_eq!(r.code(), 400);
    let r = call(
        &pool,
        &s,
        "GET",
        &npm_path(f.project, &format!("@{}/Bad%20Name", f.group)),
        &h,
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 404);
    let r = call(
        &pool,
        &s,
        "PUT",
        &path,
        &h,
        npm_body(&name, "v1.4", &npm_tarball(&name, "v1.4", "x"), None),
    )
    .await;
    assert_eq!(r.code(), 400);

    // Body larger than the cap (Content-Length and streamed).
    let mut big_h = h.clone();
    big_h.push(("content-length", (8u64 << 30).to_string()));
    let r = call(&pool, &s, "PUT", &path, &big_h, Vec::new()).await;
    assert_eq!(r.code(), 413);
    let mut small = settings();
    small.npm_bytes = 512;
    let r = call(
        &pool,
        &small,
        "PUT",
        &path,
        &h,
        npm_body(
            &name,
            "1.5.0",
            &npm_tarball(
                &name,
                "1.5.0",
                &(0..60)
                    .map(|_| uuid::Uuid::new_v4().to_string())
                    .collect::<String>(),
            ),
            None,
        ),
    )
    .await;
    assert_eq!(r.code(), 413);

    // A second version, dist-tags.
    let r = npm_publish(&pool, f.project, &dev, &name, "2.0.0-beta.1").await;
    assert_eq!(r.code(), 200);
    let tags = format!(
        "/api/v1/projects/{}/packages/npm/-/package/{}/dist-tags",
        f.project,
        name.replacen('/', "%2f", 1)
    );
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!("{tags}/beta"),
        &h,
        b"\"2.0.0-beta.1\"".to_vec(),
    )
    .await;
    assert_eq!(r.code(), 200);
    let r = call(&pool, &s, "GET", &tags, &bearer(&dev), Vec::new()).await;
    assert_eq!(
        r.json(),
        json!({"beta": "2.0.0-beta.1", "latest": "2.0.0-beta.1"})
    );
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!("{tags}/latest"),
        &h,
        b"\"1.0.0\"".to_vec(),
    )
    .await;
    assert_eq!(r.code(), 200);
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!("{tags}/next"),
        &h,
        b"\"7.7.7\"".to_vec(),
    )
    .await;
    assert_eq!(r.code(), 400);
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!("{tags}/1.0.0"),
        &h,
        b"\"1.0.0\"".to_vec(),
    )
    .await;
    assert_eq!(r.code(), 404);
    let r = call(
        &pool,
        &s,
        "DELETE",
        &format!("{tags}/beta"),
        &bearer(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    let r = call(&pool, &s, "GET", &tags, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.json(), json!({"latest": "1.0.0"}));
    let r = call(
        &pool,
        &s,
        "DELETE",
        &format!("{tags}/latest"),
        &bearer(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 400);

    // whoami and ping.
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("/api/v1/projects/{}/packages/npm/-/whoami", f.project),
        &bearer(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    assert!(r.json()["username"].as_str().unwrap().starts_with("user_"));
    let r = call(
        &pool,
        &s,
        "GET",
        "/api/v1/packages/npm/-/ping",
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);

    // Deprecate: Maintainer+ (a Developer may not), as npm sends it.
    let maint = pat(&pool, f.maintainer.user_id, &["api"]).await;
    let r = call(&pool, &s, "GET", &path, &bearer(&maint), Vec::new()).await;
    let mut doc = r.json();
    doc["versions"]["1.0.0"]["deprecated"] = json!("use 2.x");
    let body = serde_json::to_vec(&doc).unwrap();
    let mut mh = bearer(&maint);
    mh.push(("content-type", "application/json".into()));
    let r = call(&pool, &s, "PUT", &path, &h, body.clone()).await;
    assert_eq!(r.code(), 403);
    let r = call(&pool, &s, "PUT", &path, &mh, body).await;
    assert_eq!(r.code(), 200, "{:?}", r.json());
    let r = call(&pool, &s, "GET", &path, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.json()["versions"]["1.0.0"]["deprecated"], "use 2.x");

    // Unpublish one version (PUT without it, then the tarball DELETE), then the rest.
    let mut doc = r.json();
    let rev = doc["_rev"].as_str().unwrap().to_owned();
    doc["versions"]
        .as_object_mut()
        .unwrap()
        .remove("2.0.0-beta.1");
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!("{path}/-rev/{rev}"),
        &mh,
        serde_json::to_vec(&doc).unwrap(),
    )
    .await;
    assert_eq!(r.code(), 200);
    let r = call(
        &pool,
        &s,
        "DELETE",
        &format!(
            "/api/v1/projects/{}/packages/npm/{name}/-/demo-2.0.0-beta.1.tgz/-rev/{rev}",
            f.project
        ),
        &bearer(&maint),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    let r = call(&pool, &s, "GET", &path, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.json()["versions"].as_object().unwrap().len(), 1);
    let r = call(
        &pool,
        &s,
        "DELETE",
        &format!("{path}/-rev/{rev}"),
        &bearer(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 403);
    let r = call(
        &pool,
        &s,
        "DELETE",
        &format!("{path}/-rev/{rev}"),
        &bearer(&maint),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    let r = call(&pool, &s, "GET", &path, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.code(), 404);
    assert!(r.json()["error"].is_string());
    let audited = sqlx::query_scalar!(
        "SELECT count(*) FROM audit_events WHERE action IN ('package.unpublish','package.deprecate') AND entity_id=$1",
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited, Some(3));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn npm_authorization_matrix(pool: PgPool) {
    let f = fixture(&pool).await;
    let s = settings();
    let name = format!("@{}/matrix", f.group);
    let path = npm_path(f.project, &name);
    let dev = pat(&pool, f.developer.user_id, &["write_package"]).await;
    assert_eq!(
        npm_publish(&pool, f.project, &dev, &name, "1.0.0")
            .await
            .code(),
        200
    );

    let read_only = pat(&pool, f.developer.user_id, &["read_package"]).await;
    let no_scope = pat(&pool, f.developer.user_id, &["read_repository"]).await;
    let read_api = pat(&pool, f.reporter.user_id, &["read_api"]).await;
    let reporter = pat(&pool, f.reporter.user_id, &["write_package"]).await;
    let guest = pat(&pool, f.guest.user_id, &["write_package"]).await;
    let outsider = pat(&pool, f.outsider.user_id, &["write_package"]).await;
    let deploy_read = repo_token(&pool, f.project, "deploy", &["read_package"], 0).await;
    let deploy_write = repo_token(
        &pool,
        f.project,
        "deploy",
        &["read_package", "write_package"],
        0,
    )
    .await;
    let deploy_other = repo_token(
        &pool,
        f.other,
        "deploy",
        &["read_package", "write_package"],
        0,
    )
    .await;
    let project_dev = repo_token(
        &pool,
        f.project,
        "project",
        &["read_package", "write_package"],
        30,
    )
    .await;
    let project_reporter = repo_token(
        &pool,
        f.project,
        "project",
        &["read_package", "write_package"],
        20,
    )
    .await;
    let (_, job) = job_token(&pool, f.project, f.developer.user_id).await;
    let (_, job_other) = job_token(&pool, f.other, f.outsider.user_id).await;

    // Reading the packument.
    for (who, token, status) in [
        ("anonymous", None, 401),
        ("garbage", Some("bgt_notatoken"), 401),
        ("no package scope", Some(no_scope.as_str()), 403),
        ("outsider", Some(outsider.as_str()), 404),
        ("guest", Some(guest.as_str()), 404),
        ("reporter", Some(reporter.as_str()), 200),
        ("reporter read_api", Some(read_api.as_str()), 200),
        ("read_package", Some(read_only.as_str()), 200),
        ("deploy read", Some(deploy_read.as_str()), 200),
        (
            "deploy of another project",
            Some(deploy_other.as_str()),
            404,
        ),
        ("project token", Some(project_reporter.as_str()), 200),
        ("job token", Some(job.as_str()), 200),
        (
            "job token of another project",
            Some(job_other.as_str()),
            404,
        ),
    ] {
        let h = token.map(bearer).unwrap_or_default();
        let r = call(&pool, &s, "GET", &path, &h, Vec::new()).await;
        assert_eq!(r.code(), status, "GET as {who}");
        if status != 200 {
            assert!(r.json()["error"].is_string(), "npm error body for {who}");
        }
        if status == 401 {
            assert!(r.header("www-authenticate").is_some());
        }
    }
    // JOB-TOKEN header and Basic auth work too.
    let r = call(
        &pool,
        &s,
        "GET",
        &path,
        &[("job-token", job.clone())],
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    let basic = format!("Basic {}", STANDARD.encode(format!("anyone:{reporter}")));
    let r = call(
        &pool,
        &s,
        "GET",
        &path,
        &[("authorization", basic)],
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);

    // Publishing.
    let mut v = 1;
    for (who, token, status) in [
        ("read_package only", read_only.as_str(), 403),
        ("read_api", read_api.as_str(), 403),
        ("reporter", reporter.as_str(), 403),
        ("guest", guest.as_str(), 404),
        ("outsider", outsider.as_str(), 404),
        ("deploy read", deploy_read.as_str(), 403),
        ("deploy write", deploy_write.as_str(), 200),
        ("deploy of another project", deploy_other.as_str(), 404),
        ("project token (reporter)", project_reporter.as_str(), 403),
        ("project token (developer)", project_dev.as_str(), 200),
        ("job token", job.as_str(), 200),
        ("job token of another project", job_other.as_str(), 404),
        ("developer", dev.as_str(), 200),
    ] {
        v += 1;
        let r = npm_publish(&pool, f.project, token, &name, &format!("{v}.0.0")).await;
        assert_eq!(r.code(), status, "publish as {who}: {:?}", r.json());
    }
    // The job token links the package to its pipeline.
    let linked = sqlx::query_scalar!(
        "SELECT count(*) FROM packages WHERE project_id=$1 AND pipeline_id IS NOT NULL",
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(linked, Some(1));

    // Unpublishing needs Maintainer: tokens that cannot delete are refused.
    let rev = "1-x";
    for (who, token, status) in [
        ("developer", dev.as_str(), 403),
        ("deploy write", deploy_write.as_str(), 403),
        ("job token", job.as_str(), 403),
        ("reporter", reporter.as_str(), 403),
        ("outsider", outsider.as_str(), 404),
    ] {
        let r = call(
            &pool,
            &s,
            "DELETE",
            &format!("{path}/-rev/{rev}"),
            &bearer(token),
            Vec::new(),
        )
        .await;
        assert_eq!(r.code(), status, "unpublish as {who}");
    }

    // Packages turned off: not found for everyone.
    sqlx::query!(
        "UPDATE projects SET packages_enabled=false WHERE id=$1",
        f.project
    )
    .execute(&pool)
    .await
    .unwrap();
    let r = call(&pool, &s, "GET", &path, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.code(), 404);
    sqlx::query!(
        "UPDATE projects SET packages_enabled=true WHERE id=$1",
        f.project
    )
    .execute(&pool)
    .await
    .unwrap();

    // Archived projects can be read but not written.
    sqlx::query!(
        "UPDATE projects SET archived_at=now() WHERE id=$1",
        f.project
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        call(&pool, &s, "GET", &path, &bearer(&dev), Vec::new())
            .await
            .code(),
        200
    );
    assert_eq!(
        npm_publish(&pool, f.project, &dev, &name, "99.0.0")
            .await
            .code(),
        403
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn npm_instance_publish_and_name_ownership(pool: PgPool) {
    let f = fixture(&pool).await;
    let s = settings();
    let name = format!("@{}/inst", f.group);
    let ipath = format!("/api/v1/packages/npm/{}", name.replacen('/', "%2f", 1));
    let tarball = npm_tarball(&name, "1.0.0", "i");
    let body = npm_body(&name, "1.0.0", &tarball, None);
    // A Developer cannot create the group's packages project.
    let dev = pat(&pool, f.developer.user_id, &["write_package"]).await;
    let r = call(&pool, &s, "PUT", &ipath, &bearer(&dev), body.clone()).await;
    assert_eq!(r.code(), 400);
    // A Maintainer publishing for a new name gets it created.
    let maint = pat(&pool, f.maintainer.user_id, &["write_package"]).await;
    let r = call(&pool, &s, "PUT", &ipath, &bearer(&maint), body).await;
    assert_eq!(r.code(), 200, "{:?}", r.json());
    let holder = sqlx::query_scalar!(
        "SELECT p.full_path::text FROM packages k JOIN projects p ON p.id=k.project_id WHERE k.name=$1",
        name
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(holder, Some(format!("{}/packages", f.group)));
    // Later versions go to the same project, also for developers.
    let tarball = npm_tarball(&name, "1.1.0", "j");
    let r = call(
        &pool,
        &s,
        "PUT",
        &ipath,
        &bearer(&dev),
        npm_body(&name, "1.1.0", &tarball, None),
    )
    .await;
    assert_eq!(r.code(), 200);
    // Another project of the group cannot take the name.
    let r = npm_publish(&pool, f.project, &dev, &name, "2.0.0").await;
    assert_eq!(r.code(), 403);
    assert!(
        r.json()["error"]
            .as_str()
            .unwrap()
            .contains("another project")
    );
    // Unknown scope.
    let r = call(
        &pool,
        &s,
        "GET",
        "/api/v1/packages/npm/@nosuchgroup%2fx",
        &bearer(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 404);
    // A group the user cannot see looks the same.
    let outsider = pat(&pool, f.outsider.user_id, &["read_package"]).await;
    let r = call(&pool, &s, "GET", &ipath, &bearer(&outsider), Vec::new()).await;
    assert_eq!(r.code(), 404);
}

/// REG-7: publishing a name held by a project the caller cannot see answers exactly like
/// publishing an unclaimed name, so private package names cannot be enumerated.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn private_package_names_do_not_leak(pool: PgPool) {
    let f = fixture(&pool).await;
    let s = settings();
    // Every signed-in user sees an internal group, not its private projects.
    sqlx::query!(
        "UPDATE groups g SET visibility='internal' FROM namespaces n WHERE g.namespace_id=n.id AND n.full_path=$1::text::citext",
        f.group
    )
    .execute(&pool)
    .await
    .unwrap();
    let dev = pat(&pool, f.developer.user_id, &["write_package"]).await;
    let outsider = pat(&pool, f.outsider.user_id, &["write_package"]).await;
    // npm: the private project holds @group/secret.
    let secret = format!("@{}/secret", f.group);
    let fresh = format!("@{}/fresh", f.group);
    assert_eq!(
        npm_publish(&pool, f.project, &dev, &secret, "1.0.0")
            .await
            .code(),
        200
    );
    let publish = |name: String| {
        let (pool, s, outsider) = (pool.clone(), s.clone(), outsider.clone());
        async move {
            let tarball = npm_tarball(&name, "9.9.9", "x");
            let mut h = bearer(&outsider);
            h.push(("content-type", "application/json".into()));
            call(
                &pool,
                &s,
                "PUT",
                &format!("/api/v1/packages/npm/{}", name.replacen('/', "%2f", 1)),
                &h,
                npm_body(&name, "9.9.9", &tarball, None),
            )
            .await
        }
    };
    let (held, unclaimed) = (publish(secret.clone()).await, publish(fresh).await);
    assert_eq!(held.code(), unclaimed.code());
    assert_eq!(held.json(), unclaimed.json());
    assert_eq!(held.code(), 400, "{:?}", held.json());
    // cargo: the private project holds `secretcrate`.
    let r = cargo_publish(&pool, &f.group, &dev, "secretcrate", "1.0.0").await;
    assert_eq!(r.code(), 200, "{:?}", r.json());
    let held = cargo_publish(&pool, &f.group, &outsider, "secretcrate", "2.0.0").await;
    let unclaimed = cargo_publish(&pool, &f.group, &outsider, "freshcrate", "2.0.0").await;
    assert_eq!(held.code(), unclaimed.code());
    assert_eq!(held.json(), unclaimed.json());
    assert_ne!(held.code(), 200);
    // Nothing was published by the outsider.
    let count = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM package_files WHERE creator_id=$1"#,
        f.outsider.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
}

// ---------------------------------------------------------------------------------------
// cargo

fn crate_file(name: &str, vers: &str, extra_toml: &str, root: Option<&str>) -> Vec<u8> {
    let root = root.map_or_else(|| format!("{name}-{vers}"), str::to_owned);
    let toml = format!(
        "[package]\nname = \"{name}\"\nversion = \"{vers}\"\nedition = \"2021\"\n{extra_toml}"
    );
    tgz(&[
        (&format!("{root}/Cargo.toml"), toml.as_bytes()),
        (
            &format!("{root}/src/lib.rs"),
            format!(
                "pub fn v() -> &'static str {{ \"{vers}-{}\" }}",
                uuid::Uuid::new_v4()
            )
            .as_bytes(),
        ),
    ])
}

fn crate_meta(name: &str, vers: &str) -> Value {
    json!({
        "name": name, "vers": vers,
        "deps": [{"name": "serde", "version_req": "^1", "features": ["derive"], "optional": true,
                  "default_features": true, "target": null, "kind": "normal",
                  "registry": "https://github.com/rust-lang/crates.io-index", "explicit_name_in_toml": null}],
        "features": {"default": [], "json": ["dep:serde"]},
        "authors": ["A"], "description": "A demo crate", "documentation": null, "homepage": null,
        "readme": "# Demo\n\nHello.", "readme_file": "README.md", "keywords": ["demo"], "categories": [],
        "license": "MIT", "license_file": null, "repository": null, "badges": {}, "links": null,
        "rust_version": "1.70"
    })
}

fn cargo_body(meta: &Value, file: &[u8]) -> Vec<u8> {
    let json = serde_json::to_vec(meta).unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&(file.len() as u32).to_le_bytes());
    out.extend_from_slice(file);
    out
}

fn cargo_auth(token: &str) -> Vec<(&'static str, String)> {
    // cargo sends the token without a scheme.
    vec![("authorization", token.to_owned())]
}

async fn cargo_publish(pool: &PgPool, group: &str, token: &str, name: &str, vers: &str) -> Reply {
    let file = crate_file(
        name,
        vers,
        "[package.metadata.bigit]\nproject = \"app\"\n",
        None,
    );
    call(
        pool,
        &settings(),
        "PUT",
        &format!("/api/v1/packages/cargo/{group}/api/v1/crates/new"),
        &cargo_auth(token),
        cargo_body(&crate_meta(name, vers), &file),
    )
    .await
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn cargo_round_trip(pool: PgPool) {
    let f = fixture(&pool).await;
    let s = settings();
    let base = format!("/api/v1/packages/cargo/{}", f.group);
    let dev = pat(&pool, f.developer.user_id, &["write_package"]).await;

    // config.json needs a token; cargo learns where to log in.
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("{base}/index/config.json"),
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 401);
    assert_eq!(
        r.header("www-authenticate"),
        Some(format!("Cargo login_url=\"{ORIGIN}/-/profile/tokens\"").as_str())
    );
    assert!(r.json()["errors"][0]["detail"].is_string());
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("{base}/index/config.json"),
        &cargo_auth(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    assert_eq!(
        r.json(),
        json!({"dl": format!("{ORIGIN}{base}/api/v1/crates"), "api": format!("{ORIGIN}{base}"), "auth-required": true})
    );

    // Publish (into the project named by package.metadata.bigit.project).
    let file = crate_file(
        "Demo-Crate",
        "0.1.0",
        "[package.metadata.bigit]\nproject = \"app\"\n",
        None,
    );
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!("{base}/api/v1/crates/new"),
        &cargo_auth(&dev),
        cargo_body(&crate_meta("Demo-Crate", "0.1.0"), &file),
    )
    .await;
    assert_eq!(r.code(), 200, "{:?}", r.json());
    assert!(r.json()["warnings"].is_object());
    let project = sqlx::query_scalar!("SELECT project_id FROM packages WHERE name='Demo-Crate'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(project, f.project);

    // The index line.
    let index = format!("{base}/index/de/mo/demo-crate");
    let r = call(&pool, &s, "GET", &index, &cargo_auth(&dev), Vec::new()).await;
    assert_eq!(r.code(), 200);
    let text = String::from_utf8(r.body.clone()).unwrap();
    assert_eq!(text.lines().count(), 1);
    let line: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(line["name"], "Demo-Crate");
    assert_eq!(line["vers"], "0.1.0");
    assert_eq!(line["cksum"], sha256_hex(&file));
    assert_eq!(line["yanked"], false);
    assert_eq!(line["v"], 2);
    assert_eq!(line["features2"], json!({"json": ["dep:serde"]}));
    assert_eq!(line["deps"][0]["req"], "^1");
    assert_eq!(
        line["deps"][0]["registry"],
        "https://github.com/rust-lang/crates.io-index"
    );
    assert_eq!(line["rust_version"], "1.70");
    let etag = r.header("etag").unwrap().to_owned();
    let mut cond = cargo_auth(&dev);
    cond.push(("if-none-match", etag.clone()));
    assert_eq!(
        call(&pool, &s, "GET", &index, &cond, Vec::new())
            .await
            .code(),
        304
    );
    // `-` and `_` and case name the same crate; the index path must be lowercase.
    assert_eq!(
        call(
            &pool,
            &s,
            "GET",
            &format!("{base}/index/de/mo/demo_crate"),
            &cargo_auth(&dev),
            Vec::new()
        )
        .await
        .code(),
        200
    );
    assert_eq!(
        call(
            &pool,
            &s,
            "GET",
            &format!("{base}/index/De/mo/Demo-crate"),
            &cargo_auth(&dev),
            Vec::new()
        )
        .await
        .code(),
        404
    );
    assert_eq!(
        call(
            &pool,
            &s,
            "GET",
            &format!("{base}/index/3/d/dem"),
            &cargo_auth(&dev),
            Vec::new()
        )
        .await
        .code(),
        404
    );

    // Download.
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("{base}/api/v1/crates/Demo-Crate/0.1.0/download"),
        &cargo_auth(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    assert_eq!(r.body, file);
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("{base}/api/v1/crates/demo_crate/0.1.0/download"),
        &cargo_auth(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.body, file);

    // Yank and unyank change the index (and its ETag).
    let r = call(
        &pool,
        &s,
        "DELETE",
        &format!("{base}/api/v1/crates/Demo-Crate/0.1.0/yank"),
        &cargo_auth(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    assert_eq!(r.json(), json!({"ok": true}));
    let r = call(&pool, &s, "GET", &index, &cond, Vec::new()).await;
    assert_eq!(r.code(), 200);
    assert!(
        String::from_utf8(r.body)
            .unwrap()
            .contains("\"yanked\":true")
    );
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!("{base}/api/v1/crates/Demo-Crate/0.1.0/unyank"),
        &cargo_auth(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    assert_eq!(
        call(&pool, &s, "GET", &index, &cond, Vec::new())
            .await
            .code(),
        304
    );

    // Duplicates (also with other build metadata) and name collisions.
    assert_eq!(
        cargo_publish(&pool, &f.group, &dev, "Demo-Crate", "0.1.0")
            .await
            .code(),
        403
    );
    assert_eq!(
        cargo_publish(&pool, &f.group, &dev, "Demo-Crate", "0.1.0+build.5")
            .await
            .code(),
        403
    );
    assert_eq!(
        cargo_publish(&pool, &f.group, &dev, "demo_crate", "0.2.0")
            .await
            .code(),
        200
    );

    // Search.
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("{base}/api/v1/crates?q=demo&per_page=5"),
        &cargo_auth(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
    assert_eq!(r.json()["meta"]["total"], 1);
    assert_eq!(r.json()["crates"][0]["max_version"], "0.2.0");
    assert_eq!(r.json()["crates"][0]["description"], "A demo crate");

    // Owners are not supported.
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("{base}/api/v1/crates/demo/owners"),
        &cargo_auth(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 400);
    assert!(
        r.json()["errors"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("owners")
    );

    // Malformed publishes.
    let new = format!("{base}/api/v1/crates/new");
    let good = crate_file("other", "1.0.0", "", None);
    let mut truncated = cargo_body(&crate_meta("other", "1.0.0"), &good);
    truncated.truncate(truncated.len() - 10);
    let mut trailing = cargo_body(&crate_meta("other", "1.0.0"), &good);
    trailing.push(0);
    let mut huge_meta = Vec::new();
    huge_meta.extend_from_slice(&u32::MAX.to_le_bytes());
    let mut huge_crate = Vec::new();
    let json_meta = serde_json::to_vec(&crate_meta("other", "1.0.0")).unwrap();
    huge_crate.extend_from_slice(&(json_meta.len() as u32).to_le_bytes());
    huge_crate.extend_from_slice(&json_meta);
    huge_crate.extend_from_slice(&u32::MAX.to_le_bytes());
    for (what, body, status) in [
        ("empty", Vec::new(), 400),
        ("truncated", truncated, 400),
        ("trailing bytes", trailing, 400),
        ("metadata too large", huge_meta, 413),
        ("crate too large", huge_crate, 413),
        ("not json", cargo_body(&json!("x"), &good), 400),
        (
            "bad name",
            cargo_body(
                &crate_meta("con", "1.0.0"),
                &crate_file("con", "1.0.0", "", None),
            ),
            400,
        ),
        (
            "bad name chars",
            cargo_body(&crate_meta("a/b", "1.0.0"), &good),
            400,
        ),
        (
            "bad version",
            cargo_body(&crate_meta("other", "1.0"), &good),
            400,
        ),
        (
            "wrong top-level dir",
            cargo_body(
                &crate_meta("other", "1.0.0"),
                &crate_file("other", "1.0.0", "", Some("evil")),
            ),
            400,
        ),
        (
            "Cargo.toml mismatch",
            cargo_body(
                &crate_meta("other", "2.0.0"),
                &tgz(&[(
                    "other-2.0.0/Cargo.toml",
                    b"[package]\nname=\"other\"\nversion=\"1.0.0\"\n",
                )]),
            ),
            400,
        ),
        (
            "traversal",
            cargo_body(
                &crate_meta("other", "1.0.0"),
                &tgz(&[
                    (
                        "other-1.0.0/Cargo.toml",
                        b"[package]\nname=\"other\"\nversion=\"1.0.0\"\n",
                    ),
                    ("other-1.0.0/../../x", b"x"),
                ]),
            ),
            400,
        ),
    ] {
        let r = call(&pool, &s, "PUT", &new, &cargo_auth(&dev), body).await;
        assert_eq!(r.code(), status, "{what}: {:?}", r.json());
        assert!(r.json()["errors"][0]["detail"].is_string(), "{what}");
    }
    let mut dep = crate_meta("other", "1.0.0");
    dep["deps"][0]["version_req"] = json!("not a req");
    let r = call(
        &pool,
        &s,
        "PUT",
        &new,
        &cargo_auth(&dev),
        cargo_body(&dep, &good),
    )
    .await;
    assert_eq!(r.code(), 400);
    // A crate larger than the cap.
    let mut small = settings();
    small.cargo_bytes = 64;
    let r = call(
        &pool,
        &small,
        "PUT",
        &new,
        &cargo_auth(&dev),
        cargo_body(&crate_meta("other", "1.0.0"), &good),
    )
    .await;
    assert_eq!(r.code(), 413);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn cargo_authorization_matrix(pool: PgPool) {
    let f = fixture(&pool).await;
    let s = settings();
    let base = format!("/api/v1/packages/cargo/{}", f.group);
    let dev = pat(&pool, f.developer.user_id, &["write_package"]).await;
    assert_eq!(
        cargo_publish(&pool, &f.group, &dev, "matrix", "1.0.0")
            .await
            .code(),
        200
    );
    let no_scope = pat(&pool, f.reporter.user_id, &["read_repository"]).await;
    let reporter = pat(&pool, f.reporter.user_id, &["read_package"]).await;
    let reporter_w = pat(&pool, f.reporter.user_id, &["write_package"]).await;
    let guest = pat(&pool, f.guest.user_id, &["read_package"]).await;
    let outsider = pat(&pool, f.outsider.user_id, &["read_package"]).await;
    let outsider_w = pat(&pool, f.outsider.user_id, &["write_package"]).await;
    let deploy = repo_token(
        &pool,
        f.project,
        "deploy",
        &["read_package", "write_package"],
        0,
    )
    .await;
    let deploy_other = repo_token(&pool, f.other, "deploy", &["read_package"], 0).await;
    let (_, job) = job_token(&pool, f.project, f.developer.user_id).await;
    let (_, job_other) = job_token(&pool, f.other, f.outsider.user_id).await;
    let index = format!("{base}/index/ma/tr/matrix");
    let config = format!("{base}/index/config.json");
    for (who, token, config_status, index_status) in [
        ("anonymous", None, 401, 401),
        ("no package scope", Some(no_scope.as_str()), 403, 403),
        ("outsider", Some(outsider.as_str()), 404, 404),
        ("guest", Some(guest.as_str()), 200, 404),
        ("reporter", Some(reporter.as_str()), 200, 200),
        ("deploy", Some(deploy.as_str()), 200, 200),
        (
            "deploy of another project",
            Some(deploy_other.as_str()),
            404,
            404,
        ),
        ("job token", Some(job.as_str()), 200, 200),
        (
            "job token of another project",
            Some(job_other.as_str()),
            404,
            404,
        ),
    ] {
        let h = token.map(cargo_auth).unwrap_or_default();
        let r = call(&pool, &s, "GET", &config, &h, Vec::new()).await;
        assert_eq!(r.code(), config_status, "config as {who}");
        let r = call(&pool, &s, "GET", &index, &h, Vec::new()).await;
        assert_eq!(r.code(), index_status, "index as {who}");
        assert!(r.code() == 200 || r.json()["errors"][0]["detail"].is_string());
    }
    let mut v = 1;
    for (who, token, status) in [
        ("reporter", reporter_w.as_str(), 403),
        ("read scope", reporter.as_str(), 403),
        ("outsider", outsider_w.as_str(), 404),
        ("deploy", deploy.as_str(), 200),
        ("job token", job.as_str(), 200),
        ("job token of another project", job_other.as_str(), 404),
    ] {
        v += 1;
        let r = cargo_publish(&pool, &f.group, token, "matrix", &format!("{v}.0.0")).await;
        assert_eq!(r.code(), status, "publish as {who}: {:?}", r.json());
    }
    for (who, token, status) in [
        ("reporter", reporter_w.as_str(), 403),
        ("outsider", outsider_w.as_str(), 404),
        ("read scope", reporter.as_str(), 403),
        ("developer", dev.as_str(), 200),
    ] {
        let r = call(
            &pool,
            &s,
            "DELETE",
            &format!("{base}/api/v1/crates/matrix/1.0.0/yank"),
            &cargo_auth(token),
            Vec::new(),
        )
        .await;
        assert_eq!(r.code(), status, "yank as {who}");
    }
    let audited = sqlx::query_scalar!(
        "SELECT count(*) FROM audit_events WHERE action='package.yank' AND entity_id=$1",
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited, Some(1));
    // Search only shows crates of readable projects.
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("{base}/api/v1/crates?q=matrix"),
        &cargo_auth(&reporter),
        Vec::new(),
    )
    .await;
    assert_eq!(r.json()["meta"]["total"], 1);
    let r = call(
        &pool,
        &s,
        "GET",
        &format!("{base}/api/v1/crates?q=matrix"),
        &cargo_auth(&guest),
        Vec::new(),
    )
    .await;
    assert_eq!(r.json()["meta"]["total"], 0);
}

// ---------------------------------------------------------------------------------------
// generic

fn generic(project: i64, name: &str, version: &str, file: &str) -> String {
    format!("/api/v1/projects/{project}/packages/generic/{name}/{version}/{file}")
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn generic_round_trip_and_matrix(pool: PgPool) {
    let f = fixture(&pool).await;
    let s = settings();
    let dev = pat(&pool, f.developer.user_id, &["write_package"]).await;
    let content = format!("binary {}", uuid::Uuid::new_v4()).into_bytes();
    let path = generic(f.project, "tool", "1.2.3", "tool-linux.tar.gz");
    let r = call(
        &pool,
        &s,
        "PUT",
        &path,
        &[("private-token", dev.clone())],
        content.clone(),
    )
    .await;
    assert_eq!(r.code(), 201, "{:?}", r.json());
    assert_eq!(r.json()["file_sha256"], sha256_hex(&content));
    assert_eq!(r.json()["message"], "201 Created");
    assert_eq!(r.json()["size"], content.len());

    let r = call(&pool, &s, "GET", &path, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.code(), 200);
    assert_eq!(r.body, content);
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(r.header("content-type"), Some("application/octet-stream"));
    assert!(
        r.header("content-disposition")
            .unwrap()
            .starts_with("attachment; filename=\"tool-linux.tar.gz\"")
    );
    let r = call(&pool, &s, "HEAD", &path, &bearer(&dev), Vec::new()).await;
    assert_eq!(r.code(), 200);
    assert!(r.body.is_empty());
    assert_eq!(
        r.header("content-length"),
        Some(content.len().to_string().as_str())
    );

    // `latest` by SemVer, `select=package_file`, hidden uploads.
    let newer = format!("newer {}", uuid::Uuid::new_v4()).into_bytes();
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!(
            "{}?select=package_file",
            generic(f.project, "tool", "1.10.0", "tool-linux.tar.gz")
        ),
        &bearer(&dev),
        newer.clone(),
    )
    .await;
    assert_eq!(r.code(), 201);
    assert_eq!(r.json()["file_name"], "tool-linux.tar.gz");
    assert_eq!(r.json()["file_sha256"], sha256_hex(&newer));
    assert!(r.json()["id"].is_i64());
    let r = call(
        &pool,
        &s,
        "GET",
        &generic(f.project, "tool", "latest", "tool-linux.tar.gz"),
        &bearer(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.body, newer);
    let r = call(
        &pool,
        &s,
        "PUT",
        &format!(
            "{}?status=hidden",
            generic(f.project, "tool", "2.0.0", "x.bin")
        ),
        &bearer(&dev),
        b"hidden".to_vec(),
    )
    .await;
    assert_eq!(r.code(), 201);

    // Same file again: refused; another file in the same version: fine.
    assert_eq!(
        call(&pool, &s, "PUT", &path, &bearer(&dev), content.clone())
            .await
            .code(),
        409
    );
    assert_eq!(
        call(
            &pool,
            &s,
            "PUT",
            &generic(f.project, "tool", "1.2.3", "tool-mac.tar.gz"),
            &bearer(&dev),
            content.clone()
        )
        .await
        .code(),
        201
    );

    // Validation.
    for (name, version, file) in [
        (".hidden", "1.0.0", "a"),
        ("tool", "latest", "a"),
        ("tool", "1.0.0", "..%2fetc"),
        ("tool", "1.0.0", "a%2fb"),
        ("to%20ol", "1.0.0", "a"),
        ("tool", "1.0.0", "a%00"),
    ] {
        let r = call(
            &pool,
            &s,
            "PUT",
            &generic(f.project, name, version, file),
            &bearer(&dev),
            b"x".to_vec(),
        )
        .await;
        assert!(
            matches!(r.code(), 400 | 404),
            "{name}/{version}/{file}: {}",
            r.code()
        );
    }
    for q in ["status=public", "select=other"] {
        let r = call(
            &pool,
            &s,
            "PUT",
            &format!("{}?{q}", generic(f.project, "tool", "3.0.0", "a")),
            &bearer(&dev),
            b"x".to_vec(),
        )
        .await;
        assert_eq!(r.code(), 400, "{q}");
    }
    // Problem+json errors (this is the REST API).
    let r = call(
        &pool,
        &s,
        "GET",
        &generic(f.project, "tool", "9.9.9", "a"),
        &bearer(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 404);
    assert_eq!(r.header("content-type"), Some("application/problem+json"));

    // Size cap (streamed and declared) and quota.
    let big = vec![7u8; (64 << 10) + 1];
    assert_eq!(
        call(
            &pool,
            &s,
            "PUT",
            &generic(f.project, "big", "1.0.0", "b"),
            &bearer(&dev),
            big
        )
        .await
        .code(),
        413
    );
    let mut tiny_quota = settings();
    tiny_quota.quota = 10;
    assert_eq!(
        call(
            &pool,
            &tiny_quota,
            "PUT",
            &generic(f.project, "q", "1.0.0", "b"),
            &bearer(&dev),
            b"more than ten bytes".to_vec()
        )
        .await
        .code(),
        413
    );
    let stored = sqlx::query_scalar!(
        "SELECT count(*) FROM package_files WHERE project_id=$1",
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored, Some(4));

    // Authorization matrix.
    let no_scope = pat(&pool, f.developer.user_id, &["read_repository"]).await;
    let reporter = pat(&pool, f.reporter.user_id, &["write_package"]).await;
    let guest = pat(&pool, f.guest.user_id, &["write_package"]).await;
    let outsider = pat(&pool, f.outsider.user_id, &["write_package"]).await;
    let deploy = repo_token(&pool, f.project, "deploy", &["read_package"], 0).await;
    let (pipeline, job) = job_token(&pool, f.project, f.developer.user_id).await;
    let (_, job_other) = job_token(&pool, f.other, f.outsider.user_id).await;
    for (who, h, get, put) in [
        ("anonymous", vec![], 401, 401),
        ("no scope", bearer(&no_scope), 403, 403),
        ("outsider", bearer(&outsider), 404, 404),
        ("guest", bearer(&guest), 404, 404),
        ("reporter", bearer(&reporter), 200, 403),
        (
            "deploy read",
            vec![("deploy-token", deploy.clone())],
            200,
            403,
        ),
        ("job token", vec![("job-token", job.clone())], 200, 201),
        (
            "job token of another project",
            vec![("job-token", job_other.clone())],
            404,
            404,
        ),
    ] {
        let r = call(&pool, &s, "GET", &path, &h, Vec::new()).await;
        assert_eq!(r.code(), get, "GET as {who}");
        let r = call(
            &pool,
            &s,
            "PUT",
            &generic(
                f.project,
                "ci",
                "1.0.0",
                &format!("{}.bin", who.replace(' ', "-")),
            ),
            &h,
            b"ci".to_vec(),
        )
        .await;
        assert_eq!(r.code(), put, "PUT as {who}");
    }
    let linked = sqlx::query_scalar!(
        "SELECT pipeline_id FROM packages WHERE project_id=$1 AND name='ci'",
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(linked, Some(pipeline));
    // By project path too.
    let full = sqlx::query_scalar!(
        "SELECT full_path::text FROM projects WHERE id=$1",
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .unwrap();
    let r = call(
        &pool,
        &s,
        "GET",
        &format!(
            "/api/v1/projects/{}/packages/generic/tool/1.2.3/tool-linux.tar.gz",
            full.replace('/', "%2F")
        ),
        &bearer(&dev),
        Vec::new(),
    )
    .await;
    assert_eq!(r.code(), 200);
}

// ---------------------------------------------------------------------------------------
// UI API and cleanup

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn ui_api_and_cleanup(pool: PgPool) {
    let f = fixture(&pool).await;
    let s = settings();
    let dev = pat(&pool, f.developer.user_id, &["write_package"]).await;
    let name = format!("@{}/ui", f.group);
    assert_eq!(
        npm_publish(&pool, f.project, &dev, &name, "1.0.0")
            .await
            .code(),
        200
    );
    assert_eq!(
        cargo_publish(&pool, &f.group, &dev, "uicrate", "0.1.0")
            .await
            .code(),
        200
    );
    let shared = format!("shared {}", uuid::Uuid::new_v4()).into_bytes();
    for v in ["1.0.0", "2.0.0"] {
        let r = call(
            &pool,
            &s,
            "PUT",
            &generic(f.project, "gen", v, "f.bin"),
            &bearer(&dev),
            shared.clone(),
        )
        .await;
        assert_eq!(r.code(), 201);
    }
    let base = format!("/api/v1/projects/{}/packages", f.project);

    // Reads: Reporter+; hidden projects 404.
    for (who, status) in [
        (None, 404),
        (Some(&f.outsider), 404),
        (Some(&f.guest), 404),
        (Some(&f.reporter), 200),
    ] {
        assert_eq!(
            ui(&pool, "GET", &base, who, Value::Null).await.code(),
            status
        );
        assert_eq!(
            ui(&pool, "GET", &format!("{base}/settings"), who, Value::Null)
                .await
                .code(),
            status
        );
    }
    let r = ui(
        &pool,
        "GET",
        &format!("{base}?per_page=2"),
        Some(&f.reporter),
        Value::Null,
    )
    .await;
    let page = r.json();
    assert_eq!(page.as_array().unwrap().len(), 2);
    assert_eq!(page[0]["package_type"], "generic");
    assert_eq!(page[0]["version"], "2.0.0");
    assert_eq!(page[0]["creator"]["id"], f.developer.user_id);
    let next = r.header("x-next-cursor").unwrap().to_owned();
    assert!(
        r.header("link")
            .unwrap()
            .contains(&format!("cursor={next}"))
    );
    let r = ui(
        &pool,
        "GET",
        &format!("{base}?per_page=2&cursor={next}"),
        Some(&f.reporter),
        Value::Null,
    )
    .await;
    assert_eq!(r.json().as_array().unwrap().len(), 2);
    assert!(r.header("x-next-cursor").is_none());
    let r = ui(
        &pool,
        "GET",
        &format!("{base}?package_type=cargo"),
        Some(&f.reporter),
        Value::Null,
    )
    .await;
    assert_eq!(r.json().as_array().unwrap().len(), 1);
    let r = ui(
        &pool,
        "GET",
        &format!("{base}?package_name=UI"),
        Some(&f.reporter),
        Value::Null,
    )
    .await;
    assert_eq!(r.json().as_array().unwrap().len(), 2);
    for bad in [
        "package_type=maven",
        "status=gone",
        "per_page=0",
        "cursor=-1",
        "unknown=1",
    ] {
        assert_eq!(
            ui(
                &pool,
                "GET",
                &format!("{base}?{bad}"),
                Some(&f.reporter),
                Value::Null
            )
            .await
            .code(),
            400,
            "{bad}"
        );
    }

    // Detail: README rendered, files, versions, tags, registry URL.
    let npm_id = sqlx::query_scalar!(
        "SELECT id FROM packages WHERE project_id=$1 AND package_type='npm'",
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let r = ui(
        &pool,
        "GET",
        &format!("{base}/{npm_id}"),
        Some(&f.reporter),
        Value::Null,
    )
    .await;
    assert_eq!(r.code(), 200);
    let d = r.json();
    assert!(
        d["readme_html"]
            .as_str()
            .unwrap()
            .contains("<h1>Hello</h1>")
    );
    assert_eq!(d["tags"], json!(["latest"]));
    assert_eq!(d["files"][0]["file_name"], "ui-1.0.0.tgz");
    assert!(d["files"][0]["file_sha512"].is_string());
    assert_eq!(d["versions"][0]["version"], "1.0.0");
    assert_eq!(d["registry_url"], format!("{ORIGIN}/api/v1/packages/npm/"));
    assert_eq!(d["metadata"]["main"], "index.js");
    let cargo_id = sqlx::query_scalar!(
        "SELECT id FROM packages WHERE project_id=$1 AND package_type='cargo'",
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let r = ui(
        &pool,
        "GET",
        &format!("{base}/{cargo_id}"),
        Some(&f.reporter),
        Value::Null,
    )
    .await;
    assert_eq!(
        r.json()["registry_url"],
        format!("sparse+{ORIGIN}/api/v1/packages/cargo/{}/index/", f.group)
    );
    assert_eq!(r.json()["metadata"]["info"]["license"], "MIT");
    let other_project = ui(
        &pool,
        "GET",
        &format!("/api/v1/projects/{}/packages/{npm_id}", f.other),
        Some(&f.outsider),
        Value::Null,
    )
    .await;
    assert_eq!(other_project.code(), 404);

    // Download through the UI.
    let file_id = d["files"][0]["id"].as_i64().unwrap();
    let r = ui(
        &pool,
        "GET",
        &format!("{base}/{npm_id}/package_files/{file_id}/download"),
        Some(&f.reporter),
        Value::Null,
    )
    .await;
    assert_eq!(r.code(), 200);
    assert!(
        r.header("content-disposition")
            .unwrap()
            .starts_with("attachment;")
    );
    assert_eq!(
        ui(
            &pool,
            "GET",
            &format!("{base}/{npm_id}/package_files/{file_id}/download"),
            Some(&f.guest),
            Value::Null
        )
        .await
        .code(),
        404
    );

    // Deletes: Maintainer+.
    let gen_ids: Vec<i64> = sqlx::query_scalar!(
        "SELECT id FROM packages WHERE project_id=$1 AND package_type='generic' ORDER BY id",
        f.project
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for (who, status) in [(&f.outsider, 404), (&f.reporter, 403), (&f.developer, 403)] {
        assert_eq!(
            ui(
                &pool,
                "DELETE",
                &format!("{base}/{}", gen_ids[0]),
                Some(who),
                Value::Null
            )
            .await
            .code(),
            status
        );
    }
    assert_eq!(
        ui(
            &pool,
            "DELETE",
            &format!("{base}/{}", gen_ids[0]),
            Some(&f.maintainer),
            Value::Null
        )
        .await
        .code(),
        204
    );
    assert_eq!(
        ui(
            &pool,
            "DELETE",
            &format!("{base}/{}", gen_ids[0]),
            Some(&f.maintainer),
            Value::Null
        )
        .await
        .code(),
        404
    );

    // The shared object survives the first delete (still referenced), not the second.
    let key = super::file_key(
        bigit_registry::packages::PackageType::Generic,
        f.project,
        &sha256_hex(&shared),
    )
    .unwrap();
    let disk = super::disk().await.unwrap();
    sqlx::query!("UPDATE package_file_orphans SET queued_at=now()-interval '2 hours'")
        .execute(&pool)
        .await
        .unwrap();
    super::tasks::orphans(&pool, super::tasks::GRACE_S, 100)
        .await
        .unwrap();
    assert!(disk.path(&key).exists());
    let file2 = sqlx::query_scalar!(
        "SELECT id FROM package_files WHERE package_id=$1",
        gen_ids[1]
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (who, status) in [(&f.developer, 403), (&f.maintainer, 204)] {
        let r = ui(
            &pool,
            "DELETE",
            &format!("{base}/{}/package_files/{file2}", gen_ids[1]),
            Some(who),
            Value::Null,
        )
        .await;
        assert_eq!(r.code(), status);
    }
    // Within the grace period nothing is removed.
    assert_eq!(
        super::tasks::orphans(&pool, super::tasks::GRACE_S, 100)
            .await
            .unwrap(),
        0
    );
    assert!(disk.path(&key).exists());
    sqlx::query!("UPDATE package_file_orphans SET queued_at=now()-interval '2 hours'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        super::tasks::orphans(&pool, super::tasks::GRACE_S, 100)
            .await
            .unwrap(),
        1
    );
    assert!(!disk.path(&key).exists());
    let left = sqlx::query_scalar!("SELECT count(*) FROM package_file_orphans")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, Some(0));
    let audited = sqlx::query_scalar!(
        "SELECT count(*) FROM audit_events WHERE action IN ('package.delete','package.file_delete') AND entity_id=$1",
        f.project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited, Some(2));

    // Usage follows the files.
    let r = ui(
        &pool,
        "GET",
        &format!("{base}/settings"),
        Some(&f.reporter),
        Value::Null,
    )
    .await;
    assert_eq!(r.json()["files_count"], 2);
    assert_eq!(r.json()["quota_bytes"], s.quota);

    // Settings: Maintainer+ turns packages off; the pages then 404.
    let off = json!({"packages_enabled": false});
    assert_eq!(
        ui(
            &pool,
            "PUT",
            &format!("{base}/settings"),
            Some(&f.developer),
            off.clone()
        )
        .await
        .code(),
        403
    );
    let r = ui(
        &pool,
        "PUT",
        &format!("{base}/settings"),
        Some(&f.maintainer),
        off,
    )
    .await;
    assert_eq!(r.code(), 200);
    assert_eq!(r.json()["packages_enabled"], false);
    assert_eq!(
        ui(&pool, "GET", &base, Some(&f.reporter), Value::Null)
            .await
            .code(),
        404
    );
    assert_eq!(
        ui(
            &pool,
            "GET",
            &format!("{base}/settings"),
            Some(&f.reporter),
            Value::Null
        )
        .await
        .code(),
        200
    );
    let r = ui(
        &pool,
        "PUT",
        &format!("{base}/settings"),
        Some(&f.maintainer),
        json!({"packages_enabled": true, "x": 1}),
    )
    .await;
    assert_eq!(r.code(), 422);
}

/// npm instance registry: an anonymous publish is challenged and creates nothing (no
/// packages project, no package), for a new name and for an existing one.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn npm_instance_publish_requires_authentication(pool: PgPool) {
    let f = fixture(&pool).await;
    let s = settings();
    let name = format!("@{}/anon", f.group);
    let ipath = format!("/api/v1/packages/npm/{}", name.replacen('/', "%2f", 1));
    let body = npm_body(&name, "1.0.0", &npm_tarball(&name, "1.0.0", "a"), None);
    let r = call(&pool, &s, "PUT", &ipath, &[], body.clone()).await;
    assert_eq!(r.code(), 401);
    let created = sqlx::query_scalar!(
        r#"SELECT (SELECT count(*) FROM packages) + (SELECT count(*) FROM projects WHERE path='packages') AS "n!""#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(created, 0);
    // An existing name: still challenged, and the package is unchanged.
    let maint = pat(&pool, f.maintainer.user_id, &["write_package"]).await;
    assert_eq!(
        call(&pool, &s, "PUT", &ipath, &bearer(&maint), body)
            .await
            .code(),
        200
    );
    let next = npm_body(&name, "1.1.0", &npm_tarball(&name, "1.1.0", "b"), None);
    let r = call(&pool, &s, "PUT", &ipath, &[], next).await;
    assert_eq!(r.code(), 401);
    let versions = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM packages WHERE name=$1"#,
        name
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(versions, 1);
}

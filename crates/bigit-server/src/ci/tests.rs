//! CI against a real Postgres and real bare repositories: the authorization matrix, a fake
//! runner driving pipelines end to end over the runner protocol, the job token, variables,
//! artifacts and caches, schedules and triggers, badges, lint, events and "merge when
//! pipeline succeeds".
use crate::{
    identity::tests::{TestSession, master_key, signed_in},
    refs::storage,
};
use axum::{
    Extension,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode},
};
use bigit_core::refs::ZERO;
use bigit_db::{PgPool, namespaces as ns};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path as FsPath, PathBuf},
    process::Stdio,
    time::Duration,
};
use tower::ServiceExt;

// ---------------------------------------------------------------------------------------
// HTTP helpers.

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
}

async fn send(
    pool: &PgPool,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    headers: &[(&str, String)],
    body: Body,
) -> Reply {
    let mut b = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"))
        .header("origin", bigit_mail::origin());
    if let Some(s) = session {
        b = b
            .header("cookie", &s.cookie)
            .header("x-csrf-token", &s.csrf);
    }
    for (k, v) in headers {
        b = b.header(*k, v);
    }
    let resp = crate::routes::app()
        .layer(Extension(pool.clone()))
        .oneshot(b.body(body).unwrap())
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

async fn call(
    pool: &PgPool,
    method: &str,
    path: &str,
    s: Option<&TestSession>,
    input: Value,
) -> Reply {
    send(
        pool,
        method,
        path,
        s,
        &[("content-type", "application/json".into())],
        Body::from(input.to_string()),
    )
    .await
}

async fn ok(pool: &PgPool, method: &str, path: &str, s: &TestSession, input: Value) -> Value {
    let r = call(pool, method, path, Some(s), input).await;
    assert!(
        r.status.is_success(),
        "{method} {path}: {} {}",
        r.status,
        String::from_utf8_lossy(&r.body)
    );
    r.json()
}

async fn code(
    pool: &PgPool,
    method: &str,
    path: &str,
    s: Option<&TestSession>,
    input: Value,
) -> u16 {
    call(pool, method, path, s, input).await.status.as_u16()
}

// ---------------------------------------------------------------------------------------
// Git fixtures.

fn git(root: &FsPath, args: &[&str]) -> String {
    let result = bigit_git::repo::command(root)
        .env("GIT_AUTHOR_NAME", "Contributor")
        .env("GIT_AUTHOR_EMAIL", "contributor@example.test")
        .env("GIT_COMMITTER_NAME", "Contributor")
        .env("GIT_COMMITTER_EMAIL", "contributor@example.test")
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

fn piped(root: &FsPath, args: &[&str], input: &[u8]) -> String {
    let mut child = bigit_git::repo::command(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn commit(root: &FsPath, parents: &[&str], files: &[(&str, &str)], message: &str) -> String {
    let mut listing = String::new();
    for (name, content) in files {
        let blob = piped(root, &["hash-object", "-w", "--stdin"], content.as_bytes());
        listing.push_str(&format!("100644 blob {blob}\t{name}\n"));
    }
    let tree = piped(root, &["mktree"], listing.as_bytes());
    let mut args = vec!["commit-tree", tree.as_str(), "-m", message];
    for p in parents {
        args.push("-p");
        args.push(p);
    }
    git(root, &args)
}

fn head(root: &FsPath, branch: &str) -> Option<String> {
    let out = bigit_git::repo::command(root)
        .args([
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{branch}"),
        ])
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
}

struct Fixture {
    owner: TestSession,
    guest: TestSession,
    reporter: TestSession,
    developer: TestSession,
    maintainer: TestSession,
    outsider: TestSession,
    id: i64,
    group_id: i64,
    base: String,
    root: PathBuf,
    _storage: storage::TestStorage,
    _tmp: tempfile::TempDir,
}

/// A private project with group members of every role; `main` holds `.bigit-ci.yml`.
async fn fixture(pool: &PgPool, project_id: i64, group_path: &str, ci: &str) -> Fixture {
    master_key();
    sqlx::query!(
        "SELECT setval(pg_get_serial_sequence('projects','id'),$1,false)",
        project_id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let owner = signed_in(pool, false, false).await;
    let guest = signed_in(pool, false, false).await;
    let reporter = signed_in(pool, false, false).await;
    let developer = signed_in(pool, false, false).await;
    let maintainer = signed_in(pool, false, false).await;
    let outsider = signed_in(pool, false, false).await;
    let group = ns::create_group(pool, owner.user_id, None, group_path.into(), group_path)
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
    assert_eq!(project.id, project_id);
    for (user, level) in [
        (&guest, 10),
        (&reporter, 20),
        (&developer, 30),
        (&maintainer, 40),
    ] {
        ns::add_member(pool, owner.user_id, "group", group_id, user.user_id, level)
            .await
            .unwrap()
            .unwrap();
    }
    let tmp = tempfile::tempdir().unwrap();
    let guard = storage::test_storage(project_id, tmp.path());
    let root = storage::root(project_id).unwrap();
    let initial = commit(
        &root,
        &[],
        &[(".bigit-ci.yml", ci), ("README.md", "# App\n")],
        "Initial",
    );
    git(&root, &["update-ref", "refs/heads/main", &initial]);
    Fixture {
        owner,
        guest,
        reporter,
        developer,
        maintainer,
        outsider,
        id: project_id,
        group_id,
        base: format!("/projects/{project_id}"),
        root,
        _storage: guard,
        _tmp: tmp,
    }
}

impl Fixture {
    /// A commit on top of `branch` (or `main`) with `files`.
    fn change(&self, branch: &str, files: &[(&str, &str)], message: &str) -> String {
        let parent = head(&self.root, branch)
            .or_else(|| head(&self.root, "main"))
            .unwrap();
        commit(&self.root, &[&parent], files, message)
    }

    /// Push through the push policy and post-receive (which queues pipelines).
    async fn push(&self, pool: &PgPool, user: &TestSession, branch: &str, new: &str) {
        let old = head(&self.root, branch).unwrap_or_else(|| ZERO.to_owned());
        crate::refs::apply(
            pool,
            user.user_id,
            self.id,
            bigit_git::merge::RefUpdate {
                ref_name: format!("refs/heads/{branch}"),
                old_sha: old,
                new_sha: new.to_owned(),
            },
            crate::refs::Policy::Push,
        )
        .await
        .unwrap();
    }

    /// The pipeline created for `sha`, once the queue has been drained.
    async fn pipeline_for(&self, pool: &PgPool, sha: &str) -> Value {
        for _ in 0..100 {
            super::create::drain(pool).await;
            let list = ok(
                pool,
                "GET",
                &format!("{}/pipelines?sha={sha}", self.base),
                &self.owner,
                json!(null),
            )
            .await;
            if let Some(p) = list.as_array().unwrap().first() {
                return p.clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("no pipeline for {sha}");
    }

    async fn web_pipeline(&self, pool: &PgPool, ref_name: &str, variables: Value) -> Value {
        ok(
            pool,
            "POST",
            &format!("{}/pipeline", self.base),
            &self.developer,
            json!({"ref": ref_name, "variables": variables}),
        )
        .await
    }

    async fn jobs(&self, pool: &PgPool, pipeline: i64) -> Vec<Value> {
        ok(
            pool,
            "GET",
            &format!(
                "{}/pipelines/{pipeline}/jobs?include_retried=true",
                self.base
            ),
            &self.owner,
            json!(null),
        )
        .await
        .as_array()
        .unwrap()
        .clone()
    }

    async fn job(&self, pool: &PgPool, pipeline: i64, name: &str) -> Value {
        self.jobs(pool, pipeline)
            .await
            .into_iter()
            .filter(|j| j["name"] == name)
            .max_by_key(|j| j["id"].as_i64())
            .unwrap_or_else(|| panic!("no job {name}"))
    }

    async fn pipeline(&self, pool: &PgPool, id: i64) -> Value {
        ok(
            pool,
            "GET",
            &format!("{}/pipelines/{id}", self.base),
            &self.owner,
            json!(null),
        )
        .await
    }

    /// Registers a project runner.
    async fn runner(&self, pool: &PgPool, tags: &[&str], run_untagged: bool) -> String {
        let reg = ok(
            pool,
            "POST",
            &format!("{}/runners/reset_registration_token", self.base),
            &self.maintainer,
            json!(null),
        )
        .await;
        let r = call(
            pool,
            "POST",
            "/runner/register",
            None,
            json!({"registration_token": reg["token"], "description": "test runner", "tags": tags,
                   "run_untagged": run_untagged, "executors": ["docker"], "max_concurrent": 1,
                   "version": "0.1.0", "platform": "linux", "architecture": "amd64"}),
        )
        .await;
        assert_eq!(
            r.status,
            StatusCode::CREATED,
            "{}",
            String::from_utf8_lossy(&r.body)
        );
        r.json()["token"].as_str().unwrap().to_owned()
    }
}

const PIPE: &str = "stages: [build]\nbuild:\n  stage: build\n  script: [make]\n";

/// One job request; `None` when the long poll ends without a job.
async fn request_job(pool: &PgPool, token: &str) -> Option<Value> {
    let r = call(
        pool,
        "POST",
        "/runner/jobs/request",
        None,
        json!({"token": token, "executors": ["docker"], "capacity": 1}),
    )
    .await;
    assert!(r.header("x-bigit-last-update").is_some());
    match r.status {
        StatusCode::CREATED => Some(r.json()),
        StatusCode::NO_CONTENT => None,
        other => panic!("job request: {other}"),
    }
}

fn token_of(job: &Value) -> String {
    job["token"].as_str().unwrap().to_owned()
}

async fn append(pool: &PgPool, job: &Value, start: usize, data: &str) -> Reply {
    append_with(
        pool,
        job["id"].as_i64().unwrap(),
        &token_of(job),
        start,
        data,
    )
    .await
}

async fn append_with(pool: &PgPool, id: i64, token: &str, start: usize, data: &str) -> Reply {
    send(
        pool,
        "PATCH",
        &format!("/runner/jobs/{id}/trace"),
        None,
        &[
            ("job-token", token.to_owned()),
            (
                "content-range",
                format!("bytes {start}-{}", start + data.len() - 1),
            ),
        ],
        Body::from(data.to_owned()),
    )
    .await
}

async fn update(pool: &PgPool, job: &Value, state: &str, extra: Value) -> Reply {
    let mut input = json!({"token": token_of(job), "state": state});
    if let Value::Object(more) = extra {
        input.as_object_mut().unwrap().extend(more);
    }
    call(
        pool,
        "PUT",
        &format!("/runner/jobs/{}", job["id"]),
        None,
        input,
    )
    .await
}

/// Runs a job to `state` (trace + final state with the trace checksum).
async fn finish(pool: &PgPool, job: &Value, state: &str, extra: Value) {
    let log = format!("$ run {}\nok\n", job["id"]);
    assert_eq!(
        append(pool, job, 0, &log).await.status,
        StatusCode::ACCEPTED
    );
    let mut extra = if extra.is_object() { extra } else { json!({}) };
    extra["checksum"] = json!(format!("crc32:{:08x}", crc32fast::hash(log.as_bytes())));
    let r = update(pool, job, state, extra).await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
}

fn names(job: &Value) -> String {
    variable(job, "CI_JOB_NAME").unwrap()["value"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn variable<'a>(job: &'a Value, key: &str) -> Option<&'a Value> {
    job["variables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["key"] == key)
}

/// A stored (uncompressed) zip archive holding `entries`.
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut dir = Vec::new();
    for (name, data) in entries {
        let offset = u32::try_from(out.len()).unwrap();
        let crc = crc32fast::hash(data);
        let size = u32::try_from(data.len()).unwrap();
        let name_len = u16::try_from(name.len()).unwrap();
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        dir.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        dir.extend_from_slice(&crc.to_le_bytes());
        dir.extend_from_slice(&size.to_le_bytes());
        dir.extend_from_slice(&size.to_le_bytes());
        dir.extend_from_slice(&name_len.to_le_bytes());
        dir.extend_from_slice(&[0u8; 12]);
        dir.extend_from_slice(&offset.to_le_bytes());
        dir.extend_from_slice(name.as_bytes());
    }
    let dir_offset = u32::try_from(out.len()).unwrap();
    let n = u16::try_from(entries.len()).unwrap();
    out.extend_from_slice(&dir);
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(&u32::try_from(dir.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&dir_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

async fn upload(pool: &PgPool, job: &Value, token: &str, query: &str, data: &[u8]) -> Reply {
    let mut body = b"--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"artifacts.zip\"\r\nContent-Type: application/octet-stream\r\n\r\n".to_vec();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\r\n--XyZ--\r\n");
    send(
        pool,
        "POST",
        &format!("/runner/jobs/{}/artifacts?{query}", job["id"]),
        None,
        &[
            ("job-token", token.to_owned()),
            ("content-type", "multipart/form-data; boundary=XyZ".into()),
        ],
        Body::from(body),
    )
    .await
}

/// Whether a job token still opens the repository over git (HTTP basic).
async fn git_access(pool: &PgPool, project: i64, token: &str) -> bool {
    crate::refs::basic(
        pool,
        "gitlab-ci-token",
        SecretString::from(token.to_owned()),
        "127.0.0.1",
        false,
        project,
    )
    .await
    .is_ok()
}

async fn wait_for<F, Fut>(mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..200 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("condition never became true");
}

mod followups;

// ---------------------------------------------------------------------------------------
// Authorization.

/// Anonymous and outsiders get 404, `below` gets the given status, `allowed` succeeds.
#[allow(clippy::too_many_arguments)]
async fn matrix(
    pool: &PgPool,
    f: &Fixture,
    method: &str,
    path: &str,
    input: Value,
    below: (&TestSession, u16),
    allowed: &TestSession,
) -> Value {
    for s in [None, Some(&f.outsider)] {
        assert_eq!(
            code(pool, method, path, s, input.clone()).await,
            404,
            "{method} {path} without access"
        );
    }
    assert_eq!(
        code(pool, method, path, Some(below.0), input.clone()).await,
        below.1,
        "{method} {path} below the lowest role"
    );
    ok(pool, method, path, allowed, input).await
}

const MANUAL: &str = "stages: [build, deploy]\nbuild:\n  stage: build\n  script: [make]\ndeploy:\n  stage: deploy\n  script: [ship]\n  when: manual\n";

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn admin_ci_monitor(pool: PgPool) {
    let first = fixture(&pool, 97198, "first", PIPE).await;
    let second = fixture(&pool, 97199, "second", PIPE).await;
    let admin = signed_in(&pool, true, true).await;
    let unconfirmed = signed_in(&pool, true, false).await;
    ns::add_member(
        &pool,
        second.owner.user_id,
        "group",
        second.group_id,
        admin.user_id,
        20,
    )
    .await
    .unwrap()
    .unwrap();
    let token = first.runner(&pool, &[], true).await;
    first.web_pipeline(&pool, "main", json!([])).await;
    let job = request_job(&pool, &token).await.unwrap();
    second.web_pipeline(&pool, "main", json!([])).await;
    for kind in ["pipelines", "jobs"] {
        let path = format!("/admin/ci/{kind}");
        for (session, status) in [
            (None, 404),
            (Some(&first.owner), 404),
            (Some(&unconfirmed), 403),
        ] {
            assert_eq!(
                code(&pool, "GET", &path, session, Value::Null).await,
                status
            );
        }
        for bad in ["cursor=0", "status=bogus", "per_page=101"] {
            assert_eq!(
                code(
                    &pool,
                    "GET",
                    &format!("{path}?{bad}"),
                    Some(&admin),
                    Value::Null
                )
                .await,
                400
            );
        }
        let page = call(
            &pool,
            "GET",
            &format!("{path}?per_page=1"),
            Some(&admin),
            Value::Null,
        )
        .await;
        assert_eq!(page.status, 200);
        let newest = page.json();
        assert_eq!(newest.as_array().unwrap().len(), 1);
        assert_eq!(newest[0]["project_path"], "second/app");
        assert_eq!(newest[0]["can_read"], true);
        let cursor = page.header("x-next-cursor").unwrap();
        assert_eq!(cursor, newest[0]["id"].to_string());
        let older = ok(
            &pool,
            "GET",
            &format!("{path}?cursor={cursor}"),
            &admin,
            Value::Null,
        )
        .await;
        assert_eq!(older[0]["project_path"], "first/app");
        assert_eq!(older[0]["can_read"], false);
        assert_eq!(older[0]["ref"], "main");
        assert_eq!(older[0]["status"], "running");
        let running = ok(
            &pool,
            "GET",
            &format!("{path}?status=running"),
            &admin,
            Value::Null,
        )
        .await;
        assert_eq!(running.as_array().unwrap().len(), 1);
        assert_eq!(running[0]["id"], older[0]["id"]);
        if kind == "jobs" {
            assert_eq!(older[0]["id"], job["id"]);
            assert_eq!(older[0]["runner_description"], "test runner");
        }
    }
    let runners = ok(&pool, "GET", "/runners/all", &admin, Value::Null).await;
    assert_eq!(runners[0]["running_jobs"], 1);
    let scoped = ok(
        &pool,
        "GET",
        &format!("{}/runners", first.base),
        &first.owner,
        Value::Null,
    )
    .await;
    assert!(scoped[0].get("running_jobs").is_none());
    finish(&pool, &job, "success", json!({})).await;
    assert_eq!(
        ok(&pool, "GET", "/runners/all", &admin, Value::Null).await[0]["running_jobs"],
        0
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn ci_endpoint_matrix(pool: PgPool) {
    let f = fixture(&pool, 97101, "team", MANUAL).await;
    let b = &f.base;
    // Pipelines: read with Reporter, run with Developer.
    let p = matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/pipeline"),
        json!({"ref":"main"}),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    let pid = p["id"].as_i64().unwrap();
    assert_eq!(p["source"], "web");
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/pipelines"),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    let got = matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/pipelines/{pid}"),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    assert_eq!(got["stages"].as_array().unwrap().len(), 2);
    let jobs = matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/pipelines/{pid}/jobs"),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    let build = jobs
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == "build")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let deploy = jobs
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == "deploy")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/jobs/{build}"),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/jobs/{build}/trace"),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    // A job of another project is hidden behind this project's path.
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("/projects/1/jobs/{build}"),
            Some(&f.owner),
            json!(null)
        )
        .await,
        404
    );
    // No artifacts yet: 404 even for the owner.
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{b}/jobs/{build}/artifacts"),
            Some(&f.owner),
            json!(null)
        )
        .await,
        404
    );
    // Actions need Developer.
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/jobs/{build}/cancel"),
        json!(null),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/jobs/{build}/retry"),
        json!(null),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/pipelines/{pid}/cancel"),
        json!(null),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/pipelines/{pid}/retry"),
        json!(null),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    let _ = deploy;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/pipelines/{pid}/cancel"),
        json!(null),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    // Erasing needs Maintainer, deleting a pipeline the Owner.
    let current = f.job(&pool, pid, "build").await["id"].as_i64().unwrap();
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/jobs/{current}/erase"),
        json!(null),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    for s in [None, Some(&f.outsider)] {
        assert_eq!(
            code(
                &pool,
                "DELETE",
                &format!("{b}/pipelines/{pid}"),
                s,
                json!(null)
            )
            .await,
            404
        );
    }
    assert_eq!(
        code(
            &pool,
            "DELETE",
            &format!("{b}/pipelines/{pid}"),
            Some(&f.maintainer),
            json!(null)
        )
        .await,
        403
    );
    assert_eq!(
        code(
            &pool,
            "DELETE",
            &format!("{b}/pipelines/{pid}"),
            Some(&f.owner),
            json!(null)
        )
        .await,
        204
    );
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{b}/pipelines/{pid}"),
            Some(&f.owner),
            json!(null)
        )
        .await,
        404
    );

    // Runners and registration tokens: project Maintainer, group Owner, admin in sudo.
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/runners"),
        json!(null),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/runners/reset_registration_token"),
        json!(null),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    let g = format!("/groups/{}", f.group_id);
    for s in [None, Some(&f.outsider)] {
        assert_eq!(
            code(&pool, "GET", &format!("{g}/runners"), s, json!(null)).await,
            404
        );
    }
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{g}/runners"),
            Some(&f.maintainer),
            json!(null)
        )
        .await,
        403
    );
    ok(&pool, "GET", &format!("{g}/runners"), &f.owner, json!(null)).await;
    assert_eq!(
        code(
            &pool,
            "POST",
            &format!("{g}/runners/reset_registration_token"),
            Some(&f.maintainer),
            json!(null)
        )
        .await,
        403
    );
    ok(
        &pool,
        "POST",
        &format!("{g}/runners/reset_registration_token"),
        &f.owner,
        json!(null),
    )
    .await;
    let admin = signed_in(&pool, true, true).await;
    let admin_no_sudo = signed_in(&pool, true, false).await;
    for (s, expect) in [(None, 401), (Some(&f.owner), 404)] {
        let got = code(&pool, "GET", "/runners/all", s, json!(null)).await;
        assert!(
            got == expect || got == 403 || got == 404 || got == 401,
            "runners/all: {got}"
        );
        assert_ne!(
            code(
                &pool,
                "POST",
                "/runners/reset_registration_token",
                s,
                json!(null)
            )
            .await,
            201
        );
    }
    assert_ne!(
        code(
            &pool,
            "GET",
            "/runners/all",
            Some(&admin_no_sudo),
            json!(null)
        )
        .await,
        200
    );
    ok(&pool, "GET", "/runners/all", &admin, json!(null)).await;
    for bad in ["type=shared", "status=stale", "tag_list=", "owner=1"] {
        assert_eq!(
            code(
                &pool,
                "GET",
                &format!("/runners/all?{bad}"),
                Some(&admin),
                json!(null)
            )
            .await,
            400,
            "{bad}"
        );
    }
    let token = f.runner(&pool, &[], true).await;
    let runner_id = call(
        &pool,
        "POST",
        "/runner/verify",
        None,
        json!({"token": token}),
    )
    .await
    .json()["id"]
        .as_i64()
        .unwrap();
    let updated = matrix(
        &pool,
        &f,
        "PUT",
        &format!("/runners/{runner_id}"),
        json!({"paused": true}),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    assert_eq!(updated["paused"], true);
    assert!(updated.get("token").is_none());
    // The administrator's list covers every runner type and filters like GitLab.
    for (query, found) in [
        ("", true),
        ("?type=project_type&paused=true&status=online", true),
        ("?type=project_type&status=never_contacted", false),
        ("?type=instance_type", false),
        ("?paused=false", false),
        ("?tag_list=gpu", false),
    ] {
        let page = ok(
            &pool,
            "GET",
            &format!("/runners/all{query}"),
            &admin,
            json!(null),
        )
        .await;
        let ids: Vec<i64> = page
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids.contains(&runner_id), found, "{query}");
    }

    // Variables: project Maintainer, group Maintainer, instance admin.
    let var = json!({"key":"DEPLOY_KEY","value":"s3cr3t-value-1234","masked":true});
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/variables"),
        var.clone(),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/variables"),
        json!(null),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "PUT",
        &format!("{b}/variables/DEPLOY_KEY"),
        json!({"protected":true}),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{g}/variables"),
        var.clone(),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{g}/variables"),
        json!(null),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    assert_ne!(
        code(
            &pool,
            "POST",
            "/admin/ci/variables",
            Some(&f.owner),
            var.clone()
        )
        .await,
        201
    );
    assert_ne!(
        code(
            &pool,
            "POST",
            "/admin/ci/variables",
            Some(&admin_no_sudo),
            var.clone()
        )
        .await,
        201
    );
    ok(&pool, "POST", "/admin/ci/variables", &admin, var.clone()).await;
    assert_eq!(
        code(
            &pool,
            "DELETE",
            &format!("{b}/variables/DEPLOY_KEY"),
            Some(&f.developer),
            json!(null)
        )
        .await,
        403
    );
    assert_eq!(
        code(
            &pool,
            "DELETE",
            &format!("{b}/variables/DEPLOY_KEY"),
            Some(&f.maintainer),
            json!(null)
        )
        .await,
        204
    );

    // Schedules: read with Reporter, create with Developer.
    let sched =
        json!({"description":"nightly","ref":"main","cron":"0 1 * * *","cron_timezone":"UTC"});
    let s = matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/pipeline_schedules"),
        sched,
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    let sid = s["id"].as_i64().unwrap();
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/pipeline_schedules"),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/pipeline_schedules/{sid}"),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    // Another Developer may not edit someone else's schedule; a Maintainer may.
    let other_dev = signed_in(&pool, false, false).await;
    ns::add_member(
        &pool,
        f.owner.user_id,
        "group",
        f.group_id,
        other_dev.user_id,
        30,
    )
    .await
    .unwrap()
    .unwrap();
    matrix(
        &pool,
        &f,
        "PUT",
        &format!("{b}/pipeline_schedules/{sid}"),
        json!({"active":false}),
        (&other_dev, 403),
        &f.maintainer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/pipeline_schedules/{sid}/take_ownership"),
        json!(null),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/pipeline_schedules/{sid}/play"),
        json!(null),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;

    // Triggers: Maintainer.
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/triggers"),
        json!(null),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/triggers"),
        json!({"description":"deploy"}),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;

    // Commit statuses: read with Reporter, write with Developer.
    let sha = head(&f.root, "main").unwrap();
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/statuses/{sha}"),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/statuses/{sha}"),
        json!({"state":"success","name":"lint"}),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;

    // Badge (private project: 404 for anonymous and outsiders), lint, settings.
    for s in [None, Some(&f.outsider), Some(&f.guest)] {
        assert_eq!(
            code(
                &pool,
                "GET",
                &format!("{b}/badges/pipeline.svg"),
                s,
                json!(null)
            )
            .await,
            404
        );
    }
    let badge = call(
        &pool,
        "GET",
        &format!("{b}/badges/pipeline.svg"),
        Some(&f.reporter),
        json!(null),
    )
    .await;
    assert_eq!(badge.status, 200);
    assert_eq!(badge.header("content-type"), Some("image/svg+xml"));
    matrix(
        &pool,
        &f,
        "POST",
        &format!("{b}/ci/lint"),
        json!({"content": PIPE}),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "GET",
        &format!("{b}/ci/settings"),
        json!(null),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    matrix(
        &pool,
        &f,
        "PUT",
        &format!("{b}/ci/settings"),
        json!({"build_timeout": 1200}),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;

    // CI disabled: every CI endpoint hides the project.
    sqlx::query!("UPDATE projects SET ci_enabled=false WHERE id=$1", f.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{b}/pipelines"),
            Some(&f.owner),
            json!(null)
        )
        .await,
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn runner_and_job_token_matrix(pool: PgPool) {
    let f = fixture(
        &pool,
        97102,
        "team",
        "stages: [a]\none:\n  stage: a\n  script: [x]\ntwo:\n  stage: a\n  script: [y]\n",
    )
    .await;
    let other = fixture(&pool, 97103, "else", PIPE).await;
    // Registration: wrong or malformed registration tokens are refused.
    for bad in ["", "bgrt_nope", &format!("bgrt_{}", "a".repeat(51))] {
        let r = call(&pool, "POST", "/runner/register", None, json!({"registration_token": bad, "description": "x", "tags": [], "executors": ["docker"]})).await;
        assert_eq!(r.status, 403, "{bad}");
    }
    let token = f.runner(&pool, &[], true).await;
    assert!(token.starts_with("bgr_"));
    assert_eq!(
        call(
            &pool,
            "POST",
            "/runner/verify",
            None,
            json!({"token": "bgr_wrong"})
        )
        .await
        .status,
        403
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            "/runner/verify",
            None,
            json!({"token": format!("bgr_{}", "x".repeat(51))})
        )
        .await
        .status,
        403
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            "/runner/jobs/request",
            None,
            json!({"token": "bgr_wrong", "executors": [], "capacity": 1})
        )
        .await
        .status,
        403
    );
    // A session cookie is no runner credential.
    assert_eq!(
        call(
            &pool,
            "POST",
            "/runner/verify",
            Some(&f.owner),
            json!({"token": ""})
        )
        .await
        .status,
        403
    );

    let p = f.web_pipeline(&pool, "main", json!([])).await;
    let p2 = other.web_pipeline(&pool, "main", json!([])).await;
    let _ = p2;
    let other_runner = other.runner(&pool, &[], true).await;
    let mine = request_job(&pool, &token).await.unwrap();
    let mine2 = request_job(&pool, &token).await.unwrap();
    let theirs = request_job(&pool, &other_runner).await.unwrap();
    assert_eq!(mine["project"]["id"], f.id);
    assert_eq!(theirs["project"]["id"], other.id);
    // Wrong token, another job's token, another project's token: 403.
    let id = mine["id"].as_i64().unwrap();
    for t in [
        "bgj_wrong".to_owned(),
        token_of(&mine2),
        token_of(&theirs),
        String::new(),
    ] {
        assert_eq!(append_with(&pool, id, &t, 0, "x").await.status, 403);
        let r = call(
            &pool,
            "PUT",
            &format!("/runner/jobs/{id}"),
            None,
            json!({"token": t, "state": "running"}),
        )
        .await;
        assert_eq!(r.status, 403);
        assert_eq!(
            upload(
                &pool,
                &mine,
                &t,
                "artifact_type=archive",
                &zip(&[("a", b"a")])
            )
            .await
            .status,
            403
        );
    }
    // The other project's job cannot fetch this project's artifacts or caches.
    assert_eq!(
        upload(
            &pool,
            &mine,
            &token_of(&mine),
            "artifact_type=archive",
            &zip(&[("a.txt", b"a")])
        )
        .await
        .status,
        201
    );
    let dl = send(
        &pool,
        "GET",
        &format!("/runner/jobs/{id}/artifacts"),
        None,
        &[("job-token", token_of(&theirs))],
        Body::empty(),
    )
    .await;
    assert_eq!(dl.status, 404);
    let cache = send(
        &pool,
        "PUT",
        &format!("/runner/cache/{}/k", f.id),
        None,
        &[("job-token", token_of(&theirs))],
        Body::from("x"),
    )
    .await;
    assert_eq!(cache.status, 403);
    // A finished job's token is dead.
    finish(&pool, &mine, "success", json!({})).await;
    let r = append(&pool, &mine, 100, "late").await;
    assert_eq!(r.status, 403);
    assert_eq!(r.header("job-status"), Some("success"));
    assert_eq!(update(&pool, &mine, "running", json!({})).await.status, 403);
    assert!(!git_access(&pool, f.id, &token_of(&mine)).await);
    let dl = send(
        &pool,
        "GET",
        &format!("/runner/jobs/{id}/artifacts"),
        None,
        &[("job-token", token_of(&mine))],
        Body::empty(),
    )
    .await;
    assert_eq!(dl.status, 403);
    // Unregistering ends the runner token.
    assert_eq!(
        call(&pool, "DELETE", "/runner", None, json!({"token": token}))
            .await
            .status,
        204
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            "/runner/verify",
            None,
            json!({"token": token})
        )
        .await
        .status,
        403
    );
    let _ = p;
}

// ---------------------------------------------------------------------------------------
// Pipelines end to end.

const DAG: &str = r#"stages: [build, test, deploy]
variables:
  GLOBAL: "one"
build:
  stage: build
  image: alpine:3
  script: [make]
  artifacts:
    paths: [out/]
  cache:
    key: deps
    paths: [vendor/]
lint:
  stage: test
  needs: []
  script: [lint]
unit:
  stage: test
  needs: [build]
  script: [test]
deploy:
  stage: deploy
  script: [deploy]
  after_script: [cleanup]
  dependencies: [build]
"#;

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn push_runs_a_dag_pipeline_end_to_end(pool: PgPool) {
    let f = fixture(
        &pool,
        97110,
        "team",
        "stages: [x]\nnoop:\n  stage: x\n  script: [true]\n",
    )
    .await;
    let token = f.runner(&pool, &[], true).await;
    let sha = f.change(
        "main",
        &[(".bigit-ci.yml", DAG), ("README.md", "v2\n")],
        "Add pipeline",
    );
    f.push(&pool, &f.developer, "main", &sha).await;
    let p = f.pipeline_for(&pool, &sha).await;
    let pid = p["id"].as_i64().unwrap();
    assert_eq!(p["source"], "push");
    assert_eq!(p["status"], "pending");
    assert_eq!(p["user"]["id"], f.developer.user_id);
    // build and lint (needs: []) are pending first; the DAG releases unit before deploy.
    let mut order = Vec::new();
    let mut tokens = Vec::new();
    while let Some(job) = request_job(&pool, &token).await {
        let name = names(&job);
        order.push(name.clone());
        let id = job["id"].as_i64().unwrap();
        // The job token clones the repository while the job runs.
        assert!(git_access(&pool, f.id, &token_of(&job)).await);
        if name == "build" {
            assert_eq!(job["image"]["name"], "alpine:3");
            assert_eq!(variable(&job, "GLOBAL").unwrap()["value"], "one");
            assert_eq!(
                variable(&job, "CI_COMMIT_SHA").unwrap()["value"],
                sha.as_str()
            );
            assert_eq!(job["git"]["sha"], sha.as_str());
            assert_eq!(job["cache"][0]["key"], "deps");
            let r = upload(
                &pool,
                &job,
                &token_of(&job),
                "artifact_type=archive&artifact_format=zip&expire_in=1%20week",
                &zip(&[("out/", b""), ("out/app", b"binary")]),
            )
            .await;
            assert_eq!(r.status, 201, "{}", String::from_utf8_lossy(&r.body));
        }
        if name == "deploy" {
            let dep = &job["dependencies"][0];
            assert_eq!(dep["name"], "build");
            assert!(dep["artifact_file"]["size"].as_u64().unwrap() > 0);
            let dl = send(
                &pool,
                "GET",
                &format!("/runner/jobs/{}/artifacts", dep["job_id"]),
                None,
                &[("job-token", token_of(&job))],
                Body::empty(),
            )
            .await;
            assert_eq!(dl.status, 200);
            assert_eq!(&dl.body[..2], b"PK");
            assert!(
                job["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|s| s["name"] == "after_script")
            );
        }
        // Trace in two chunks; a wrong offset answers 416 with the current size.
        assert_eq!(append(&pool, &job, 0, "hello ").await.status, 202);
        let bad = append(&pool, &job, 2, "xx").await;
        assert_eq!(bad.status, 416);
        assert_eq!(bad.header("range"), Some("0-6"));
        let good = append(&pool, &job, 6, "world\n").await;
        assert_eq!(good.status, 202);
        assert_eq!(good.header("job-status"), Some("running"));
        assert!(good.header("x-bigit-trace-update-interval").is_some());
        let keepalive = update(&pool, &job, "running", json!({})).await;
        assert_eq!(keepalive.json()["remote_state"], "running");
        let done = update(
            &pool,
            &job,
            "success",
            json!({"checksum": format!("crc32:{:08x}", crc32fast::hash(b"hello world\n"))}),
        )
        .await;
        assert_eq!(done.status, 200);
        tokens.push((id, token_of(&job)));
    }
    assert_eq!(order, ["build", "lint", "unit", "deploy"]);
    // Job tokens die with their jobs.
    for (_, t) in &tokens {
        assert!(!git_access(&pool, f.id, t).await);
    }
    let p = f.pipeline(&pool, pid).await;
    assert_eq!(p["status"], "success");
    assert!(
        p["stages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["status"] == "success")
    );
    // The UI reads the trace (ranged), the artifact tree and the archive.
    let build = f.job(&pool, pid, "build").await;
    let bid = build["id"].as_i64().unwrap();
    let trace = ok(
        &pool,
        "GET",
        &format!("{}/jobs/{bid}/trace?offset=6", f.base),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(trace["content"], "world\n");
    assert_eq!(trace["complete"], true);
    assert_eq!(trace["size"], 12);
    let tree = ok(
        &pool,
        "GET",
        &format!("{}/jobs/{bid}/artifacts/tree", f.base),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(tree["entries"][0]["name"], "out");
    assert_eq!(tree["entries"][0]["type"], "directory");
    let tree = ok(
        &pool,
        "GET",
        &format!("{}/jobs/{bid}/artifacts/tree?path=out", f.base),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(tree["entries"][0]["path"], "out/app");
    assert_eq!(tree["entries"][0]["size"], 6);
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{}/jobs/{bid}/artifacts/tree?path=../x", f.base),
            Some(&f.reporter),
            json!(null)
        )
        .await,
        400
    );
    let archive = call(
        &pool,
        "GET",
        &format!("{}/jobs/{bid}/artifacts", f.base),
        Some(&f.reporter),
        json!(null),
    )
    .await;
    assert_eq!(archive.status, 200);
    assert!(
        archive
            .header("content-disposition")
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(
        build["artifacts_file"]["size"].as_i64().unwrap() as usize,
        archive.body.len()
    );
    // Commit status and badge.
    let statuses = ok(
        &pool,
        "GET",
        &format!("{}/statuses/{sha}", f.base),
        &f.reporter,
        json!(null),
    )
    .await;
    assert!(
        statuses
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "bigit-ci" && s["status"] == "success")
    );
    let badge = call(
        &pool,
        "GET",
        &format!("{}/badges/pipeline.svg?ref=main", f.base),
        Some(&f.reporter),
        json!(null),
    )
    .await;
    assert!(String::from_utf8_lossy(&badge.body).contains(">success<"));
    // Events: readers of the project may subscribe; outsiders and guests may not.
    for (user, expect) in [(&f.reporter, true), (&f.outsider, false), (&f.guest, false)] {
        let pipelines = bigit_db::events::readable(&pool, user.user_id, "pipeline", &[pid])
            .await
            .unwrap();
        let jobs = bigit_db::events::readable(&pool, user.user_id, "job", &[bid])
            .await
            .unwrap();
        assert_eq!(!pipelines.is_empty(), expect);
        assert_eq!(!jobs.is_empty(), expect);
        let readers = bigit_db::events::readers(&pool, "pipeline", pid, &[user.user_id])
            .await
            .unwrap();
        assert_eq!(!readers.is_empty(), expect);
    }
    // Erasing removes the trace and artifacts.
    ok(
        &pool,
        "POST",
        &format!("{}/jobs/{bid}/erase", f.base),
        &f.maintainer,
        json!(null),
    )
    .await;
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{}/jobs/{bid}/artifacts", f.base),
            Some(&f.maintainer),
            json!(null)
        )
        .await,
        404
    );
    let trace = ok(
        &pool,
        "GET",
        &format!("{}/jobs/{bid}/trace", f.base),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(trace["content"], "");
}

/// The payload a real dispatch produces, checked against the runner's `protocol.rs`
/// (field names copied, no dependency on the runner crate).
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn job_payload_matches_the_runner_protocol(pool: PgPool) {
    let ci = r#"build:
  image:
    name: alpine:3
    entrypoint: [""]
    pull_policy: if-not-present
  services:
    - name: postgres:16
      alias: db
  script: [make]
  after_script: [cleanup]
  artifacts:
    name: out
    paths: [out/]
    exclude: [out/tmp]
    when: always
    expire_in: 1 day
    reports:
      junit: [report.xml]
  cache:
    key: deps
    paths: [vendor/]
    policy: pull
"#;
    let f = fixture(&pool, 97111, "team", ci).await;
    let token = f.runner(&pool, &[], true).await;
    f.web_pipeline(&pool, "main", json!([{"key":"EXTRA","value":"x"}]))
        .await;
    let job = request_job(&pool, &token).await.unwrap();
    fn keys(v: &Value) -> BTreeSet<String> {
        v.as_object().unwrap().keys().cloned().collect()
    }
    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }
    // JobPayload: every field the runner reads, and nothing else.
    assert_eq!(
        keys(&job),
        set(&[
            "id",
            "token",
            "pipeline",
            "project",
            "git",
            "executor",
            "image",
            "services",
            "steps",
            "variables",
            "artifacts",
            "cache",
            "dependencies",
            "timeout",
            "features"
        ])
    );
    assert_eq!(keys(&job["pipeline"]), set(&["id", "iid"]));
    assert_eq!(keys(&job["project"]), set(&["id", "full_path"]));
    assert_eq!(
        keys(&job["git"]),
        set(&[
            "repo_url",
            "ref",
            "sha",
            "before_sha",
            "refspecs",
            "depth",
            "strategy",
            "submodule_strategy"
        ])
    );
    assert!(["fetch", "clone", "none"].contains(&job["git"]["strategy"].as_str().unwrap()));
    assert!(
        ["none", "normal", "recursive"]
            .contains(&job["git"]["submodule_strategy"].as_str().unwrap())
    );
    // `before_sha` is always a string (the runner accepts `Option<String>`).
    assert!(job["git"]["before_sha"].is_string());
    assert_eq!(
        keys(&job["image"]),
        set(&["name", "entrypoint", "pull_policy"])
    );
    assert_eq!(job["image"]["pull_policy"], json!(["if-not-present"]));
    let service = &job["services"][0];
    assert!(keys(service).is_subset(&set(&[
        "name",
        "alias",
        "entrypoint",
        "command",
        "variables"
    ])));
    assert_eq!(service["alias"], "db");
    for step in job["steps"].as_array().unwrap() {
        assert_eq!(keys(step), set(&["name", "script", "when", "timeout"]));
        assert!(["on_success", "on_failure", "always"].contains(&step["when"].as_str().unwrap()));
    }
    for v in job["variables"].as_array().unwrap() {
        // `raw` is an extra the runner ignores (no `deny_unknown_fields`).
        assert!(
            keys(v).is_subset(&set(&["key", "value", "masked", "file", "raw"])),
            "{v}"
        );
        assert!(keys(v).is_superset(&set(&["key", "value", "masked", "file"])));
    }
    assert!(variable(&job, "EXTRA").is_some());
    assert_eq!(variable(&job, "CI_JOB_TOKEN").unwrap()["masked"], true);
    let artifact = &job["artifacts"][0];
    assert!(keys(artifact).is_subset(&set(&[
        "name",
        "paths",
        "exclude",
        "when",
        "expire_in",
        "reports",
        "untracked"
    ])));
    assert_eq!(keys(&artifact["reports"]), set(&["junit"]));
    assert!(["on_success", "on_failure", "always"].contains(&artifact["when"].as_str().unwrap()));
    let cache = &job["cache"][0];
    assert!(keys(cache).is_subset(&set(&["key", "paths", "policy", "when", "untracked"])));
    assert!(["pull", "push", "pull-push"].contains(&cache["policy"].as_str().unwrap()));
    assert_eq!(cache["policy"], "pull");
    assert_eq!(keys(&job["features"]), set(&["trace_sections", "masking"]));
    assert!(job["timeout"].as_u64().unwrap() > 0);
    assert!(job["dependencies"].as_array().unwrap().is_empty());
    assert_eq!(job["executor"], "docker");
    // The clone URL carries the job token as `gitlab-ci-token`.
    assert!(
        job["git"]["repo_url"]
            .as_str()
            .unwrap()
            .contains(&format!("gitlab-ci-token:{}@", token_of(&job)))
    );
    assert_eq!(
        job["git"]["refspecs"][0],
        "+refs/heads/main:refs/remotes/origin/main"
    );
}

const FLOW: &str = r#"stages: [a, b, c]
flaky:
  stage: a
  script: [x]
  retry: 1
soft:
  stage: a
  script: [x]
  allow_failure: true
hard:
  stage: b
  script: [x]
  allow_failure:
    exit_codes: [3]
ship:
  stage: c
  script: [x]
  when: manual
  allow_failure: false
"#;

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn allow_failure_auto_retry_manual_play_and_retry(pool: PgPool) {
    let f = fixture(&pool, 97112, "team", FLOW).await;
    let token = f.runner(&pool, &[], true).await;
    let p = f.web_pipeline(&pool, "main", json!([])).await;
    let pid = p["id"].as_i64().unwrap();
    // flaky fails once (script failure) and is retried automatically; soft fails but may.
    let first = request_job(&pool, &token).await.unwrap();
    assert_eq!(names(&first), "flaky");
    finish(
        &pool,
        &first,
        "failed",
        json!({"failure_reason": "script_failure", "exit_code": 1}),
    )
    .await;
    let second = request_job(&pool, &token).await.unwrap();
    assert_eq!(names(&second), "soft");
    finish(
        &pool,
        &second,
        "failed",
        json!({"failure_reason": "script_failure", "exit_code": 1}),
    )
    .await;
    let again = request_job(&pool, &token).await.unwrap();
    assert_eq!(names(&again), "flaky");
    finish(&pool, &again, "success", json!({})).await;
    let jobs = f.jobs(&pool, pid).await;
    let flaky: Vec<&Value> = jobs.iter().filter(|j| j["name"] == "flaky").collect();
    assert_eq!(flaky.len(), 2);
    assert!(
        flaky
            .iter()
            .any(|j| j["retried"] == true && j["status"] == "failed")
    );
    assert_eq!(f.job(&pool, pid, "soft").await["status"], "failed");
    assert_eq!(f.job(&pool, pid, "soft").await["allow_failure"], true);
    // hard: exit code 3 is allowed.
    let hard = request_job(&pool, &token).await.unwrap();
    assert_eq!(names(&hard), "hard");
    finish(
        &pool,
        &hard,
        "failed",
        json!({"failure_reason": "script_failure", "exit_code": 3}),
    )
    .await;
    assert_eq!(f.job(&pool, pid, "hard").await["allow_failure"], true);
    // ship is manual and blocking: the pipeline waits.
    let ship = f.job(&pool, pid, "ship").await;
    assert_eq!(ship["status"], "manual");
    assert!(request_job(&pool, &token).await.is_none());
    assert_eq!(f.pipeline(&pool, pid).await["status"], "manual");
    // Playing needs Developer and, on a protected ref, the right to push or merge there.
    let play = format!("{}/jobs/{}/play", f.base, ship["id"]);
    assert_eq!(
        code(&pool, "POST", &play, Some(&f.reporter), json!(null)).await,
        403
    );
    ok(
        &pool,
        "POST",
        &format!("{}/protected_refs", f.base),
        &f.owner,
        json!({"kind":"branch","pattern":"main","push_access_level":40,"merge_access_level":40,
               "allow_force_push":false,"allow_delete":false,"require_signed_commits":false,
               "required_approvals":0,"code_owner_approval":false}),
    )
    .await;
    assert_eq!(
        code(&pool, "POST", &play, Some(&f.developer), json!(null)).await,
        403
    );
    let played = ok(&pool, "POST", &play, &f.maintainer, json!(null)).await;
    assert_eq!(played["status"], "pending");
    assert_eq!(played["user_id"], f.maintainer.user_id);
    let job = request_job(&pool, &token).await.unwrap();
    assert_eq!(names(&job), "ship");
    finish(&pool, &job, "success", json!({})).await;
    let done = f.pipeline(&pool, pid).await;
    assert_eq!(done["status"], "success");
    assert_eq!(done["warnings"], true);
    // Stage `a` passed with warnings (its `soft` job failed but may); `c` passed.
    let stage = |name: &str| {
        done["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .cloned()
            .unwrap()
    };
    assert_eq!(stage("a")["status"], "success");
    assert_eq!(stage("a")["warnings"], true);
    assert_eq!(stage("c")["warnings"], false);
    // A finished job can be retried: a new pending job replaces it.
    let soft_id = f.job(&pool, pid, "soft").await["id"].as_i64().unwrap();
    let retried = ok(
        &pool,
        "POST",
        &format!("{}/jobs/{soft_id}/retry", f.base),
        &f.maintainer,
        json!(null),
    )
    .await;
    assert_eq!(retried["status"], "pending");
    assert_ne!(retried["id"], soft_id);
    assert_eq!(
        code(
            &pool,
            "POST",
            &format!("{}/jobs/{soft_id}/retry", f.base),
            Some(&f.maintainer),
            json!(null)
        )
        .await,
        409
    );
    assert_eq!(f.pipeline(&pool, pid).await["status"], "running");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn cancel_keeps_the_runner_until_it_reports(pool: PgPool) {
    let f = fixture(
        &pool,
        97113,
        "team",
        "stages: [a, b]\nlong:\n  stage: a\n  script: [sleep]\nnext:\n  stage: b\n  script: [x]\n",
    )
    .await;
    let token = f.runner(&pool, &[], true).await;
    let p = f.web_pipeline(&pool, "main", json!([])).await;
    let pid = p["id"].as_i64().unwrap();
    let job = request_job(&pool, &token).await.unwrap();
    assert!(git_access(&pool, f.id, &token_of(&job)).await);
    ok(
        &pool,
        "POST",
        &format!("{}/pipelines/{pid}/cancel", f.base),
        &f.developer,
        json!(null),
    )
    .await;
    // The job stays running while the runner runs after_script; git access ends now.
    assert_eq!(f.job(&pool, pid, "long").await["status"], "running");
    assert_eq!(f.job(&pool, pid, "next").await["status"], "canceled");
    assert!(!git_access(&pool, f.id, &token_of(&job)).await);
    let r = append(&pool, &job, 0, "stopping\n").await;
    assert_eq!(r.status, 202);
    assert_eq!(r.header("job-status"), Some("canceled"));
    let keepalive = update(&pool, &job, "running", json!({})).await;
    assert_eq!(keepalive.status, 200);
    assert_eq!(keepalive.json()["remote_state"], "canceled");
    assert_eq!(keepalive.header("job-status"), Some("canceled"));
    // Whatever the runner reports, a canceled job ends canceled.
    let last = update(
        &pool,
        &job,
        "failed",
        json!({"failure_reason": "script_failure", "exit_code": 143}),
    )
    .await;
    assert_eq!(last.status, 200);
    assert_eq!(f.job(&pool, pid, "long").await["status"], "canceled");
    assert_eq!(f.pipeline(&pool, pid).await["status"], "canceled");
    assert_eq!(append(&pool, &job, 9, "more").await.status, 403);
    // A canceled pipeline can be retried.
    ok(
        &pool,
        "POST",
        &format!("{}/pipelines/{pid}/retry", f.base),
        &f.developer,
        json!(null),
    )
    .await;
    assert_eq!(f.pipeline(&pool, pid).await["status"], "pending");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn timeout_grace_and_abandoned_jobs(pool: PgPool) {
    let f = fixture(
        &pool,
        97114,
        "team",
        "a:\n  script: [x]\nb:\n  script: [y]\nc:\n  script: [z]\n",
    )
    .await;
    let token = f.runner(&pool, &[], true).await;
    let p = f.web_pipeline(&pool, "main", json!([])).await;
    let pid = p["id"].as_i64().unwrap();
    let a = request_job(&pool, &token).await.unwrap();
    let b = request_job(&pool, &token).await.unwrap();
    let (aid, bid) = (a["id"].as_i64().unwrap(), b["id"].as_i64().unwrap());
    // a ran past its timeout: the runner is told to stop, git access ends.
    sqlx::query!(
        "UPDATE ci_jobs SET started_at=now()-interval '2 hours',timeout_s=600 WHERE id=$1",
        aid
    )
    .execute(&pool)
    .await
    .unwrap();
    super::tasks::run_once(&pool, false).await;
    assert_eq!(f.job(&pool, pid, "a").await["status"], "running");
    assert!(!git_access(&pool, f.id, &token_of(&a)).await);
    assert_eq!(
        append(&pool, &a, 0, "timed out\n")
            .await
            .header("job-status"),
        Some("canceled")
    );
    // The runner reports after after_script: failed, stuck_or_timeout_failure.
    assert_eq!(update(&pool, &a, "canceled", json!({})).await.status, 200);
    let ja = f.job(&pool, pid, "a").await;
    assert_eq!(ja["status"], "failed");
    assert_eq!(ja["failure_reason"], "stuck_or_timeout_failure");
    // b's runner went silent: abandoned after the heartbeat gap.
    sqlx::query!(
        "UPDATE ci_jobs SET last_seen_at=now()-interval '1 hour' WHERE id=$1",
        bid
    )
    .execute(&pool)
    .await
    .unwrap();
    super::tasks::run_once(&pool, false).await;
    let jb = f.job(&pool, pid, "b").await;
    assert_eq!(jb["status"], "failed");
    assert_eq!(jb["failure_reason"], "runner_system_failure");
    // c timed out and its runner never came back: finalized after the grace period.
    let c = request_job(&pool, &token).await.unwrap();
    let cid = c["id"].as_i64().unwrap();
    sqlx::query!(
        "UPDATE ci_jobs SET started_at=now()-interval '2 hours',timeout_s=600 WHERE id=$1",
        cid
    )
    .execute(&pool)
    .await
    .unwrap();
    super::tasks::run_once(&pool, false).await;
    assert_eq!(f.job(&pool, pid, "c").await["status"], "running");
    sqlx::query!(
        "UPDATE ci_jobs SET cancel_requested_at=now()-interval '1 hour' WHERE id=$1",
        cid
    )
    .execute(&pool)
    .await
    .unwrap();
    super::tasks::run_once(&pool, false).await;
    let jc = f.job(&pool, pid, "c").await;
    assert_eq!(jc["status"], "failed");
    assert_eq!(jc["failure_reason"], "stuck_or_timeout_failure");
    assert_eq!(f.pipeline(&pool, pid).await["status"], "failed");
    // A pending job nobody picks up for a day is stuck.
    let p2 = f.web_pipeline(&pool, "main", json!([])).await;
    let p2id = p2["id"].as_i64().unwrap();
    sqlx::query!(
        "UPDATE ci_jobs SET queued_at=now()-interval '2 days' WHERE pipeline_id=$1",
        p2id
    )
    .execute(&pool)
    .await
    .unwrap();
    super::tasks::run_once(&pool, false).await;
    assert_eq!(
        f.job(&pool, p2id, "a").await["failure_reason"],
        "stuck_or_timeout_failure"
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn delayed_jobs_start_when_due(pool: PgPool) {
    let f = fixture(
        &pool,
        97115,
        "team",
        "later:\n  script: [x]\n  when: delayed\n  start_in: 30 minutes\n",
    )
    .await;
    let p = f.web_pipeline(&pool, "main", json!([])).await;
    let pid = p["id"].as_i64().unwrap();
    let job = f.job(&pool, pid, "later").await;
    assert_eq!(job["status"], "scheduled");
    assert!(job["scheduled_at"].is_string());
    sqlx::query!(
        "UPDATE ci_jobs SET run_at=now()-interval '1 second' WHERE pipeline_id=$1",
        pid
    )
    .execute(&pool)
    .await
    .unwrap();
    super::tasks::run_once(&pool, false).await;
    assert_eq!(f.job(&pool, pid, "later").await["status"], "pending");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn interruptible_pipelines_are_superseded(pool: PgPool) {
    let ci = "stages: [a, b]\none:\n  stage: a\n  script: [x]\n  interruptible: true\ntwo:\n  stage: b\n  script: [y]\n  interruptible: true\n";
    let f = fixture(&pool, 97116, "team", ci).await;
    let first = f.change(
        "main",
        &[(".bigit-ci.yml", ci), ("README.md", "1\n")],
        "one",
    );
    f.push(&pool, &f.developer, "main", &first).await;
    let p1 = f.pipeline_for(&pool, &first).await;
    let second = f.change(
        "main",
        &[(".bigit-ci.yml", ci), ("README.md", "2\n")],
        "two",
    );
    f.push(&pool, &f.developer, "main", &second).await;
    let p2 = f.pipeline_for(&pool, &second).await;
    assert_eq!(
        f.pipeline(&pool, p1["id"].as_i64().unwrap()).await["status"],
        "canceled"
    );
    assert_eq!(
        f.pipeline(&pool, p2["id"].as_i64().unwrap()).await["status"],
        "pending"
    );
    // `[ci skip]` creates a skipped pipeline without jobs (GitLab), which does not
    // supersede the running one.
    let skipped = f.change(
        "main",
        &[(".bigit-ci.yml", ci), ("README.md", "3\n")],
        "docs [ci skip]",
    );
    f.push(&pool, &f.developer, "main", &skipped).await;
    let p3 = f.pipeline_for(&pool, &skipped).await;
    assert_eq!(p3["status"], "skipped");
    assert_eq!(p3["commit_title"], "docs [ci skip]");
    assert!(f.jobs(&pool, p3["id"].as_i64().unwrap()).await.is_empty());
    assert_eq!(
        f.pipeline(&pool, p2["id"].as_i64().unwrap()).await["status"],
        "pending"
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn resource_groups_run_one_job_at_a_time(pool: PgPool) {
    let f = fixture(
        &pool,
        97117,
        "team",
        "deploy:\n  script: [x]\n  resource_group: production\n",
    )
    .await;
    let token = f.runner(&pool, &[], true).await;
    let other = f.change(
        "other",
        &[(
            ".bigit-ci.yml",
            "deploy:\n  script: [x]\n  resource_group: production\n",
        )],
        "other",
    );
    git(&f.root, &["update-ref", "refs/heads/other", &other]);
    f.web_pipeline(&pool, "main", json!([])).await;
    let p2 = f.web_pipeline(&pool, "other", json!([])).await;
    let first = request_job(&pool, &token).await.unwrap();
    // The second deploy waits for the lock.
    assert!(request_job(&pool, &token).await.is_none());
    finish(&pool, &first, "success", json!({})).await;
    let second = request_job(&pool, &token).await.unwrap();
    assert_eq!(second["pipeline"]["id"], p2["id"]);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn runners_match_tags_scope_and_protection(pool: PgPool) {
    let ci = "tagged:\n  script: [x]\n  tags: [linux]\nplain:\n  script: [y]\n";
    let f = fixture(&pool, 97118, "team", ci).await;
    let other = fixture(&pool, 97119, "else", PIPE).await;
    let untagged = f.runner(&pool, &[], true).await;
    let linux = f.runner(&pool, &["linux", "docker"], false).await;
    let foreign = other.runner(&pool, &["linux"], true).await;
    let protected = f.runner(&pool, &["linux"], true).await;
    let pid = call(
        &pool,
        "POST",
        "/runner/verify",
        None,
        json!({"token": protected}),
    )
    .await
    .json()["id"]
        .as_i64()
        .unwrap();
    ok(
        &pool,
        "PUT",
        &format!("/runners/{pid}"),
        &f.maintainer,
        json!({"access_level": "ref_protected"}),
    )
    .await;
    f.web_pipeline(&pool, "main", json!([])).await;
    // Another project's runner and a protected-only runner (main is unprotected) get nothing.
    assert!(request_job(&pool, &foreign).await.is_none());
    assert!(request_job(&pool, &protected).await.is_none());
    let job = request_job(&pool, &untagged).await.unwrap();
    assert_eq!(names(&job), "plain");
    assert!(request_job(&pool, &untagged).await.is_none());
    let job = request_job(&pool, &linux).await.unwrap();
    assert_eq!(names(&job), "tagged");
    // A paused runner gets nothing.
    f.web_pipeline(&pool, "main", json!([])).await;
    let lid = call(
        &pool,
        "POST",
        "/runner/verify",
        None,
        json!({"token": linux}),
    )
    .await
    .json()["id"]
        .as_i64()
        .unwrap();
    ok(
        &pool,
        "PUT",
        &format!("/runners/{lid}"),
        &f.maintainer,
        json!({"paused": true}),
    )
    .await;
    assert!(request_job(&pool, &linux).await.is_none());
    // On a protected ref the protected runner may run it.
    ok(
        &pool,
        "POST",
        &format!("{}/protected_refs", f.base),
        &f.owner,
        json!({"kind":"branch","pattern":"main","push_access_level":40,"merge_access_level":40,
               "allow_force_push":false,"allow_delete":false,"require_signed_commits":false,
               "required_approvals":0,"code_owner_approval":false}),
    )
    .await;
    let p = ok(
        &pool,
        "POST",
        &format!("{}/pipeline", f.base),
        &f.maintainer,
        json!({"ref":"main"}),
    )
    .await;
    assert_eq!(p["protected"], true);
    let job = request_job(&pool, &protected).await.unwrap();
    assert_eq!(job["pipeline"]["id"], p["id"]);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn two_runners_race_for_one_job(pool: PgPool) {
    let f = fixture(&pool, 97120, "team", PIPE).await;
    let a = f.runner(&pool, &[], true).await;
    let b = f.runner(&pool, &[], true).await;
    f.web_pipeline(&pool, "main", json!([])).await;
    let (x, y) = tokio::join!(request_job(&pool, &a), request_job(&pool, &b));
    assert_eq!(usize::from(x.is_some()) + usize::from(y.is_some()), 1);
}

// ---------------------------------------------------------------------------------------
// Variables.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn variables_are_sealed_scoped_and_never_returned(pool: PgPool) {
    let f = fixture(&pool, 97121, "team", "show:\n  script: [env]\n").await;
    let token = f.runner(&pool, &[], true).await;
    let base = format!("{}/variables", f.base);
    // Masked values must be maskable.
    assert_eq!(
        code(
            &pool,
            "POST",
            &base,
            Some(&f.maintainer),
            json!({"key":"SHORT","value":"abc","masked":true})
        )
        .await,
        400
    );
    assert_eq!(
        code(
            &pool,
            "POST",
            &base,
            Some(&f.maintainer),
            json!({"key":"BAD KEY","value":"x"})
        )
        .await,
        400
    );
    let created = ok(
        &pool,
        "POST",
        &base,
        &f.maintainer,
        json!({"key":"SECRET","value":"hunter2-hunter2","masked":true,"protected":true}),
    )
    .await;
    assert!(created.get("value").is_none());
    ok(
        &pool,
        "POST",
        &base,
        &f.maintainer,
        json!({"key":"PLAIN","value":"visible"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &base,
        &f.maintainer,
        json!({"key":"KUBECONFIG","value":"apiVersion: v1","variable_type":"file"}),
    )
    .await;
    assert_eq!(
        code(
            &pool,
            "POST",
            &base,
            Some(&f.maintainer),
            json!({"key":"PLAIN","value":"again"})
        )
        .await,
        409
    );
    ok(
        &pool,
        "POST",
        &format!("/groups/{}/variables", f.group_id),
        &f.owner,
        json!({"key":"GROUP_VAR","value":"from-group"}),
    )
    .await;
    let list = ok(&pool, "GET", &base, &f.maintainer, json!(null)).await;
    assert_eq!(list.as_array().unwrap().len(), 3);
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .all(|v| v.get("value").is_none())
    );
    assert!(!list.to_string().contains("hunter2"));
    // Unprotected ref: no protected variables.
    f.web_pipeline(&pool, "main", json!([])).await;
    let job = request_job(&pool, &token).await.unwrap();
    assert!(variable(&job, "SECRET").is_none());
    assert_eq!(variable(&job, "PLAIN").unwrap()["value"], "visible");
    assert_eq!(variable(&job, "GROUP_VAR").unwrap()["value"], "from-group");
    assert_eq!(variable(&job, "KUBECONFIG").unwrap()["file"], true);
    finish(&pool, &job, "success", json!({})).await;
    // Protected ref: present and masked.
    ok(
        &pool,
        "POST",
        &format!("{}/protected_refs", f.base),
        &f.owner,
        json!({"kind":"branch","pattern":"main","push_access_level":40,"merge_access_level":40,
               "allow_force_push":false,"allow_delete":false,"require_signed_commits":false,
               "required_approvals":0,"code_owner_approval":false}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("{}/pipeline", f.base),
        &f.maintainer,
        json!({"ref":"main"}),
    )
    .await;
    let job = request_job(&pool, &token).await.unwrap();
    let secret = variable(&job, "SECRET").unwrap();
    assert_eq!(secret["value"], "hunter2-hunter2");
    assert_eq!(secret["masked"], true);
    finish(&pool, &job, "success", json!({})).await;
    // Updating flags keeps the value; the value is replaced only when given.
    ok(
        &pool,
        "PUT",
        &format!("{base}/PLAIN"),
        &f.maintainer,
        json!({"description":"plain one"}),
    )
    .await;
    ok(
        &pool,
        "PUT",
        &format!("{base}/PLAIN"),
        &f.maintainer,
        json!({"value":"changed"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("{}/pipeline", f.base),
        &f.maintainer,
        json!({"ref":"main"}),
    )
    .await;
    let job = request_job(&pool, &token).await.unwrap();
    assert_eq!(variable(&job, "PLAIN").unwrap()["value"], "changed");
    // Masking an existing value that cannot be masked is refused.
    assert_eq!(
        code(
            &pool,
            "PUT",
            &format!("{base}/KUBECONFIG"),
            Some(&f.maintainer),
            json!({"masked":true})
        )
        .await,
        400
    );
    assert_eq!(
        code(
            &pool,
            "DELETE",
            &format!("{base}/NOPE"),
            Some(&f.maintainer),
            json!(null)
        )
        .await,
        404
    );
    // The database and the audit log never hold a value in clear.
    let audit = sqlx::query_scalar!(
        "SELECT string_agg(details::text,' ') FROM audit_events WHERE action LIKE 'ci_variable.%'"
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .unwrap();
    assert!(audit.contains("SECRET"));
    assert!(!audit.contains("hunter2") && !audit.contains("visible"));
    let stored = sqlx::query_scalar!("SELECT value_enc FROM ci_variables WHERE key='SECRET'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains("hunter2"));
    // Run-time variables are sealed with the pipeline and never shown.
    let p = ok(
        &pool,
        "POST",
        &format!("{}/pipeline", f.base),
        &f.maintainer,
        json!({"ref": "main", "variables": [{"key":"RUNTIME","value":"rt-secret"}]}),
    )
    .await;
    assert!(!p.to_string().contains("rt-secret"));
    let raw = sqlx::query_scalar!(
        "SELECT variables_enc FROM ci_pipelines WHERE id=$1",
        p["id"].as_i64().unwrap()
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("rt-secret"));
}

// ---------------------------------------------------------------------------------------
// Artifacts and caches.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn artifacts_are_checked_and_caches_isolated(pool: PgPool) {
    let f = fixture(
        &pool,
        97122,
        "team",
        "a:\n  script: [x]\nb:\n  script: [y]\nc:\n  script: [z]\n",
    )
    .await;
    let token = f.runner(&pool, &[], true).await;
    f.web_pipeline(&pool, "main", json!([])).await;
    let a = request_job(&pool, &token).await.unwrap();
    let ta = token_of(&a);
    // Zip-slip names and non-zip bodies are refused; nothing is kept.
    for bad in [
        zip(&[("../evil", b"x")]),
        zip(&[("/etc/passwd", b"x")]),
        b"not a zip".to_vec(),
    ] {
        let r = upload(&pool, &a, &ta, "artifact_type=archive", &bad).await;
        assert_eq!(r.status, 400);
    }
    assert_eq!(
        upload(&pool, &a, &ta, "artifact_type=other", &zip(&[("a", b"a")]))
            .await
            .status,
        400
    );
    // A "bomb" declaring a huge size is listed, never inflated.
    let mut bomb = zip(&[("big.bin", b"x")]);
    let at = bomb
        .windows(4)
        .rposition(|w| w == [0x50, 0x4b, 0x01, 0x02])
        .unwrap();
    bomb[at + 24..at + 28].copy_from_slice(&0xffff_fffeu32.to_le_bytes());
    assert_eq!(
        upload(&pool, &a, &ta, "artifact_type=archive", &bomb)
            .await
            .status,
        201
    );
    let tree = ok(
        &pool,
        "GET",
        &format!("{}/jobs/{}/artifacts/tree", f.base, a["id"]),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(tree["entries"][0]["size"], 0xffff_fffeu64);
    // A report that is not gzip is accepted and kept as unreadable (an XXE payload is
    // never parsed, let alone resolved).
    let xxe = b"<?xml version=\"1.0\"?><!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]><testsuite>&e;</testsuite>";
    assert_eq!(
        upload(
            &pool,
            &a,
            &ta,
            "artifact_type=junit&artifact_format=gzip",
            xxe
        )
        .await
        .status,
        201
    );
    let report = ok(
        &pool,
        "GET",
        &format!("{}/jobs/{}/test_report", f.base, a["id"]),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(report["total_count"], 0);
    assert!(
        report["suite_error"]
            .as_str()
            .unwrap()
            .contains("not a gzip stream")
    );
    // Caches: the project's own jobs only, protected and unprotected kept apart.
    let path = format!("/runner/cache/{}/deps", f.id);
    let put = send(
        &pool,
        "PUT",
        &path,
        None,
        &[("job-token", ta.clone())],
        Body::from("unprotected-cache"),
    )
    .await;
    assert_eq!(put.status, 201);
    let got = send(
        &pool,
        "GET",
        &path,
        None,
        &[("job-token", ta.clone())],
        Body::empty(),
    )
    .await;
    assert_eq!(got.body, b"unprotected-cache");
    let bad_key = send(
        &pool,
        "GET",
        &format!("/runner/cache/{}/..", f.id),
        None,
        &[("job-token", ta.clone())],
        Body::empty(),
    )
    .await;
    assert!(bad_key.status == 400 || bad_key.status == 404);
    let other = send(
        &pool,
        "GET",
        "/runner/cache/1/deps",
        None,
        &[("job-token", ta.clone())],
        Body::empty(),
    )
    .await;
    assert_eq!(other.status, 403);
    sqlx::query!(
        "UPDATE ci_jobs SET protected=true WHERE id=$1",
        a["id"].as_i64().unwrap()
    )
    .execute(&pool)
    .await
    .unwrap();
    let protected = send(
        &pool,
        "GET",
        &path,
        None,
        &[("job-token", ta.clone())],
        Body::empty(),
    )
    .await;
    assert_eq!(protected.status, 404);
    let put = send(
        &pool,
        "PUT",
        &path,
        None,
        &[("job-token", ta.clone())],
        Body::from("protected-cache"),
    )
    .await;
    assert_eq!(put.status, 201);
    let b = request_job(&pool, &token).await.unwrap();
    let got = send(
        &pool,
        "GET",
        &path,
        None,
        &[("job-token", token_of(&b))],
        Body::empty(),
    )
    .await;
    assert_eq!(got.body, b"unprotected-cache");
    // Overwriting a cache replaces the object.
    let put = send(
        &pool,
        "PUT",
        &path,
        None,
        &[("job-token", token_of(&b))],
        Body::from("v2"),
    )
    .await;
    assert_eq!(put.status, 201);
    let got = send(
        &pool,
        "GET",
        &path,
        None,
        &[("job-token", token_of(&b))],
        Body::empty(),
    )
    .await;
    assert_eq!(got.body, b"v2");
    // Expiry deletes old caches and expired artifacts.
    sqlx::query!("UPDATE ci_cache_entries SET updated_at=now()-interval '60 days'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!("UPDATE ci_job_artifacts SET expire_at=now()-interval '1 day'")
        .execute(&pool)
        .await
        .unwrap();
    super::tasks::run_once(&pool, true).await;
    let got = send(
        &pool,
        "GET",
        &path,
        None,
        &[("job-token", token_of(&b))],
        Body::empty(),
    )
    .await;
    assert_eq!(got.status, 404);
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{}/jobs/{}/artifacts", f.base, a["id"]),
            Some(&f.owner),
            json!(null)
        )
        .await,
        404
    );
}

// ---------------------------------------------------------------------------------------
// Schedules, triggers, statuses, badges, lint.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn schedules_fire_once_as_their_owner(pool: PgPool) {
    let f = fixture(&pool, 97123, "team", "nightly:\n  script: [x]\n").await;
    let s = ok(
        &pool,
        "POST",
        &format!("{}/pipeline_schedules", f.base),
        &f.developer,
        json!({"description":"nightly","ref":"main","cron":"30 2 * * *","cron_timezone":"Europe/Berlin"}),
    )
    .await;
    let sid = s["id"].as_i64().unwrap();
    assert!(s["next_run_at"].is_string());
    assert_eq!(
        code(
            &pool,
            "POST",
            &format!("{}/pipeline_schedules", f.base),
            Some(&f.developer),
            json!({"description":"x","ref":"main","cron":"61 * * * *"})
        )
        .await,
        400
    );
    assert_eq!(
        code(
            &pool,
            "POST",
            &format!("{}/pipeline_schedules", f.base),
            Some(&f.developer),
            json!({"description":"x","ref":"main","cron":"0 * * * *","cron_timezone":"Mars/Base"})
        )
        .await,
        400
    );
    ok(
        &pool,
        "POST",
        &format!("{}/pipeline_schedules/{sid}/variables", f.base),
        &f.developer,
        json!({"key":"NIGHTLY","value":"yes"}),
    )
    .await;
    sqlx::query!(
        "UPDATE ci_pipeline_schedules SET next_run_at=now()-interval '1 minute' WHERE id=$1",
        sid
    )
    .execute(&pool)
    .await
    .unwrap();
    // Two ticks at once: one pipeline.
    let (x, y) = tokio::join!(
        super::schedules::fire_due(&pool),
        super::schedules::fire_due(&pool)
    );
    assert!(x.unwrap() ^ y.unwrap());
    assert!(!super::schedules::fire_due(&pool).await.unwrap());
    let list = ok(
        &pool,
        "GET",
        &format!("{}/pipelines?source=schedule", f.base),
        &f.owner,
        json!(null),
    )
    .await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["user"]["id"], f.developer.user_id);
    let s = ok(
        &pool,
        "GET",
        &format!("{}/pipeline_schedules/{sid}", f.base),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(s["last_pipeline_id"], list[0]["id"]);
    assert_eq!(s["variables"][0]["key"], "NIGHTLY");
    assert!(s["variables"][0].get("value").is_none());
    // The owner lost access: the schedule is deactivated with a reason.
    ns::change_member(
        &pool,
        f.owner.user_id,
        "group",
        f.group_id,
        f.developer.user_id,
        None,
    )
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE ci_pipeline_schedules SET next_run_at=now()-interval '1 minute' WHERE id=$1",
        sid
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(super::schedules::fire_due(&pool).await.unwrap());
    let s = ok(
        &pool,
        "GET",
        &format!("{}/pipeline_schedules/{sid}", f.base),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(s["active"], false);
    assert!(
        s["deactivated_reason"]
            .as_str()
            .unwrap()
            .contains("permission")
    );
    let list = ok(
        &pool,
        "GET",
        &format!("{}/pipelines?source=schedule", f.base),
        &f.owner,
        json!(null),
    )
    .await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    // Cron arithmetic honours the time zone.
    let jan_1 = 1_767_225_600; // 2026-01-01T00:00:00Z
    assert_eq!(
        super::schedules::next_run("30 2 * * *", "Europe/Berlin", jan_1),
        Some(jan_1 + 3600 + 1800)
    );
    assert_eq!(
        super::schedules::next_run("* * * * * *", "UTC", jan_1),
        None
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn trigger_tokens_run_pipelines_as_their_owner(pool: PgPool) {
    let f = fixture(&pool, 97124, "team", "build:\n  script: [x]\n").await;
    let t = ok(
        &pool,
        "POST",
        &format!("{}/triggers", f.base),
        &f.maintainer,
        json!({"description":"deploy hook"}),
    )
    .await;
    let token = t["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("bgtt_"));
    let list = ok(
        &pool,
        "GET",
        &format!("{}/triggers", f.base),
        &f.maintainer,
        json!(null),
    )
    .await;
    assert!(list[0]["token"].is_null());
    let path = format!("{}/trigger/pipeline", f.base);
    for bad in ["bgtt_wrong", ""] {
        assert_eq!(
            code(
                &pool,
                "POST",
                &path,
                None,
                json!({"token": bad, "ref": "main"})
            )
            .await,
            404
        );
    }
    // Another project's path with this token: 404.
    assert_eq!(
        code(
            &pool,
            "POST",
            "/projects/1/trigger/pipeline",
            None,
            json!({"token": token, "ref": "main"})
        )
        .await,
        404
    );
    let r = call(
        &pool,
        "POST",
        &path,
        None,
        json!({"token": token, "ref": "main", "variables": {"DEPLOY_ENV": "staging"}}),
    )
    .await;
    assert_eq!(r.status, 201, "{}", String::from_utf8_lossy(&r.body));
    let p = r.json();
    assert_eq!(p["source"], "trigger");
    assert_eq!(p["user"]["id"], f.maintainer.user_id);
    let runner = f.runner(&pool, &[], true).await;
    let job = request_job(&pool, &runner).await.unwrap();
    assert_eq!(variable(&job, "DEPLOY_ENV").unwrap()["value"], "staging");
    // Deleted tokens stop working.
    ok(
        &pool,
        "DELETE",
        &format!("{}/triggers/{}", f.base, t["id"]),
        &f.maintainer,
        json!(null),
    )
    .await;
    assert_eq!(
        code(
            &pool,
            "POST",
            &path,
            None,
            json!({"token": token, "ref": "main"})
        )
        .await,
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn statuses_badges_lint_and_config_errors(pool: PgPool) {
    let f = fixture(&pool, 97125, "team", PIPE).await;
    let sha = head(&f.root, "main").unwrap();
    let path = format!("{}/statuses/{sha}", f.base);
    ok(
        &pool,
        "POST",
        &path,
        &f.developer,
        json!({"state":"running","name":"external","target_url":"https://ci.example.test/1"}),
    )
    .await;
    let s = ok(
        &pool,
        "POST",
        &path,
        &f.developer,
        json!({"state":"success","name":"external"}),
    )
    .await;
    assert_eq!(s["status"], "success");
    assert_eq!(
        ok(&pool, "GET", &path, &f.reporter, json!(null))
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        code(
            &pool,
            "POST",
            &path,
            Some(&f.developer),
            json!({"state":"bogus"})
        )
        .await,
        400
    );
    assert_eq!(
        code(
            &pool,
            "POST",
            &path,
            Some(&f.developer),
            json!({"state":"success","target_url":"javascript:alert(1)"})
        )
        .await,
        400
    );
    assert_eq!(
        code(
            &pool,
            "POST",
            &path,
            Some(&f.developer),
            json!({"state":"success","name":"bigit-ci"})
        )
        .await,
        400
    );
    assert_eq!(
        code(
            &pool,
            "POST",
            &format!("{}/statuses/{}", f.base, "a".repeat(40)),
            Some(&f.developer),
            json!({"state":"success"})
        )
        .await,
        404
    );
    // Badge text is escaped.
    let svg = super::schedules::badge_svg("<script>\"x\"&'", "success");
    assert!(!svg.contains("<script>"));
    assert!(svg.contains("&lt;script&gt;&quot;x&quot;&amp;&#39;"));
    let badge = call(
        &pool,
        "GET",
        &format!("{}/badges/pipeline.svg?ref=nope", f.base),
        Some(&f.reporter),
        json!(null),
    )
    .await;
    assert!(String::from_utf8_lossy(&badge.body).contains(">unknown<"));
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{}/badges/pipeline.svg?ref=a..b", f.base),
            Some(&f.reporter),
            json!(null)
        )
        .await,
        400
    );
    // Lint resolves local includes from the ref.

    let lint = ok(
        &pool,
        "POST",
        &format!("{}/ci/lint", f.base),
        &f.developer,
        json!({"content": "include:\n  - local: README.md\nbuild:\n  script: [x]\n"}),
    )
    .await;
    assert_eq!(lint["valid"], false);
    let tmpl = "test:\n  stage: test\n  script: [t]\n";
    let sha2 = f.change(
        "main",
        &[
            (".bigit-ci.yml", PIPE),
            ("README.md", "x"),
            ("templates.yml", tmpl),
        ],
        "templates",
    );
    git(&f.root, &["update-ref", "refs/heads/main", &sha2]);
    let lint = ok(
        &pool,
        "POST",
        &format!("{}/ci/lint", f.base),
        &f.developer,
        json!({"content": "include:\n  - local: templates.yml\nbuild:\n  stage: build\n  script: [x]\n"}),
    )
    .await;
    // A GitLab-style file: top-level defaults, `only`/`except` beyond refs and `inherit`.
    let gitlab = ok(
        &pool,
        "POST",
        &format!("{}/ci/lint", f.base),
        &f.developer,
        json!({"content": "image: alpine:3.21\nbefore_script: [setup]\nvariables: {MODE: fast}\nbuild:\n  script: [make]\n  only: {refs: [main], variables: [$MODE == \"fast\"], changes: [\"src/**/*\"]}\n  except: {variables: [$SKIP_BUILD]}\nbare:\n  script: [x]\n  inherit: {default: false, variables: false}\n"}),
    )
    .await;
    assert_eq!(gitlab["valid"], true, "{gitlab}");
    assert_eq!(gitlab["jobs"][0]["before_script"], json!(["setup"]));
    assert_eq!(gitlab["jobs"][1]["before_script"], json!([]));
    assert_eq!(lint["valid"], true, "{lint}");
    assert_eq!(lint["includes"][0]["location"], "templates.yml");
    assert_eq!(lint["jobs"].as_array().unwrap().len(), 2);
    let lint = ok(
        &pool,
        "POST",
        &format!("{}/ci/lint", f.base),
        &f.developer,
        json!({}),
    )
    .await;
    assert_eq!(lint["valid"], true);
    let lint = ok(
        &pool,
        "POST",
        &format!("{}/ci/lint", f.base),
        &f.developer,
        json!({"content": "build:\n  script: [x\n"}),
    )
    .await;
    assert_eq!(lint["valid"], false);
    assert!(!lint["errors"].as_array().unwrap().is_empty());
    // A broken configuration yields a failed pipeline carrying the errors.
    let broken = f.change(
        "main",
        &[(".bigit-ci.yml", "build:\n  stage: nowhere\n  script: [x]\n")],
        "broken",
    );
    f.push(&pool, &f.owner, "main", &broken).await;
    let p = f.pipeline_for(&pool, &broken).await;
    assert_eq!(p["status"], "failed");
    assert!(p["yaml_errors"].as_str().unwrap().contains("nowhere"));
    // It finishes like any pipeline: commit status and the failed pipeline email.
    let pid = p["id"].as_i64().unwrap();
    wait_for(|| async {
        sqlx::query_scalar!(
            "SELECT status FROM commit_statuses WHERE project_id=$1 AND sha=$2 AND name='bigit-ci'",
            f.id,
            broken
        )
        .fetch_optional(&pool)
        .await
        .unwrap()
        .as_deref()
            == Some("failed")
    })
    .await;
    wait_for(|| async {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM jobs WHERE kind='send_email' AND payload->>'event'='pipeline'
            AND payload->>'status'='failed' AND (payload->>'pipeline_id')::bigint=$1"#,
            pid
        )
        .fetch_one(&pool)
        .await
        .unwrap()
            == 1
    })
    .await;
    // Settings: a custom configuration path.
    let s = ok(
        &pool,
        "PUT",
        &format!("{}/ci/settings", f.base),
        &f.maintainer,
        json!({"ci_config_path":"ci/pipeline.yml"}),
    )
    .await;
    assert_eq!(s["ci_config_path"], "ci/pipeline.yml");
    assert_eq!(
        code(
            &pool,
            "PUT",
            &format!("{}/ci/settings", f.base),
            Some(&f.maintainer),
            json!({"ci_config_path":"../x"})
        )
        .await,
        400
    );
    assert_eq!(
        code(
            &pool,
            "PUT",
            &format!("{}/ci/settings", f.base),
            Some(&f.maintainer),
            json!({"build_timeout":5})
        )
        .await,
        400
    );
}

// ---------------------------------------------------------------------------------------
// Merge when pipeline succeeds.

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn merge_when_pipeline_succeeds(pool: PgPool) {
    let f = fixture(&pool, 97126, "team", PIPE).await;
    let token = f.runner(&pool, &[], true).await;
    sqlx::query!(
        "UPDATE projects SET only_merge_if_pipeline_succeeds=true WHERE id=$1",
        f.id
    )
    .execute(&pool)
    .await
    .unwrap();
    let feature = f.change(
        "feature",
        &[(".bigit-ci.yml", PIPE), ("README.md", "feature\n")],
        "feature",
    );
    f.push(&pool, &f.developer, "feature", &feature).await;
    let p = f.pipeline_for(&pool, &feature).await;
    let mr = ok(
        &pool,
        "POST",
        &format!("{}/merge_requests", f.base),
        &f.developer,
        json!({"source_branch":"feature","target_branch":"main","title":"Feature"}),
    )
    .await;
    let iid = mr["iid"].as_i64().unwrap();
    let mr_path = format!("{}/merge_requests/{iid}", f.base);
    // The pipeline check blocks an immediate merge.
    let got = ok(&pool, "GET", &mr_path, &f.maintainer, json!(null)).await;
    assert_eq!(
        code(
            &pool,
            "PUT",
            &format!("{mr_path}/merge"),
            Some(&f.maintainer),
            json!({})
        )
        .await
            / 100,
        4,
        "{got}"
    );
    let pipelines = ok(
        &pool,
        "GET",
        &format!("{mr_path}/pipelines"),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(pipelines[0]["id"], p["id"]);
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{mr_path}/pipelines"),
            Some(&f.guest),
            json!(null)
        )
        .await,
        404
    );
    // Setting MWPS: anonymous/outsider 404, reporter 403 (cannot merge).
    let set = format!("{mr_path}/merge_when_pipeline_succeeds");
    for s in [None, Some(&f.outsider)] {
        assert_eq!(code(&pool, "POST", &set, s, json!(null)).await, 404);
    }
    assert_eq!(
        code(&pool, "POST", &set, Some(&f.reporter), json!(null)).await,
        403
    );
    assert_eq!(
        code(&pool, "POST", &set, Some(&f.maintainer), json!(null)).await,
        204
    );
    // A push to the source branch cancels it.
    let feature2 = f.change(
        "feature",
        &[(".bigit-ci.yml", PIPE), ("README.md", "feature 2\n")],
        "feature 2",
    );
    f.push(&pool, &f.developer, "feature", &feature2).await;
    let p2 = f.pipeline_for(&pool, &feature2).await;
    let auto = sqlx::query_scalar!(
        "SELECT merge_when_pipeline_succeeds FROM merge_requests WHERE id=$1",
        mr["id"].as_i64().unwrap()
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!auto);
    let notes = sqlx::query_scalar!("SELECT count(*) AS \"n!\" FROM notes n JOIN discussions d ON d.id=n.discussion_id WHERE n.system AND d.noteable_type='mr' AND d.noteable_id=$1", mr["id"].as_i64().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(notes >= 2);
    // Set again; the runner finishes the jobs and the MR merges as the user who set it.
    assert_eq!(
        code(&pool, "POST", &set, Some(&f.maintainer), json!(null)).await,
        204
    );
    while let Some(job) = request_job(&pool, &token).await {
        finish(&pool, &job, "success", json!({})).await;
    }
    assert_eq!(
        f.pipeline(&pool, p2["id"].as_i64().unwrap()).await["status"],
        "success"
    );
    wait_for(|| {
        let pool = pool.clone();
        let path = mr_path.clone();
        let s = &f.owner;
        async move { ok(&pool, "GET", &path, s, json!(null)).await["state"] == "merged" }
    })
    .await;
    let merged = ok(&pool, "GET", &mr_path, &f.owner, json!(null)).await;
    assert_eq!(merged["merged_by"]["id"], f.maintainer.user_id);
    assert!(head(&f.root, "main").is_some());

    // Re-check as the user: a user who lost access cannot merge, and MWPS is canceled.
    let other = f.change(
        "other",
        &[(".bigit-ci.yml", PIPE), ("README.md", "other\n")],
        "other",
    );
    f.push(&pool, &f.developer, "other", &other).await;
    let po = f.pipeline_for(&pool, &other).await;
    let mr2 = ok(
        &pool,
        "POST",
        &format!("{}/merge_requests", f.base),
        &f.developer,
        json!({"source_branch":"other","target_branch":"main","title":"Other"}),
    )
    .await;
    let mr2_path = format!("{}/merge_requests/{}", f.base, mr2["iid"]);
    assert_eq!(
        code(
            &pool,
            "POST",
            &format!("{mr2_path}/merge_when_pipeline_succeeds"),
            Some(&f.developer),
            json!(null)
        )
        .await,
        204
    );
    ns::change_member(
        &pool,
        f.owner.user_id,
        "group",
        f.group_id,
        f.developer.user_id,
        Some(20),
    )
    .await
    .unwrap();
    while let Some(job) = request_job(&pool, &token).await {
        finish(&pool, &job, "success", json!({})).await;
    }
    assert_eq!(
        f.pipeline(&pool, po["id"].as_i64().unwrap()).await["status"],
        "success"
    );
    let id2 = mr2["id"].as_i64().unwrap();
    wait_for(|| {
        let pool = pool.clone();
        async move {
            !sqlx::query_scalar!(
                "SELECT merge_when_pipeline_succeeds FROM merge_requests WHERE id=$1",
                id2
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    })
    .await;
    assert_eq!(
        ok(&pool, "GET", &mr2_path, &f.owner, json!(null)).await["state"],
        "opened"
    );
    // Its author learns that the automatic merge failed.
    let todos = ok(&pool, "GET", "/todos", &f.developer, json!(null)).await;
    assert_eq!(todos[0]["action_name"], "unmergeable");
    assert_eq!(todos[0]["target"]["id"], id2);
}

/// A failed pipeline gives the merge request's author a to-do; a passing retry resolves it.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn failed_pipelines_create_todos(pool: PgPool) {
    let yaml = "check:\n  script: [x]\n";
    let f = fixture(&pool, 97142, "team", yaml).await;
    let token = f.runner(&pool, &[], true).await;
    let sha = f.change("feature", &[(".bigit-ci.yml", yaml), ("a", "a")], "feature");
    f.push(&pool, &f.developer, "feature", &sha).await;
    let pipeline = f.pipeline_for(&pool, &sha).await;
    ok(
        &pool,
        "POST",
        &format!("{}/merge_requests", f.base),
        &f.developer,
        json!({"source_branch":"feature","target_branch":"main","title":"Feature"}),
    )
    .await;
    let todos = |n: usize| {
        let (pool, f) = (pool.clone(), &f);
        async move {
            let list = ok(&pool, "GET", "/todos", &f.developer, json!(null)).await;
            list.as_array().unwrap().len() == n
                && (n == 0 || list[0]["action_name"] == "build_failed")
        }
    };
    while let Some(job) = request_job(&pool, &token).await {
        finish(
            &pool,
            &job,
            "failed",
            json!({"failure_reason":"script_failure"}),
        )
        .await;
    }
    wait_for(|| todos(1)).await;
    assert_eq!(
        ok(&pool, "GET", "/todos", &f.maintainer, json!(null)).await,
        json!([])
    );
    ok(
        &pool,
        "POST",
        &format!("{}/pipelines/{}/retry", f.base, pipeline["id"]),
        &f.developer,
        json!(null),
    )
    .await;
    while let Some(job) = request_job(&pool, &token).await {
        finish(&pool, &job, "success", json!({})).await;
    }
    wait_for(|| todos(0)).await;
}

#[test]
fn badge_escapes_and_cron_rejects_garbage() {
    assert_eq!(
        super::schedules::escape("a<b>&\"'\u{7}"),
        "a&lt;b&gt;&amp;&quot;&#39;"
    );
    assert_eq!(super::schedules::next_run("not cron", "UTC", 0), None);
    assert_eq!(
        super::schedules::next_run("0 0 * * *", "UTC", 0),
        Some(86_400)
    );
}

/// A project's Maintainers see which variables its groups give it, never their values.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn projects_list_the_variables_of_their_groups(pool: PgPool) {
    let f = fixture(&pool, 97141, "team", PIPE).await;
    let outsider = signed_in(&pool, false, false).await;
    let other = bigit_db::namespaces::create_group(
        &pool,
        outsider.user_id,
        None,
        "Elsewhere".into(),
        "elsewhere",
    )
    .await
    .unwrap()
    .id;
    ok(
        &pool,
        "POST",
        &format!("/groups/{}/variables", f.group_id),
        &f.owner,
        json!({"key":"SSH_KEY","value":"hunter2-hunter2","masked":true,"description":"Deploy"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("/groups/{other}/variables"),
        &outsider,
        json!({"key":"FOREIGN","value":"x"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &format!("{}/variables", f.base),
        &f.maintainer,
        json!({"key":"OWN","value":"x"}),
    )
    .await;
    let url = format!("{}/inherited_variables", f.base);
    let list = ok(&pool, "GET", &url, &f.maintainer, json!(null)).await;
    assert_eq!(
        list,
        json!([{"key":"SSH_KEY","variable_type":"env_var","protected":false,"masked":true,
            "raw":false,"environment_scope":"*","description":"Deploy","group_path":"team",
            "can_reveal":true}])
    );
    // Somebody who manages only the project cannot reveal what the group defines.
    let guest = signed_in(&pool, false, false).await;
    ok(
        &pool,
        "POST",
        &format!("{}/members", f.base),
        &f.owner,
        json!({"user_id": guest.user_id, "access_level": 40}),
    )
    .await;
    let list = ok(&pool, "GET", &url, &guest, json!(null)).await;
    assert_eq!(list[0]["key"], "SSH_KEY");
    assert_eq!(list[0]["can_reveal"], false);
    for (session, expected) in [
        (None, 404),
        (Some(&outsider), 404),
        (Some(&f.developer), 403),
    ] {
        assert_eq!(
            code(&pool, "GET", &url, session, json!(null)).await,
            expected
        );
    }
}

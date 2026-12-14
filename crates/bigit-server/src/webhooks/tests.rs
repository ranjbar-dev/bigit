//! Webhook management against a real Postgres: the authorization matrix, validation and
//! SSRF pre-checks, sealing and audit, the event outbox, push payloads from a real
//! repository, test deliveries and redelivery. Sending is the worker's (bigit-worker
//! tests cover signatures, retries and auto-disable end to end).
use crate::{
    authorization_tests::request,
    identity::tests::{TestSession, master_key, signed_in},
    refs::storage,
};
use axum::body::to_bytes;
use bigit_core::refs::ZERO;
use bigit_db::{PgPool, namespaces as ns};
use serde_json::{Value, json};
use std::path::{Path as FsPath, PathBuf};
use std::process::Stdio;

pub(crate) async fn call(
    pool: &PgPool,
    method: &str,
    path: &str,
    s: Option<&TestSession>,
    body: Value,
) -> (u16, Value) {
    let r = request(pool, method, path, s, None, body).await;
    let status = r.status().as_u16();
    let bytes = to_bytes(r.into_body(), 4 * 1024 * 1024).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

pub(crate) fn git(root: &FsPath, args: &[&str]) -> String {
    let out = bigit_git::repo::command(root)
        .env("GIT_AUTHOR_NAME", "Contributor")
        .env("GIT_AUTHOR_EMAIL", "contributor@example.test")
        .env("GIT_COMMITTER_NAME", "Contributor")
        .env("GIT_COMMITTER_EMAIL", "contributor@example.test")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn hash(root: &FsPath, content: &[u8]) -> String {
    use std::io::Write;
    let mut child = bigit_git::repo::command(root)
        .args(["hash-object", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(content).unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A commit whose tree holds exactly `files` (nested paths allowed).
pub(crate) fn commit(
    root: &FsPath,
    parents: &[&str],
    files: &[(&str, &str)],
    message: &str,
) -> String {
    let index = root.join("bigit-test-index");
    let env = |cmd: &mut std::process::Command| {
        cmd.env("GIT_INDEX_FILE", &index);
    };
    let mut clear = bigit_git::repo::command(root);
    env(&mut clear);
    clear.args(["read-tree", "--empty"]).output().unwrap();
    for (name, content) in files {
        let blob = hash(root, content.as_bytes());
        let mut add = bigit_git::repo::command(root);
        env(&mut add);
        let out = add
            .args([
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("100644,{blob},{name}"),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let mut write = bigit_git::repo::command(root);
    env(&mut write);
    let tree = String::from_utf8(write.args(["write-tree"]).output().unwrap().stdout)
        .unwrap()
        .trim()
        .to_owned();
    let mut args = vec!["commit-tree", tree.as_str(), "-m", message];
    for p in parents {
        args.push("-p");
        args.push(p);
    }
    git(root, &args)
}

pub(crate) struct Fixture {
    pub(crate) owner: TestSession,
    pub(crate) guest: TestSession,
    pub(crate) reporter: TestSession,
    pub(crate) developer: TestSession,
    pub(crate) maintainer: TestSession,
    pub(crate) outsider: TestSession,
    pub(crate) id: i64,
    pub(crate) group_id: i64,
    pub(crate) root: PathBuf,
    pub(crate) head: String,
    _storage: storage::TestStorage,
    _tmp: tempfile::TempDir,
}

/// A private project `<group>/app` with group members of every role and a `main` branch.
pub(crate) async fn fixture(pool: &PgPool, project_id: i64, group_path: &str) -> Fixture {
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
    let head = commit(
        &root,
        &[],
        &[("README.md", "# App\n"), ("src/main.rs", "fn main() {}\n")],
        "Initial",
    );
    git(&root, &["update-ref", "refs/heads/main", &head]);
    Fixture {
        owner,
        guest,
        reporter,
        developer,
        maintainer,
        outsider,
        id: project_id,
        group_id,
        root,
        head,
        _storage: guard,
        _tmp: tmp,
    }
}

/// Anonymous and outsiders get 404, `below` gets its status, `allowed` succeeds.
async fn matrix(
    pool: &PgPool,
    f: &Fixture,
    method: &str,
    path: &str,
    input: Value,
    below: (&TestSession, u16),
    allowed: &TestSession,
) -> (u16, Value) {
    for s in [None, Some(&f.outsider)] {
        assert_eq!(
            call(pool, method, path, s, input.clone()).await.0,
            404,
            "{method} {path} without access"
        );
    }
    assert_eq!(
        call(pool, method, path, Some(below.0), input.clone())
            .await
            .0,
        below.1,
        "{method} {path} below the lowest role"
    );
    let reply = call(pool, method, path, Some(allowed), input).await;
    assert!(
        (200..300).contains(&reply.0),
        "{method} {path} as the lowest allowed role: {}",
        reply.0
    );
    reply
}

pub(crate) async fn issue(
    pool: &PgPool,
    project: i64,
    author: i64,
    title: &str,
    confidential: bool,
) -> i64 {
    sqlx::query_scalar!(
        "INSERT INTO issues(project_id,iid,title,author_id,confidential,description_md)
        VALUES($1,(SELECT coalesce(max(iid),0)+1 FROM issues WHERE project_id=$1),$2,$3,$4,'Steps')
        RETURNING id",
        project,
        title,
        author,
        confidential
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

fn hook_body(url: &str) -> Value {
    json!({"url": url, "token": "s3cret-token-value", "issues_events": true})
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn webhook_endpoint_matrix(pool: PgPool) {
    let f = fixture(&pool, 97301, "hooks").await;
    issue(&pool, f.id, f.owner.user_id, "Sample", false).await;
    let p = format!("/projects/{}/hooks", f.id);
    let g = format!("/groups/{}/hooks", f.group_id);
    let below_p = (&f.developer, 403);
    let below_g = (&f.maintainer, 403);
    for (base, below, allowed) in [(&p, below_p, &f.maintainer), (&g, below_g, &f.owner)] {
        let (status, hook) = matrix(
            &pool,
            &f,
            "POST",
            base,
            hook_body("https://hooks.example.com/in"),
            below,
            allowed,
        )
        .await;
        assert_eq!(status, 201);
        assert!(hook.get("token").is_none());
        let one = format!("{base}/{}", hook["id"]);
        matrix(&pool, &f, "GET", base, Value::Null, below, allowed).await;
        matrix(&pool, &f, "GET", &one, Value::Null, below, allowed).await;
        matrix(
            &pool,
            &f,
            "PATCH",
            &one,
            json!({"note_events": true}),
            below,
            allowed,
        )
        .await;
        let (status, delivery) = matrix(
            &pool,
            &f,
            "POST",
            &format!("{one}/test/issues_events"),
            Value::Null,
            below,
            allowed,
        )
        .await;
        assert_eq!(status, 201);
        assert_eq!(delivery["status"], "pending");
        let d = format!("{one}/deliveries/{}", delivery["id"]);
        matrix(
            &pool,
            &f,
            "GET",
            &format!("{one}/deliveries"),
            Value::Null,
            below,
            allowed,
        )
        .await;
        matrix(&pool, &f, "GET", &d, Value::Null, below, allowed).await;
        sqlx::query!(
            "UPDATE webhook_deliveries SET status='failed' WHERE id=$1",
            delivery["id"].as_i64().unwrap()
        )
        .execute(&pool)
        .await
        .unwrap();
        matrix(
            &pool,
            &f,
            "POST",
            &format!("{d}/redeliver"),
            Value::Null,
            below,
            allowed,
        )
        .await;
        matrix(&pool, &f, "DELETE", &one, Value::Null, below, allowed).await;
    }
    // Guests and reporters of the project are below Maintainer too.
    for s in [&f.guest, &f.reporter] {
        assert_eq!(call(&pool, "GET", &p, Some(s), Value::Null).await.0, 403);
    }
    // Hidden projects and groups are 404 even to administrators (no implicit access).
    let admin = signed_in(&pool, true, true).await;
    assert_eq!(
        call(&pool, "GET", &p, Some(&admin), Value::Null).await.0,
        404
    );
    // Outbound request settings: administrators in sudo mode only.
    let path = "/admin/settings/outbound_requests";
    let plain_admin = signed_in(&pool, true, false).await;
    for (s, status) in [
        (None, 404),
        (Some(&f.owner), 404),
        (Some(&plain_admin), 403),
    ] {
        assert_eq!(call(&pool, "GET", path, s, Value::Null).await.0, status);
        assert_eq!(
            call(
                &pool,
                "PUT",
                path,
                s,
                json!({"outbound_local_requests_allowlist": []})
            )
            .await
            .0,
            status
        );
    }
    let (status, body) = call(&pool, "GET", path, Some(&admin), Value::Null).await;
    assert_eq!(
        (status, body),
        (200, json!({"outbound_local_requests_allowlist": []}))
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn hooks_validate_urls_seal_secrets_and_audit(pool: PgPool) {
    let f = fixture(&pool, 97302, "sealed").await;
    let p = format!("/projects/{}/hooks", f.id);
    let m = Some(&f.maintainer);
    // Validation and SSRF pre-checks. Names are not resolved here: plain HTTP to a name,
    // and the addresses it resolves to, are checked on every delivery.
    for (body, status) in [
        (json!({"url": "https://hooks.example.com"}), 422),
        (
            json!({"url": "https://hooks.example.com", "token": "short"}),
            400,
        ),
        (hook_body("https://127.0.0.1/in"), 400),
        (hook_body("https://localhost/in"), 400),
        (hook_body("https://169.254.169.254/latest/meta-data"), 400),
        (hook_body("https://[::ffff:127.0.0.1]/in"), 400),
        (hook_body("https://10.1.2.3/in"), 400),
        (hook_body("https://0x7f.0.0.1/in"), 400),
        (hook_body("https://user:pass@hooks.example.com/in"), 400),
        (hook_body("ftp://hooks.example.com/in"), 400),
        (hook_body("https://hooks.example.com:22/in"), 400),
        (
            json!({"url": "https://hooks.example.com", "token": "s3cret-token", "branch_filter_strategy": "regex", "push_events_branch_filter": "("}),
            400,
        ),
        (
            json!({"url": "https://hooks.example.com", "token": "s3cret-token", "branch_filter_strategy": "glob"}),
            400,
        ),
    ] {
        assert_eq!(
            call(&pool, "POST", &p, m, body.clone()).await.0,
            status,
            "{body}"
        );
    }
    // The administrator allows a local receiver.
    let admin = signed_in(&pool, true, true).await;
    let path = "/admin/settings/outbound_requests";
    assert_eq!(
        call(
            &pool,
            "PUT",
            path,
            Some(&admin),
            json!({"outbound_local_requests_allowlist": ["bad entry!"]})
        )
        .await
        .0,
        400
    );
    let (status, _) = call(
        &pool,
        "PUT",
        path,
        Some(&admin),
        json!({"outbound_local_requests_allowlist": ["127.0.0.1", " "]}),
    )
    .await;
    assert_eq!(status, 200);
    let (status, body) = call(&pool, "GET", path, Some(&admin), Value::Null).await;
    assert_eq!(
        (status, body),
        (
            200,
            json!({"outbound_local_requests_allowlist": ["127.0.0.1"]})
        )
    );
    let (status, hook) = call(
        &pool,
        "POST",
        &p,
        m,
        json!({"url": "http://127.0.0.1:9/in#frag", "token": "s3cret-token-value", "name": "CI", "tag_push_events": true,
               "branch_filter_strategy": "wildcard", "push_events_branch_filter": "release/*"}),
    )
    .await;
    assert_eq!(status, 201);
    assert_eq!(hook["url"], "http://127.0.0.1:9/in");
    assert_eq!(hook["push_events"], true);
    assert_eq!(hook["tag_push_events"], true);
    assert_eq!(hook["issues_events"], false);
    assert_eq!(hook["alert_status"], "executable");
    assert!(hook.get("token").is_none());
    let id = hook["id"].as_i64().unwrap();
    // The secret is sealed to its row and never stored or audited in clear.
    let sealed = sqlx::query_scalar!("SELECT secret_enc FROM webhooks WHERE id=$1", id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .unwrap();
    assert!(!sealed.windows(5).any(|w| w == b"s3cre"));
    let opened = master_key()
        .open_column("webhooks", "secret_enc", id, &sealed)
        .unwrap();
    assert_eq!(opened, b"s3cret-token-value");
    assert!(
        master_key()
            .open_column("webhooks", "secret_enc", id + 1, &sealed)
            .is_err()
    );
    // Rotate the token; saving re-enables a hook disabled for failures.
    sqlx::query!(
        "UPDATE webhooks SET recent_failures=41,disabled_until=now()+interval '1 hour' WHERE id=$1",
        id
    )
    .execute(&pool)
    .await
    .unwrap();
    let one = format!("{p}/{id}");
    assert_eq!(
        call(&pool, "GET", &one, m, Value::Null).await.1["alert_status"],
        "disabled"
    );
    let (status, updated) = call(
        &pool,
        "PATCH",
        &one,
        m,
        json!({"token": "rotated-token-value", "push_events": false, "branch_filter_strategy": "all_branches"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(updated["alert_status"], "executable");
    assert_eq!(updated["recent_failures"], 0);
    assert_eq!(updated["push_events"], false);
    assert_eq!(updated["tag_push_events"], true);
    assert_eq!(updated["push_events_branch_filter"], "");
    assert_eq!(
        call(
            &pool,
            "PATCH",
            &one,
            m,
            json!({"url": "https://192.168.1.1/x"})
        )
        .await
        .0,
        400
    );
    assert_eq!(
        call(&pool, "PATCH", &one, m, json!({"token": "x"})).await.0,
        400
    );
    let sealed = sqlx::query_scalar!("SELECT secret_enc FROM webhooks WHERE id=$1", id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        master_key()
            .open_column("webhooks", "secret_enc", id, &sealed)
            .unwrap(),
        b"rotated-token-value"
    );
    let audit: Vec<(String, Value)> = sqlx::query!(
        "SELECT action,details FROM audit_events WHERE entity_type='webhook' ORDER BY id"
    )
    .fetch_all(&pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.action, r.details))
    .collect();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0].0, "webhook.create");
    assert_eq!(audit[0].1["host"], "127.0.0.1");
    assert_eq!(
        audit[1].1["changed"],
        json!(["token", "events", "branch_filter"])
    );
    for (_, d) in &audit {
        assert!(!d.to_string().contains("token-value"));
    }
    // At most 100 hooks per project.
    for n in 0..99 {
        sqlx::query!(
            "INSERT INTO webhooks(scope_type,scope_id,url,events,created_by) VALUES('project',$1,$2,'{}',$3)",
            f.id,
            format!("https://h{n}.example.com/x"),
            f.owner.user_id
        )
        .execute(&pool)
        .await
        .unwrap();
    }
    assert_eq!(
        call(
            &pool,
            "POST",
            &p,
            m,
            hook_body("https://hooks.example.com/in")
        )
        .await
        .0,
        409
    );
    assert_eq!(
        call(&pool, "GET", &format!("{p}?per_page=100"), m, Value::Null)
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        100
    );
    assert_eq!(call(&pool, "DELETE", &one, m, Value::Null).await.0, 204);
    assert_eq!(call(&pool, "GET", &one, m, Value::Null).await.0, 404);
    assert_eq!(call(&pool, "DELETE", &one, m, Value::Null).await.0, 404);
    // Hooks of another project are not reachable through this one.
    let other = sqlx::query_scalar!("SELECT id FROM webhooks WHERE scope_id=$1 LIMIT 1", f.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let group_path = format!("/groups/{}/hooks/{other}", f.group_id);
    assert_eq!(
        call(&pool, "GET", &group_path, Some(&f.owner), Value::Null)
            .await
            .0,
        404
    );
}

async fn webhook_jobs(pool: &PgPool) -> Vec<Value> {
    sqlx::query_scalar!("SELECT payload FROM jobs WHERE kind='webhook_event' ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn events_are_queued_with_the_change(pool: PgPool) {
    let f = fixture(&pool, 97303, "events").await;
    let base = format!("/projects/{}", f.id);
    let o = Some(&f.owner);
    // No hook: nothing is queued.
    let (status, created) = call(
        &pool,
        "POST",
        &format!("{base}/issues"),
        o,
        json!({"title": "First"}),
    )
    .await;
    assert_eq!(status, 200);
    assert!(webhook_jobs(&pool).await.is_empty());
    // A group hook receives the project's events.
    let (status, _) = call(
        &pool,
        "POST",
        &format!("/groups/{}/hooks", f.group_id),
        o,
        json!({"url": "https://hooks.example.com/in", "token": "s3cret-token-value", "push_events": false,
               "issues_events": true, "confidential_issues_events": true, "note_events": true}),
    )
    .await;
    assert_eq!(status, 201);
    let iid = created["iid"].as_i64().unwrap();
    assert_eq!(
        call(
            &pool,
            "PATCH",
            &format!("{base}/issues/{iid}"),
            o,
            json!({"title": "Renamed", "state_event": "close"})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("{base}/issues/{iid}/notes"),
            o,
            json!({"body": "Looks good"})
        )
        .await
        .0,
        200
    );
    let (_, secret) = call(
        &pool,
        "POST",
        &format!("{base}/issues"),
        o,
        json!({"title": "Hidden", "confidential": true}),
    )
    .await;
    // An update without changes queues nothing.
    assert_eq!(
        call(
            &pool,
            "PATCH",
            &format!("{base}/issues/{iid}"),
            o,
            json!({"title": "Renamed"})
        )
        .await
        .0,
        200
    );
    let jobs = webhook_jobs(&pool).await;
    assert_eq!(jobs.len(), 3, "{jobs:?}");
    assert_eq!(jobs[0]["event"], "issues_events");
    assert_eq!(jobs[0]["action"], "close");
    assert_eq!(
        jobs[0]["changes"]["title"],
        json!({"previous": "First", "current": "Renamed"})
    );
    assert_eq!(
        jobs[0]["changes"]["state_id"],
        json!({"previous": 1, "current": 2})
    );
    assert_eq!(jobs[1]["event"], "note_events");
    assert_eq!(jobs[2]["event"], "confidential_issues_events");
    assert_eq!(jobs[2]["action"], "open");
    assert_eq!(jobs[2]["project_id"], f.id);
    // The payload is built from the database in GitLab's shape.
    let urls = bigit_db::webhooks::Urls::from_origin("https://git.example.com");
    let payload = bigit_db::webhooks::event_payload(&pool, &urls, &jobs[0])
        .await
        .unwrap()
        .unwrap();
    let mut keys: Vec<&str> = payload
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "assignees",
            "changes",
            "event_type",
            "labels",
            "object_attributes",
            "object_kind",
            "project",
            "repository",
            "user"
        ]
    );
    assert_eq!(payload["object_kind"], "issue");
    assert_eq!(payload["event_type"], "issue");
    assert_eq!(payload["user"]["id"], f.owner.user_id);
    assert_eq!(payload["user"]["email"], "[REDACTED]");
    assert_eq!(payload["project"]["path_with_namespace"], "events/app");
    assert_eq!(
        payload["project"]["web_url"],
        "https://git.example.com/events/app"
    );
    assert_eq!(
        payload["project"]["git_ssh_url"],
        "git@git.example.com:events/app.git"
    );
    assert_eq!(payload["project"]["visibility_level"], 0);
    assert_eq!(payload["object_attributes"]["iid"], iid);
    assert_eq!(payload["object_attributes"]["state"], "closed");
    assert_eq!(payload["object_attributes"]["action"], "close");
    assert_eq!(
        payload["object_attributes"]["url"],
        format!("https://git.example.com/events/app/-/issues/{iid}")
    );
    let note = bigit_db::webhooks::event_payload(&pool, &urls, &jobs[1])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note["object_kind"], "note");
    assert_eq!(note["object_attributes"]["noteable_type"], "Issue");
    assert_eq!(note["object_attributes"]["note"], "Looks good");
    assert_eq!(note["issue"]["iid"], iid);
    assert!(note["merge_request"].is_null());
    let hidden = bigit_db::webhooks::event_payload(&pool, &urls, &jobs[2])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hidden["event_type"], "confidential_issue");
    assert_eq!(hidden["object_attributes"]["iid"], secret["iid"]);
    // Inactive hooks queue nothing.
    sqlx::query!("UPDATE webhooks SET active=false")
        .execute(&pool)
        .await
        .unwrap();
    call(
        &pool,
        "POST",
        &format!("{base}/issues"),
        o,
        json!({"title": "Quiet"}),
    )
    .await;
    assert_eq!(webhook_jobs(&pool).await.len(), 3);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn push_events_carry_commits_from_the_repository(pool: PgPool) {
    let f = fixture(&pool, 97304, "pushes").await;
    let input = |old: &str, new: &str, r: &str| bigit_server::repository::HookInput {
        project_id: f.id,
        user_id: f.developer.user_id,
        updates: vec![bigit_server::repository::RefUpdate {
            old_sha: old.into(),
            new_sha: new.into(),
            ref_name: r.into(),
        }],
        push_options: Vec::new(),
    };
    // Without a hook the repository is not even read.
    crate::webhooks::pushed(&pool, &input(ZERO, &f.head, "refs/heads/main")).await;
    assert!(webhook_jobs(&pool).await.is_empty());
    let (status, _) = call(
        &pool,
        "POST",
        &format!("/projects/{}/hooks", f.id),
        Some(&f.maintainer),
        json!({"url": "https://hooks.example.com/in", "token": "s3cret-token-value", "tag_push_events": true}),
    )
    .await;
    assert_eq!(status, 201);
    let second = commit(
        &f.root,
        &[&f.head],
        &[("README.md", "# App v2\n"), ("docs/guide.md", "Guide\n")],
        "Second\n\nBody",
    );
    git(&f.root, &["update-ref", "refs/heads/main", &second]);
    git(&f.root, &["update-ref", "refs/tags/v1", &second]);
    crate::webhooks::pushed(&pool, &input(&f.head, &second, "refs/heads/main")).await;
    crate::webhooks::pushed(&pool, &input(ZERO, &second, "refs/tags/v1")).await;
    crate::webhooks::pushed(&pool, &input(&second, ZERO, "refs/heads/gone")).await;
    let jobs = webhook_jobs(&pool).await;
    assert_eq!(jobs.len(), 3);
    let push = &jobs[0]["push"];
    assert_eq!(jobs[0]["event"], "push_events");
    assert_eq!(push["before"], f.head);
    assert_eq!(push["after"], second);
    assert_eq!(push["checkout_sha"], second);
    assert_eq!(push["ref"], "refs/heads/main");
    assert_eq!(push["total_commits_count"], 1);
    let c = &push["commits"][0];
    assert_eq!(c["id"], second);
    assert_eq!(c["title"], "Second");
    assert_eq!(c["author"]["email"], "contributor@example.test");
    assert_eq!(c["added"], json!(["docs/guide.md"]));
    assert_eq!(c["modified"], json!(["README.md"]));
    assert_eq!(c["removed"], json!(["src/main.rs"]));
    assert_eq!(jobs[1]["event"], "tag_push_events");
    assert_eq!(jobs[1]["push"]["object_kind"], "tag_push");
    assert_eq!(jobs[2]["push"]["checkout_sha"], Value::Null);
    assert_eq!(jobs[2]["push"]["commits"], json!([]));
    let urls = bigit_db::webhooks::Urls::from_origin("https://git.example.com/");
    let payload = bigit_db::webhooks::event_payload(&pool, &urls, &jobs[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(payload["object_kind"], "push");
    assert_eq!(payload["user_id"], f.developer.user_id);
    assert_eq!(payload["user_email"], "[REDACTED]");
    assert_eq!(payload["project_id"], f.id);
    assert_eq!(
        payload["repository"]["git_http_url"],
        "https://git.example.com/pushes/app.git"
    );
    assert_eq!(
        payload["commits"][0]["url"],
        format!("{}/pushes/app/-/commit/{second}", bigit_mail::origin())
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn test_deliveries_and_redelivery(pool: PgPool) {
    let f = fixture(&pool, 97305, "tests").await;
    let m = Some(&f.maintainer);
    let (_, hook) = call(
        &pool,
        "POST",
        &format!("/projects/{}/hooks", f.id),
        m,
        hook_body("https://hooks.example.com/in"),
    )
    .await;
    let one = format!("/projects/{}/hooks/{}", f.id, hook["id"]);
    // Nothing to send yet, or an unknown event.
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("{one}/test/issues_events"),
            m,
            Value::Null
        )
        .await
        .0,
        400
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("{one}/test/bogus_events"),
            m,
            Value::Null
        )
        .await
        .0,
        400
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("{one}/test/tag_push_events"),
            m,
            Value::Null
        )
        .await
        .0,
        400
    );
    issue(&pool, f.id, f.owner.user_id, "Sample", false).await;
    let (status, issue_test) = call(
        &pool,
        "POST",
        &format!("{one}/test/issues_events"),
        m,
        Value::Null,
    )
    .await;
    assert_eq!(status, 201);
    assert_eq!(issue_test["trigger"], "test");
    assert_eq!(issue_test["event_name"], "Issue Hook");
    let (status, push_test) = call(
        &pool,
        "POST",
        &format!("{one}/test/push_events"),
        m,
        Value::Null,
    )
    .await;
    assert_eq!(status, 201);
    let (_, list) = call(&pool, "GET", &format!("{one}/deliveries"), m, Value::Null).await;
    let ids: Vec<i64> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            push_test["id"].as_i64().unwrap(),
            issue_test["id"].as_i64().unwrap()
        ]
    );
    let (_, page) = call(
        &pool,
        "GET",
        &format!("{one}/deliveries?per_page=1&before={}", ids[0]),
        m,
        Value::Null,
    )
    .await;
    assert_eq!(page.as_array().unwrap().len(), 1);
    assert_eq!(page[0]["id"], ids[1]);
    let (_, detail) = call(
        &pool,
        "GET",
        &format!("{one}/deliveries/{}", ids[0]),
        m,
        Value::Null,
    )
    .await;
    let body: Value = serde_json::from_str(detail["request_body"].as_str().unwrap()).unwrap();
    assert_eq!(body["object_kind"], "push");
    assert_eq!(body["after"], f.head);
    assert_eq!(
        body["commits"][0]["added"],
        json!(["README.md", "src/main.rs"])
    );
    let jobs =
        sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM jobs WHERE kind='deliver_webhook'"#)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(jobs, 2);
    // Redelivery: not while pending; afterwards the same body and delivery id.
    let d = format!("{one}/deliveries/{}", ids[1]);
    assert_eq!(
        call(&pool, "POST", &format!("{d}/redeliver"), m, Value::Null)
            .await
            .0,
        409
    );
    sqlx::query!(
        "UPDATE webhook_deliveries SET status='failed' WHERE id=$1",
        ids[1]
    )
    .execute(&pool)
    .await
    .unwrap();
    let (status, again) = call(&pool, "POST", &format!("{d}/redeliver"), m, Value::Null).await;
    assert_eq!(status, 201);
    assert_eq!(again["trigger"], "redelivery");
    assert_eq!(again["delivery_uuid"], issue_test["delivery_uuid"]);
    let bodies: Vec<String> = sqlx::query_scalar!(
        "SELECT request_body FROM webhook_deliveries WHERE delivery_uuid::text=$1",
        issue_test["delivery_uuid"].as_str().unwrap()
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0], bodies[1]);
    // Another hook's deliveries are not reachable.
    let (_, other) = call(
        &pool,
        "POST",
        &format!("/projects/{}/hooks", f.id),
        m,
        hook_body("https://other.example.com/in"),
    )
    .await;
    let foreign = format!(
        "/projects/{}/hooks/{}/deliveries/{}",
        f.id, other["id"], ids[1]
    );
    assert_eq!(call(&pool, "GET", &foreign, m, Value::Null).await.0, 404);
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("{foreign}/redeliver"),
            m,
            Value::Null
        )
        .await
        .0,
        404
    );
    // Group hooks test with the newest project of the group.
    let (_, gh) = call(
        &pool,
        "POST",
        &format!("/groups/{}/hooks", f.group_id),
        Some(&f.owner),
        hook_body("https://hooks.example.com/g"),
    )
    .await;
    let (status, _) = call(
        &pool,
        "POST",
        &format!("/groups/{}/hooks/{}/test/push_events", f.group_id, gh["id"]),
        Some(&f.owner),
        Value::Null,
    )
    .await;
    assert_eq!(status, 201);
}

/// WH-1: a Maintainer's hook to a destination reachable only through the administrator's
/// allowlist cannot read that internal service's answer through the delivery log.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn internal_destinations_do_not_leak_responses(pool: PgPool) {
    let f = fixture(&pool, 97481, "internal").await;
    let m = Some(&f.maintainer);
    let admin = signed_in(&pool, true, false).await;
    bigit_db::webhooks::set_outbound_allowlist(&pool, admin.user_id, &["10.1.2.3".into()])
        .await
        .unwrap();
    issue(&pool, f.id, f.owner.user_id, "Sample", false).await;
    let mut seen = Vec::new();
    for url in ["http://10.1.2.3:8080/admin", "https://hooks.example.com/in"] {
        let (status, hook) = call(
            &pool,
            "POST",
            &format!("/projects/{}/hooks", f.id),
            m,
            hook_body(url),
        )
        .await;
        assert_eq!(status, 201, "{hook}");
        let one = format!("/projects/{}/hooks/{}", f.id, hook["id"]);
        let (status, sent) = call(
            &pool,
            "POST",
            &format!("{one}/test/issues_events"),
            m,
            Value::Null,
        )
        .await;
        assert_eq!(status, 201);
        // What a worker before WH-1 would have logged.
        sqlx::query!(
            "UPDATE webhook_deliveries SET status='succeeded',response_status=200,
            response_headers=$2,response_body_excerpt='internal secret' WHERE id=$1",
            sent["id"].as_i64().unwrap(),
            json!({"Content-Type": "text/plain", "X-Internal-Token": "abc"})
        )
        .execute(&pool)
        .await
        .unwrap();
        let (status, detail) = call(
            &pool,
            "GET",
            &format!("{one}/deliveries/{}", sent["id"]),
            m,
            Value::Null,
        )
        .await;
        assert_eq!(status, 200);
        seen.push(detail);
    }
    assert_eq!(seen[0]["response_status"], 200);
    assert_eq!(seen[0]["response_body"], Value::Null);
    assert_eq!(
        seen[0]["response_headers"],
        json!({"Content-Type": "text/plain"})
    );
    // A public destination's answer is still shown.
    assert_eq!(seen[1]["response_body"], "internal secret");
    assert_eq!(seen[1]["response_headers"]["X-Internal-Token"], "abc");
}

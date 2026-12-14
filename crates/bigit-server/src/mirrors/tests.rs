use super::*;
use crate::authorization_tests::request;
use crate::identity::tests::{TestSession, signed_in};
use axum::body::to_bytes;
use bigit_core::net::client::Resolve;
use bigit_db::namespaces as ns;
use bigit_git::testing::{GitHttpServer, Mode};
use serde_json::{Value, json};
use std::{
    future::Future,
    io,
    net::IpAddr,
    path::{Path, PathBuf},
    pin::Pin,
};

/// Answers every name with fixed addresses.
pub(crate) struct Fixed(pub(crate) Vec<IpAddr>);
impl Resolve for Fixed {
    fn resolve<'a>(
        &'a self,
        _: &'a str,
        _: u16,
    ) -> Pin<Box<dyn Future<Output = io::Result<Vec<IpAddr>>> + Send + 'a>> {
        let answer = self.0.clone();
        Box::pin(async move { Ok(answer) })
    }
}

pub(crate) fn test_client(allow: &[String]) -> SafeClient {
    SafeClient::new(
        Allowlist::parse(allow.iter().map(String::as_str)).unwrap(),
        Limits {
            timeout: Duration::from_secs(20),
            ..Limits::default()
        },
        &[],
    )
    .unwrap()
}

pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    let out = bigit_git::repo::command(dir)
        .env("GIT_AUTHOR_NAME", "Upstream")
        .env("GIT_AUTHOR_EMAIL", "upstream@example.test")
        .env("GIT_COMMITTER_NAME", "Upstream")
        .env("GIT_COMMITTER_EMAIL", "upstream@example.test")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A commit with one file on top of `parent`.
pub(crate) fn commit(repo: &Path, parent: Option<&str>, message: &str) -> String {
    let file = repo.join(format!("{message}.txt"));
    std::fs::write(&file, message).unwrap();
    let blob = git(repo, &["hash-object", "-w", file.to_str().unwrap()]);
    std::fs::remove_file(&file).unwrap();
    let tree = {
        use std::io::Write;
        let mut child = bigit_git::repo::command(repo)
            .arg("mktree")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(
            child.stdin.take().unwrap(),
            "100644 blob {blob}\t{message}.txt"
        )
        .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    let mut args = vec!["commit-tree", tree.as_str(), "-m", message];
    if let Some(p) = parent {
        args.extend(["-p", p]);
    }
    git(repo, &args)
}

/// A bare `upstream.git` under `root`, served over HTTP.
pub(crate) fn upstream(root: &Path) -> PathBuf {
    let repo = root.join("upstream.git");
    std::fs::create_dir_all(&repo).unwrap();
    git(
        &repo,
        &["init", "--quiet", "--bare", "--initial-branch=main"],
    );
    git(&repo, &["config", "http.receivepack", "true"]);
    repo
}

/// Sets the next project id: repository roots of concurrent tests are keyed by id.
pub(crate) async fn next_project_id(pool: &PgPool, id: i64) {
    sqlx::query!(
        "SELECT setval(pg_get_serial_sequence('projects','id'),$1,false)",
        id
    )
    .fetch_one(pool)
    .await
    .unwrap();
}

pub(crate) async fn project(pool: &PgPool, id: i64) -> (i64, i64) {
    next_project_id(pool, id).await;
    let owner = signed_in(pool, false, false).await.user_id;
    let group = ns::create_group(pool, owner, None, "Mirrors".into(), "mirrors")
        .await
        .unwrap();
    let project = ns::create_project(pool, owner, group, "Repo".into(), "repo", "private".into())
        .await
        .unwrap();
    (owner, project.id)
}

async fn session(pool: &PgPool, owner: i64, project: i64, level: i16) -> TestSession {
    let s = signed_in(pool, false, false).await;
    if level > 0 {
        ns::add_member(pool, owner, "project", project, s.user_id, level)
            .await
            .unwrap()
            .unwrap();
    }
    s
}

async fn send(
    pool: &PgPool,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    body: Value,
) -> (axum::http::StatusCode, axum::http::HeaderMap, Value) {
    let response = request(pool, method, path, session, None, body).await;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn mirror_endpoints_need_maintainer_and_never_return_credentials(pool: PgPool) {
    crate::identity::tests::master_key();
    let (owner, project) = project(&pool, 95602).await;
    let base = format!("/projects/{project}/mirrors");
    let maintainer = session(&pool, owner, project, 40).await;
    let developer = session(&pool, owner, project, 30).await;
    let stranger = session(&pool, owner, project, 0).await;
    let create = json!({
        "direction": "push", "url": "https://git.example.com/mirror.git",
        "username": "robot", "password": "hunter2-secret-token"
    });
    // Anonymous and no access: hidden. Developer: forbidden.
    for (who, expected) in [
        (None, Status::NOT_FOUND),
        (Some(&stranger), Status::NOT_FOUND),
        (Some(&developer), Status::FORBIDDEN),
    ] {
        assert_eq!(
            send(&pool, "GET", &base, who, Value::Null).await.0,
            expected
        );
        assert_eq!(
            send(&pool, "POST", &base, who, create.clone()).await.0,
            expected
        );
    }
    let (status, _, created) = send(&pool, "POST", &base, Some(&maintainer), create.clone()).await;
    assert_eq!(status, Status::OK);
    assert_eq!(created["auth_method"], "password");
    assert_eq!(created["credentials_set"], true);
    assert_eq!(created["update_status"], "scheduled");
    let id = created["id"].as_i64().unwrap();
    let mirror = format!("{base}/{id}");
    for (who, expected) in [
        (None, Status::NOT_FOUND),
        (Some(&stranger), Status::NOT_FOUND),
        (Some(&developer), Status::FORBIDDEN),
    ] {
        assert_eq!(
            send(&pool, "GET", &mirror, who, Value::Null).await.0,
            expected
        );
        assert_eq!(
            send(&pool, "PATCH", &mirror, who, json!({"enabled": false}))
                .await
                .0,
            expected
        );
        assert_eq!(
            send(&pool, "POST", &format!("{mirror}/sync"), who, Value::Null)
                .await
                .0,
            expected
        );
        assert_eq!(
            send(&pool, "DELETE", &mirror, who, Value::Null).await.0,
            expected
        );
    }
    let (_, _, listed) = send(&pool, "GET", &base, Some(&maintainer), Value::Null).await;
    let text = listed.to_string();
    assert!(
        !text.contains("hunter2") && !text.contains("robot"),
        "{text}"
    );
    // Sealed at rest, bound to the row, and kept out of the audit log.
    let sealed = sqlx::query_scalar!("SELECT credentials_enc FROM mirrors WHERE id=$1", id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("hunter2"));
    let key = crate::identity::tests::master_key();
    let opened = unseal(key, "mirrors", id, &sealed).unwrap();
    assert_eq!(opened.username, "robot");
    assert!(unseal(key, "mirrors", id + 1, &sealed).is_none());
    assert!(!format!("{opened:?}").contains("hunter2"));
    let audit: Vec<Value> = sqlx::query_scalar!(
        "SELECT details FROM audit_events WHERE entity_type='mirror' AND entity_id=$1",
        id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(audit.len(), 1);
    assert!(!audit[0].to_string().contains("hunter2"));
    // A new destination needs the credentials again.
    let (status, _, _) = send(
        &pool,
        "PATCH",
        &mirror,
        Some(&maintainer),
        json!({"url": "https://other.example.com/m.git"}),
    )
    .await;
    assert_eq!(status, Status::BAD_REQUEST);
    let (status, _, changed) = send(&pool, "PATCH", &mirror, Some(&maintainer),
        json!({"url": "https://other.example.com/m.git", "auth_method": "none", "interval_minutes": 60})).await;
    assert_eq!(status, Status::OK);
    assert_eq!(
        (
            changed["credentials_set"].clone(),
            changed["interval_minutes"].clone()
        ),
        (json!(false), json!(60))
    );
    // Sync now: once a minute.
    let (status, _, _) = send(
        &pool,
        "POST",
        &format!("{mirror}/sync"),
        Some(&maintainer),
        Value::Null,
    )
    .await;
    assert_eq!(status, Status::ACCEPTED);
    let (status, headers, _) = send(
        &pool,
        "POST",
        &format!("{mirror}/sync"),
        Some(&maintainer),
        Value::Null,
    )
    .await;
    assert_eq!(status, Status::TOO_MANY_REQUESTS);
    assert!(
        headers[header::RETRY_AFTER]
            .to_str()
            .unwrap()
            .parse::<i64>()
            .unwrap()
            > 0
    );
    send(
        &pool,
        "PATCH",
        &mirror,
        Some(&maintainer),
        json!({"enabled": false}),
    )
    .await;
    sqlx::query!("UPDATE mirrors SET last_manual_at=NULL WHERE id=$1", id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        send(
            &pool,
            "POST",
            &format!("{mirror}/sync"),
            Some(&maintainer),
            Value::Null
        )
        .await
        .0,
        Status::CONFLICT
    );
    // One pull mirror; at most ten push mirrors.
    let pull = json!({"direction": "pull", "url": "https://git.example.com/source.git"});
    assert_eq!(
        send(&pool, "POST", &base, Some(&maintainer), pull.clone())
            .await
            .0,
        Status::OK
    );
    assert_eq!(
        send(&pool, "POST", &base, Some(&maintainer), pull).await.0,
        Status::CONFLICT
    );
    for i in 1..10 {
        let push = json!({"direction": "push", "url": format!("https://git.example.com/{i}.git")});
        assert_eq!(
            send(&pool, "POST", &base, Some(&maintainer), push).await.0,
            Status::OK
        );
    }
    let push = json!({"direction": "push", "url": "https://git.example.com/11.git"});
    assert_eq!(
        send(&pool, "POST", &base, Some(&maintainer), push).await.0,
        Status::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        send(&pool, "DELETE", &mirror, Some(&maintainer), Value::Null)
            .await
            .0,
        Status::NO_CONTENT
    );
    assert_eq!(
        send(&pool, "GET", &mirror, Some(&maintainer), Value::Null)
            .await
            .0,
        Status::NOT_FOUND
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn unsafe_mirror_urls_are_refused(pool: PgPool) {
    crate::identity::tests::master_key();
    let (owner, project) = project(&pool, 95603).await;
    let maintainer = session(&pool, owner, project, 40).await;
    for url in [
        "http://git.example.com/x.git",
        "https://127.0.0.1/x.git",
        "https://10.0.0.8/x.git",
        "https://169.254.169.254/latest",
        "https://[::1]/x.git",
        "https://localhost/x.git",
        "https://intranet/x.git",
        "https://git.example.com:22/x.git",
        "https://user:pass@git.example.com/x.git",
        "https://git.example.com/x.git?upload-pack=sh",
        "file:///etc/passwd",
        "ext::sh -c touch% /tmp/pwned",
        "ssh://git@git.example.com/x.git",
        "git://git.example.com/x.git",
        "/srv/repos/x.git",
    ] {
        let body = json!({"direction": "pull", "url": url});
        let (status, _, _) = send(
            &pool,
            "POST",
            &format!("/projects/{project}/mirrors"),
            Some(&maintainer),
            body,
        )
        .await;
        assert_eq!(status, Status::BAD_REQUEST, "{url}");
    }
    let bad = json!({"direction": "sideways", "url": "https://git.example.com/x.git"});
    assert_eq!(
        send(
            &pool,
            "POST",
            &format!("/projects/{project}/mirrors"),
            Some(&maintainer),
            bad
        )
        .await
        .0,
        Status::BAD_REQUEST
    );
    let bad =
        json!({"direction": "pull", "url": "https://git.example.com/x.git", "interval_minutes": 1});
    assert_eq!(
        send(
            &pool,
            "POST",
            &format!("/projects/{project}/mirrors"),
            Some(&maintainer),
            bad
        )
        .await
        .0,
        Status::BAD_REQUEST
    );
}

async fn add(
    pool: &PgPool,
    owner: i64,
    project: i64,
    direction: &str,
    url: &str,
    secret: Option<&Secret>,
) -> i64 {
    let key = crate::identity::tests::master_key();
    let new = db::NewMirror {
        direction: direction.into(),
        url: url.into(),
        auth_method: if secret.is_some() { "password" } else { "none" }.into(),
        enabled: true,
        only_protected_branches: false,
        keep_divergent_refs: false,
        overwrite_diverged_branches: false,
        trigger_builds: false,
        interval_minutes: 30,
    };
    let sealer = |row: i64| match secret {
        Some(s) => seal(key, "mirrors", row, s).map(Some),
        None => Ok(None),
    };
    db::create(pool, owner, project, &new, &sealer)
        .await
        .unwrap()
        .unwrap()
}

async fn state(pool: &PgPool, id: i64) -> (String, Option<String>) {
    let row = sqlx::query!(
        "SELECT update_status,last_error FROM mirrors WHERE id=$1",
        id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (row.update_status, row.last_error)
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn pull_mirror_follows_upstream_and_records_the_push(pool: PgPool) {
    let temp = tempfile::tempdir().unwrap();
    let up = upstream(temp.path());
    let first = commit(&up, None, "one");
    git(&up, &["update-ref", "refs/heads/main", &first]);
    git(&up, &["update-ref", "refs/tags/v1", &first]);
    let server = GitHttpServer::start(temp.path().into(), Mode::Serve { auth: None });
    let (owner, project) = project(&pool, 95604).await;
    let _storage = crate::refs::storage::test_storage(project, &temp.path().join("repos"));
    let local = crate::refs::storage::root(project).unwrap();
    let url = format!("http://127.0.0.1:{}/upstream.git", server.port);
    let id = add(&pool, owner, project, "pull", &url, None).await;
    let client = test_client(&[format!("127.0.0.1:{}", server.port)]);
    assert_eq!(run_once(&pool, &client).await, Some(id));
    assert_eq!(state(&pool, id).await, ("finished".into(), None));
    assert_eq!(git(&local, &["rev-parse", "refs/heads/main"]), first);
    assert_eq!(git(&local, &["rev-parse", "refs/tags/v1"]), first);
    assert_eq!(git(&local, &["for-each-ref", "refs/bigit-mirror/"]), "");
    // The update was recorded as a push by the mirror's creator.
    let events = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM events WHERE project_id=$1 AND action='push' AND actor_id=$2"#,
        project,
        owner
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(events, 1);
    // Not due again until the interval passed; a fast-forward arrives on "sync now".
    assert_eq!(run_once(&pool, &client).await, None);
    let second = commit(&up, Some(&first), "two");
    git(&up, &["update-ref", "refs/heads/main", &second]);
    git(&up, &["update-ref", "refs/heads/feature", &first]);
    assert_eq!(
        db::request_sync(&pool, project, id, 60).await.unwrap(),
        db::Sync::Scheduled
    );
    assert_eq!(run_once(&pool, &client).await, Some(id));
    assert_eq!(git(&local, &["rev-parse", "refs/heads/main"]), second);
    assert_eq!(git(&local, &["rev-parse", "refs/heads/feature"]), first);
    // A diverged branch is left alone and reported; with overwrite it follows upstream,
    // and branches gone upstream are removed.
    let local_only = commit(&local, Some(&second), "local");
    git(&local, &["update-ref", "refs/heads/main", &local_only]);
    let third = commit(&up, Some(&second), "three");
    git(&up, &["update-ref", "refs/heads/main", &third]);
    git(&up, &["update-ref", "-d", "refs/heads/feature"]);
    sqlx::query!("UPDATE mirrors SET next_run_at=now() WHERE id=$1", id)
        .execute(&pool)
        .await
        .unwrap();
    run_once(&pool, &client).await.unwrap();
    let (status, error) = state(&pool, id).await;
    assert_eq!(status, "failed");
    assert!(error.unwrap().contains("refs/heads/main"));
    assert_eq!(git(&local, &["rev-parse", "refs/heads/main"]), local_only);
    assert_eq!(git(&local, &["rev-parse", "refs/heads/feature"]), first);
    sqlx::query!(
        "UPDATE mirrors SET overwrite_diverged_branches=true,next_run_at=now() WHERE id=$1",
        id
    )
    .execute(&pool)
    .await
    .unwrap();
    run_once(&pool, &client).await.unwrap();
    assert_eq!(state(&pool, id).await, ("finished".into(), None));
    assert_eq!(git(&local, &["rev-parse", "refs/heads/main"]), third);
    assert!(git(&local, &["for-each-ref", "refs/heads/feature"]).is_empty());
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn push_mirror_runs_after_a_push_with_sealed_credentials(pool: PgPool) {
    let temp = tempfile::tempdir().unwrap();
    let up = upstream(temp.path());
    let server = GitHttpServer::start(
        temp.path().into(),
        Mode::Serve {
            auth: Some("robot:s3cret".into()),
        },
    );
    let (owner, project) = project(&pool, 95605).await;
    let _storage = crate::refs::storage::test_storage(project, &temp.path().join("repos"));
    let local = crate::refs::storage::root(project).unwrap();
    let head = commit(&local, None, "local");
    git(&local, &["update-ref", "refs/heads/main", &head]);
    let url = format!("http://127.0.0.1:{}/upstream.git", server.port);
    let secret = Secret {
        username: "robot".into(),
        password: "s3cret".into(),
    };
    let id = add(&pool, owner, project, "push", &url, Some(&secret)).await;
    let wrong = add(&pool, owner, project, "push", &url, None).await;
    let client = test_client(&[format!("127.0.0.1:{}", server.port)]);
    // Both due at creation; one runs at a time per project.
    let first = run_once(&pool, &client).await.unwrap();
    let second = run_once(&pool, &client).await.unwrap();
    assert_eq!([first, second].iter().filter(|m| **m == id).count(), 1);
    assert_eq!(git(&up, &["rev-parse", "refs/heads/main"]), head);
    assert_eq!(state(&pool, id).await, ("finished".into(), None));
    assert_eq!(
        state(&pool, wrong).await,
        ("failed".into(), Some("authentication failed".into()))
    );
    // A push schedules the push mirrors again.
    let next = commit(&local, Some(&head), "next");
    git(&local, &["update-ref", "refs/heads/main", &next]);
    pushed(&pool, project).await;
    run_once(&pool, &client).await.unwrap();
    run_once(&pool, &client).await.unwrap();
    assert_eq!(git(&up, &["rev-parse", "refs/heads/main"]), next);
    // Failures back off exponentially from the interval.
    let (failures, wait) = {
        let row = sqlx::query!(
            r#"SELECT failures,extract(epoch FROM next_run_at-now())::float8 AS "wait!" FROM mirrors WHERE id=$1"#,
            wrong
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        (row.failures, row.wait)
    };
    assert_eq!(failures, 2);
    assert!(wait > 59.0 * 60.0 && wait <= 120.0 * 60.0, "{wait}");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn runs_refuse_internal_destinations_and_redirects(pool: PgPool) {
    let temp = tempfile::tempdir().unwrap();
    let up = upstream(temp.path());
    let first = commit(&up, None, "one");
    git(&up, &["update-ref", "refs/heads/main", &first]);
    let internal = GitHttpServer::start(temp.path().into(), Mode::Serve { auth: None });
    let bouncer = GitHttpServer::start(
        temp.path().into(),
        Mode::Redirect(format!(
            "http://127.0.0.1:{}/upstream.git/info/refs?service=git-upload-pack",
            internal.port
        )),
    );
    let (owner, project) = project(&pool, 95606).await;
    let _storage = crate::refs::storage::test_storage(project, &temp.path().join("repos"));
    let local = crate::refs::storage::root(project).unwrap();
    // A public-looking name that resolves to loopback, which is not allowlisted.
    let rebinding =
        test_client(&[]).with_resolver(Arc::new(Fixed(vec!["127.0.0.1".parse().unwrap()])));
    let id = add(
        &pool,
        owner,
        project,
        "pull",
        "https://git.example.com/upstream.git",
        None,
    )
    .await;
    run_once(&pool, &rebinding).await.unwrap();
    assert_eq!(
        state(&pool, id).await,
        (
            "failed".into(),
            Some("the remote URL is not allowed".into())
        )
    );
    // An allowlisted remote that redirects to an internal one.
    sqlx::query!(
        "UPDATE mirrors SET url=$2,next_run_at=now() WHERE id=$1",
        id,
        format!("http://127.0.0.1:{}/upstream.git", bouncer.port)
    )
    .execute(&pool)
    .await
    .unwrap();
    let client = test_client(&[format!("127.0.0.1:{}", bouncer.port)]);
    run_once(&pool, &client).await.unwrap();
    let (status, error) = state(&pool, id).await;
    assert_eq!(status, "failed");
    assert!(
        matches!(
            error.as_deref(),
            Some(
                "the remote answered with a redirect, which is not followed"
                    | "the Git operation failed"
            )
        ),
        "{error:?}"
    );
    assert!(bouncer.requests() >= 1);
    assert_eq!(internal.requests(), 0);
    assert!(git(&local, &["for-each-ref"]).is_empty());
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn one_run_per_project_and_none_during_an_import(pool: PgPool) {
    let (owner, project) = project(&pool, 95607).await;
    let a = add(
        &pool,
        owner,
        project,
        "push",
        "https://a.example.com/x.git",
        None,
    )
    .await;
    let b = add(
        &pool,
        owner,
        project,
        "push",
        "https://b.example.com/x.git",
        None,
    )
    .await;
    let first = db::claim(&pool, 60).await.unwrap().unwrap();
    assert!(
        db::claim(&pool, 60).await.unwrap().is_none(),
        "the project is busy"
    );
    // A run whose lease was taken over can no longer record its result.
    assert!(
        !db::finish(&pool, first.id, first.run + 1, true, None)
            .await
            .unwrap()
    );
    assert!(
        db::finish(&pool, first.id, first.run, true, None)
            .await
            .unwrap()
    );
    let second = db::claim(&pool, 60).await.unwrap().unwrap();
    assert_eq!(
        [first.id, second.id]
            .iter()
            .filter(|id| [a, b].contains(id))
            .count(),
        2
    );
    assert_ne!(first.id, second.id);
    assert!(
        db::finish(&pool, second.id, second.run, true, None)
            .await
            .unwrap()
    );
    // Due again, but the project is being imported.
    sqlx::query!(
        "UPDATE mirrors SET next_run_at=now() WHERE project_id=$1",
        project
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO imports(project_id,source,source_url,created_by) VALUES($1,'url','https://example.com/x.git',$2)",
        project,
        owner
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(db::claim(&pool, 60).await.unwrap().is_none());
}

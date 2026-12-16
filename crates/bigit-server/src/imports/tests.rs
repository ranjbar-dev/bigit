use super::*;
use crate::authorization_tests::request;
use crate::identity::tests::{TestSession, signed_in};
use crate::mirrors::tests::{commit, git, next_project_id, test_client, upstream};
use axum::{
    body::to_bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use bigit_db::namespaces as ns;
use bigit_git::testing::{GitHttpServer, Mode};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::net::TcpListener;

async fn send(
    pool: &PgPool,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    body: Value,
) -> (StatusCode, Value) {
    let response = request(pool, method, path, session, None, body).await;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A user who can create projects in a fresh group.
async fn group(pool: &PgPool) -> (TestSession, i64) {
    let s = signed_in(pool, false, false).await;
    let g = ns::create_group(pool, s.user_id, None, "Imports".into(), "imports")
        .await
        .unwrap();
    (s, g.namespace_id)
}

async fn allow(pool: &PgPool, actor: i64, entries: &[String]) {
    bigit_db::webhooks::set_outbound_allowlist(pool, actor, entries)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn import_by_url_clones_the_repository(pool: PgPool) {
    crate::identity::tests::master_key();
    let temp = tempfile::tempdir().unwrap();
    let up = upstream(temp.path());
    let first = commit(&up, None, "one");
    let second = commit(&up, Some(&first), "two");
    git(&up, &["update-ref", "refs/heads/trunk", &second]);
    git(&up, &["update-ref", "refs/heads/old", &first]);
    git(&up, &["update-ref", "refs/tags/v1", &first]);
    git(&up, &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
    let server = GitHttpServer::start(temp.path().into(), Mode::Serve { auth: None });
    next_project_id(&pool, 95651).await;
    let (owner, namespace) = group(&pool).await;
    let entry = format!("127.0.0.1:{}", server.port);
    let url = format!("http://127.0.0.1:{}/upstream.git", server.port);
    // Internal destinations need the administrator's allowlist.
    let body = json!({"source": "url", "url": url, "name": "Copy", "path": "copy",
        "namespace_id": namespace, "visibility": "private"});
    assert_eq!(
        send(
            &pool,
            "POST",
            "/projects/import",
            Some(&owner),
            body.clone()
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    allow(&pool, owner.user_id, std::slice::from_ref(&entry)).await;
    assert_eq!(
        send(&pool, "POST", "/projects/import", None, body.clone())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let stranger = signed_in(&pool, false, false).await;
    assert_eq!(
        send(
            &pool,
            "POST",
            "/projects/import",
            Some(&stranger),
            body.clone()
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (status, created) = send(&pool, "POST", "/projects/import", Some(&owner), body).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["import"]["import_status"], "scheduled");
    assert_eq!(created["import"]["import_source"], "url");
    let project = created["project"]["id"].as_i64().unwrap();
    let _storage = crate::refs::storage::test_storage(project, &temp.path().join("repos"));
    let client = test_client(&[entry]);
    assert!(run_once(&pool, &client).await.is_some());
    let (status, state) = send(
        &pool,
        "GET",
        &format!("/projects/{project}/import"),
        Some(&owner),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(state["import_status"], "finished", "{state}");
    assert_eq!(state["import_stage"], "done");
    assert!(state["finished_at"].is_string());
    let repo = crate::refs::storage::root(project).unwrap();
    assert_eq!(git(&repo, &["rev-parse", "refs/heads/trunk"]), second);
    assert_eq!(git(&repo, &["rev-parse", "refs/tags/v1"]), first);
    assert_eq!(git(&repo, &["symbolic-ref", "HEAD"]), "refs/heads/trunk");
    let (_, project_json) = send(
        &pool,
        "GET",
        &format!("/projects/{project}"),
        Some(&owner),
        Value::Null,
    )
    .await;
    assert_eq!(project_json["default_branch"], "trunk");
    // Status visibility: hidden from strangers and anonymous users.
    assert_eq!(
        send(
            &pool,
            "GET",
            &format!("/projects/{project}/import"),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(
            &pool,
            "GET",
            &format!("/projects/{project}/import"),
            Some(&stranger),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let reporter = signed_in(&pool, false, false).await;
    ns::add_member(
        &pool,
        owner.user_id,
        "project",
        project,
        reporter.user_id,
        20,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        send(
            &pool,
            "GET",
            &format!("/projects/{project}/import"),
            Some(&reporter),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );

    // `import_url` on project create takes the same path.
    let body = json!({"name": "Again", "path": "again", "namespace_id": namespace, "visibility": "private",
        "import_url": format!("http://127.0.0.1:{}/upstream.git", server.port)});
    let (status, again) = send(&pool, "POST", "/projects", Some(&owner), body).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    let id = again["id"].as_i64().unwrap();
    let (_, state) = send(
        &pool,
        "GET",
        &format!("/projects/{id}/import"),
        Some(&owner),
        Value::Null,
    )
    .await;
    assert_eq!(state["import_status"], "scheduled");
    let body = json!({"name": "Mixed", "path": "mixed", "namespace_id": namespace, "visibility": "private",
        "initialize_with_readme": true, "import_url": "https://git.example.com/x.git"});
    assert_eq!(
        send(&pool, "POST", "/projects", Some(&owner), body).await.0,
        StatusCode::BAD_REQUEST
    );
    // A project that was not imported has no import.
    let plain = json!({"name": "Plain", "path": "plain", "namespace_id": namespace, "visibility": "private"});
    let (_, plain) = send(&pool, "POST", "/projects", Some(&owner), plain).await;
    let plain = plain["id"].as_i64().unwrap();
    assert_eq!(
        send(
            &pool,
            "GET",
            &format!("/projects/{plain}/import"),
            Some(&owner),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn imports_refuse_unsafe_sources_and_are_limited(pool: PgPool) {
    crate::identity::tests::master_key();
    let (owner, namespace) = group(&pool).await;
    let body = |source: &str, url: &str, path: &str| {
        json!({"source": source, "url": url, "name": path, "path": path,
            "namespace_id": namespace, "visibility": "private"})
    };
    for url in [
        "http://git.example.com/x.git",
        "https://127.0.0.1/x.git",
        "https://192.168.1.1/x.git",
        "https://localhost/x.git",
        "https://user:token@github.com/x/y.git",
        "file:///etc/passwd",
        "ext::sh -c id",
        "ssh://git@github.com/x/y.git",
    ] {
        assert_eq!(
            send(
                &pool,
                "POST",
                "/projects/import",
                Some(&owner),
                body("url", url, "bad")
            )
            .await
            .0,
            StatusCode::BAD_REQUEST,
            "{url}"
        );
    }
    let mut gitlab = body("gitlab", "https://gitlab.example.com", "gl");
    assert_eq!(
        send(
            &pool,
            "POST",
            "/projects/import",
            Some(&owner),
            gitlab.clone()
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    gitlab["source_project"] = json!("group/../etc");
    assert_eq!(
        send(
            &pool,
            "POST",
            "/projects/import",
            Some(&owner),
            gitlab.clone()
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    gitlab["source_project"] = json!("group/project");
    gitlab["password"] = json!("glpat-secret");
    let (status, created) = send(&pool, "POST", "/projects/import", Some(&owner), gitlab).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!created.to_string().contains("glpat-secret"));
    let audit: Vec<Value> =
        sqlx::query_scalar!("SELECT details FROM audit_events WHERE action='project.import'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(!audit.iter().any(|a| a.to_string().contains("glpat")));
    let mut source = body("github", "https://github.com/rust-lang/rust.git", "gh");
    source["source_project"] = json!("x");
    assert_eq!(
        send(&pool, "POST", "/projects/import", Some(&owner), source)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    // At most three imports of a user wait or run at once.
    for path in ["a", "b"] {
        assert_eq!(
            send(
                &pool,
                "POST",
                "/projects/import",
                Some(&owner),
                body("github", "https://github.com/x/y.git", path)
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        send(
            &pool,
            "POST",
            "/projects/import",
            Some(&owner),
            body("github", "https://github.com/x/y.git", "c")
        )
        .await
        .0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

/// `POST /projects/import`: anonymous and outsiders are hidden, a Developer of the group
/// is refused, and a Maintainer (the lowest role that may create projects) imports.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn import_needs_the_project_creation_role(pool: PgPool) {
    crate::identity::tests::master_key();
    let (owner, namespace) = group(&pool).await;
    let group_id = sqlx::query_scalar!("SELECT id FROM groups WHERE namespace_id=$1", namespace)
        .fetch_one(&pool)
        .await
        .unwrap();
    let body = |path: &str| {
        json!({"source": "github", "url": "https://github.com/x/y.git", "name": path,
            "path": path, "namespace_id": namespace, "visibility": "private"})
    };
    let outsider = signed_in(&pool, false, false).await;
    let mut members = Vec::new();
    for level in [10, 20, 30, 40] {
        let user = signed_in(&pool, false, false).await;
        ns::add_member(&pool, owner.user_id, "group", group_id, user.user_id, level)
            .await
            .unwrap()
            .unwrap();
        members.push((level, user));
    }
    for (session, expected) in [
        (None, StatusCode::NOT_FOUND),
        (Some(&outsider), StatusCode::NOT_FOUND),
    ] {
        assert_eq!(
            send(&pool, "POST", "/projects/import", session, body("hidden"))
                .await
                .0,
            expected
        );
    }
    for (level, user) in &members {
        let (status, created) = send(
            &pool,
            "POST",
            "/projects/import",
            Some(user),
            body(&format!("p{level}")),
        )
        .await;
        let expected = if *level >= 40 {
            StatusCode::OK
        } else {
            StatusCode::FORBIDDEN
        };
        assert_eq!(status, expected, "level {level}: {created}");
    }
    let imports = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM imports"#)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(imports, 1);
}

/// The GitLab mock's state: fixtures and counters.
#[derive(Default)]
struct Mock {
    /// The port in the repository URL the API reports.
    git_port: u16,
    head: String,
    base: String,
    hits: Mutex<HashMap<String, usize>>,
    /// Discussions of issue 2 fail with 500 while this is set.
    break_issue_two: std::sync::atomic::AtomicBool,
    rate_limited: AtomicUsize,
    auth_seen: Mutex<Vec<String>>,
}

#[derive(serde::Deserialize)]
struct Paging {
    page: Option<usize>,
}

fn paged(items: Vec<Value>, page: usize, per: usize) -> Response {
    let total = items.len().div_ceil(per).max(1);
    let slice: Vec<Value> = items.into_iter().skip((page - 1) * per).take(per).collect();
    let next = if page < total {
        (page + 1).to_string()
    } else {
        String::new()
    };
    ([("x-next-page", next)], axum::Json(slice)).into_response()
}

fn user(id: i64, username: &str) -> Value {
    json!({"id": id, "username": username, "name": format!("{username} name"), "state": "active"})
}

async fn mock_handler(
    State(mock): State<Arc<Mock>>,
    axum::extract::Path(rest): axum::extract::Path<String>,
    Query(paging): Query<Paging>,
    headers: HeaderMap,
) -> Response {
    let page = paging.page.unwrap_or(1);
    *mock.hits.lock().unwrap().entry(rest.clone()).or_default() += 1;
    if let Some(auth) = headers.get("authorization") {
        mock.auth_seen
            .lock()
            .unwrap()
            .push(auth.to_str().unwrap().to_owned());
    }
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer glpat-test") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let alice = user(11, "alice");
    let bob = user(12, "bob-gitlab");
    let carol = user(13, "carol");
    let dan = user(14, "dan");
    match rest.as_str() {
        "projects/team/app" => axum::Json(json!({
            "id": 7, "default_branch": "main",
            "http_url_to_repo": format!("http://127.0.0.1:{}/upstream.git", mock.git_port)
        }))
        .into_response(),
        "users/11" => {
            axum::Json(json!({"id": 11, "public_email": "alice@example.test"})).into_response()
        }
        "users/12" => {
            axum::Json(json!({"id": 12, "public_email": "bob@example.test"})).into_response()
        }
        "users/13" => StatusCode::NOT_FOUND.into_response(),
        "users/14" => {
            axum::Json(json!({"id": 14, "public_email": "dan@example.test"})).into_response()
        }
        "projects/team/app/labels" => paged(
            vec![
                json!({"id": 1, "name": "bug", "color": "#D9534F", "description": "Broken"}),
                json!({"id": 2, "name": "needs, triage", "color": "not-a-color"}),
                json!({"id": 3, "name": "feature", "color": "#5cb85c"}),
            ],
            page,
            2,
        ),
        "projects/team/app/milestones" => paged(
            vec![
                json!({"id": 31, "iid": 4, "title": "v1.0", "description": "First", "state": "closed",
                "start_date": "2020-01-01", "due_date": "2020-02-01",
                "created_at": "2020-01-01T10:00:00Z", "updated_at": "2020-02-01T10:00:00Z"}),
            ],
            page,
            100,
        ),
        "projects/team/app/issues" => {
            if page == 2 && mock.rate_limited.fetch_add(1, Ordering::SeqCst) == 0 {
                return (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "1")]).into_response();
            }
            paged(
                vec![
                    json!({"id": 101, "iid": 1, "title": "Crash on start",
                        "description": "Steps<script>alert(1)</script><img src=x onerror=alert(2)>",
                        "state": "closed", "confidential": true, "author": alice,
                        "assignees": [bob], "labels": ["bug", "needs, triage"], "milestone": {"id": 31},
                        "due_date": "2020-03-01", "closed_at": "2020-01-05T12:00:00Z",
                        "created_at": "2020-01-02T09:30:00Z", "updated_at": "2020-01-05T12:00:00Z"}),
                    json!({"id": 102, "iid": 2, "title": "Docs", "description": null, "state": "opened",
                        "author": carol, "assignees": [carol, dan], "labels": ["feature", "unknown"],
                        "created_at": "2021-06-01T00:00:00Z", "updated_at": "2021-06-02T00:00:00Z"}),
                ],
                page,
                1,
            )
        }
        "projects/team/app/issues/1/discussions" => paged(
            vec![
                json!({"id": "d1", "individual_note": false, "notes": [
                    {"id": 1, "body": "First reply", "author": bob, "system": false,
                        "created_at": "2020-01-03T00:00:00Z", "updated_at": "2020-01-03T00:00:00Z"},
                    {"id": 2, "body": "@alice ping", "author": carol, "system": false,
                        "created_at": "2020-01-04T00:00:00Z", "updated_at": "2020-01-04T00:00:00Z"}]}),
                json!({"id": "d2", "individual_note": true, "notes": [
                    {"id": 3, "body": "closed this", "author": alice, "system": true,
                        "created_at": "2020-01-05T12:00:00Z", "updated_at": "2020-01-05T12:00:00Z"}]}),
            ],
            page,
            100,
        ),
        "projects/team/app/issues/2/discussions" => {
            if mock.break_issue_two.load(Ordering::SeqCst) {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            paged(vec![], page, 100)
        }
        "projects/team/app/merge_requests" => paged(
            vec![
                json!({"id": 201, "iid": 5, "title": "Add feature", "description": "Implements it",
                    "state": "merged", "draft": false, "source_branch": "feature", "target_branch": "main",
                    "source_project_id": 7, "target_project_id": 7, "author": bob, "assignees": [alice],
                    "labels": ["feature"], "merge_commit_sha": mock.head,
                    "merged_at": "2020-04-01T00:00:00Z", "created_at": "2020-03-01T00:00:00Z",
                    "updated_at": "2020-04-01T00:00:00Z", "sha": mock.head,
                    "diff_refs": {"base_sha": mock.base, "head_sha": mock.head, "start_sha": mock.base}}),
                json!({"id": 202, "iid": 6, "title": "Lost", "state": "closed",
                    "source_branch": "gone", "target_branch": "main", "author": carol,
                    "created_at": "2020-03-01T00:00:00Z", "updated_at": "2020-03-02T00:00:00Z",
                    "diff_refs": {"base_sha": mock.base, "head_sha": "1111111111111111111111111111111111111111",
                        "start_sha": mock.base}}),
                json!({"id": 203, "iid": 7, "title": "From a fork", "state": "opened",
                    "source_branch": "x", "target_branch": "main", "source_project_id": 99, "target_project_id": 7,
                    "author": carol, "created_at": "2020-03-01T00:00:00Z", "updated_at": "2020-03-02T00:00:00Z",
                    "diff_refs": {"base_sha": mock.base, "head_sha": mock.head, "start_sha": mock.base}}),
            ],
            page,
            100,
        ),
        "projects/team/app/merge_requests/5/discussions" => paged(
            vec![json!({"id": "m1", "individual_note": true, "notes": [
                {"id": 9, "body": "LGTM", "author": alice, "system": false,
                    "created_at": "2020-03-02T00:00:00Z", "updated_at": "2020-03-02T00:00:00Z"}]})],
            page,
            100,
        ),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// An upstream repository, its Git server and the API mock: (mock, API port, Git server).
async fn gitlab_source(
    temp: &std::path::Path,
    break_issue_two: bool,
) -> (Arc<Mock>, u16, GitHttpServer) {
    let up = upstream(temp);
    let base = commit(&up, None, "base");
    let head = commit(&up, Some(&base), "feature");
    git(&up, &["update-ref", "refs/heads/main", &base]);
    git(&up, &["update-ref", "refs/merge-requests/5/head", &head]);
    let git_server = GitHttpServer::start(
        temp.into(),
        Mode::Serve {
            auth: Some("oauth2:glpat-test".into()),
        },
    );
    let front = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_port = front.local_addr().unwrap().port();
    let mock = Arc::new(Mock {
        git_port: api_port,
        head,
        base,
        break_issue_two: break_issue_two.into(),
        ..Default::default()
    });
    let app = Router::new()
        .route("/api/v4/{*rest}", get(mock_handler))
        .with_state(mock.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // One origin for the API and the repository, as on a real instance: each connection
    // goes to the server its first request is for.
    let git_port = git_server.port;
    tokio::spawn(async move {
        while let Ok((mut client, _)) = front.accept().await {
            tokio::spawn(async move {
                let mut start = [0; 9];
                while client.peek(&mut start).await.is_ok_and(|n| 0 < n && n < 9) {
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
                let port = if &start == b"GET /api/" {
                    api
                } else {
                    git_port
                };
                let mut server = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            });
        }
    });
    (mock, api_port, git_server)
}

/// Starts a GitLab import of the mock into a fresh group: (owner, project, client, the
/// storage guard).
async fn start_gitlab_import(
    pool: &PgPool,
    temp: &std::path::Path,
    api_port: u16,
    git_port: u16,
    first_id: i64,
) -> (
    TestSession,
    i64,
    SafeClient,
    crate::refs::storage::TestStorage,
) {
    next_project_id(pool, first_id).await;
    let (owner, namespace) = group(pool).await;
    let entries = vec![
        format!("127.0.0.1:{api_port}"),
        format!("127.0.0.1:{git_port}"),
    ];
    allow(pool, owner.user_id, &entries).await;
    let body = json!({"source": "gitlab", "url": format!("http://127.0.0.1:{api_port}"),
        "source_project": "team/app", "password": "glpat-test",
        "name": "App", "path": "app", "namespace_id": namespace, "visibility": "private"});
    let (status, created) = send(pool, "POST", "/projects/import", Some(&owner), body).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let project = created["project"]["id"].as_i64().unwrap();
    let storage = crate::refs::storage::test_storage(project, &temp.join("repos"));
    (owner, project, test_client(&entries), storage)
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn gitlab_import_maps_users_and_resumes(pool: PgPool) {
    crate::identity::tests::master_key();
    let temp = tempfile::tempdir().unwrap();
    let (mock, api_port, git_server) = gitlab_source(temp.path(), true).await;
    let (head, base) = (mock.head.clone(), mock.base.clone());

    // Local users whose email or username matches the source: a non-admin importer never
    // maps to them (IMP-1), so everything is attributed to the importer.
    sqlx::query!("INSERT INTO users(username,email,name,state,email_verified_at) VALUES('alice','alice@example.test','Alice','active',now())")
        .execute(&pool).await.unwrap();
    sqlx::query!("INSERT INTO users(username,email,name,state,email_verified_at) VALUES('robert','bob@example.test','Bob','active',now())")
        .execute(&pool).await.unwrap();
    let (owner, project, client, _storage) =
        start_gitlab_import(&pool, temp.path(), api_port, git_server.port, 95661).await;

    // First run: everything up to issue 2, whose comments keep failing.
    let import = run_once(&pool, &client).await.unwrap();
    let row = sqlx::query!("SELECT status,stage,error,run_at>now() AS \"later!\",credentials_enc IS NOT NULL AS \"sealed!\" FROM imports WHERE id=$1", import)
        .fetch_one(&pool).await.unwrap();
    assert_eq!(
        (row.status.as_str(), row.stage.as_str()),
        ("started", "issues")
    );
    assert_eq!(
        row.error.as_deref(),
        Some("the source is unavailable or rate limited")
    );
    assert!(row.later && row.sealed);
    assert!(mock.rate_limited.load(Ordering::SeqCst) >= 1);
    // A crash leaves a stale lease; the import resumes from its stage without duplicates.
    mock.break_issue_two.store(false, Ordering::SeqCst);
    sqlx::query!("UPDATE imports SET run_at=now(),status='started',locked_until=now()-interval '1 minute' WHERE id=$1", import)
        .execute(&pool).await.unwrap();
    assert_eq!(run_once(&pool, &client).await, Some(import));
    let (_, state) = send(
        &pool,
        "GET",
        &format!("/projects/{project}/import"),
        Some(&owner),
        Value::Null,
    )
    .await;
    assert_eq!(state["import_status"], "finished", "{state}");
    let stats = &state["stats"];
    assert_eq!(
        (stats["labels"].clone(), stats["milestones"].clone()),
        (json!(3), json!(1))
    );
    assert_eq!(
        (stats["issues"].clone(), stats["merge_requests"].clone()),
        (json!(2), json!(1))
    );
    assert_eq!(stats["skipped_merge_requests"], 2);
    assert_eq!(stats["notes"], 3);
    let leftovers = sqlx::query!(
        "SELECT credentials_enc IS NULL AS \"gone!\" FROM imports WHERE id=$1",
        import
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        leftovers.gone,
        "credentials are deleted when the import ends"
    );
    assert!(
        mock.auth_seen
            .lock()
            .unwrap()
            .iter()
            .all(|a| a == "Bearer glpat-test")
    );
    // Labels: commas removed, colors normalized.
    let labels: Vec<(String, String)> = sqlx::query!(
        "SELECT title,color FROM labels WHERE project_id=$1 ORDER BY id",
        project
    )
    .fetch_all(&pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.title, r.color))
    .collect();
    assert_eq!(
        labels,
        vec![
            ("bug".into(), "#d9534f".into()),
            ("needs  triage".into(), "#6699cc".into()),
            ("feature".into(), "#5cb85c".into()),
        ]
    );
    // Issue 1: number, state, timestamps, confidentiality, people, labels, milestone.
    let issue = sqlx::query!(
        r#"SELECT i.id,i.state,i.confidential,i.author_id,utc_time(i.created_at) AS "created!",
        utc_time(i.closed_at) AS closed,i.due_date::text AS due,
        (SELECT title FROM milestones m WHERE m.id=i.milestone_id) AS milestone,
        (SELECT array_agg(user_id) FROM issue_assignees a WHERE a.issue_id=i.id) AS assignees,
        (SELECT count(*) FROM labels_links l WHERE l.target_type='issue' AND l.target_id=i.id) AS "labels!"
        FROM issues i WHERE i.project_id=$1 AND i.iid=1"#,
        project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (issue.state.as_str(), issue.confidential, issue.author_id),
        ("closed", true, owner.user_id)
    );
    assert!(
        issue.created.starts_with("2020-01-02T09:30:00"),
        "{}",
        issue.created
    );
    assert!(issue.closed.unwrap().starts_with("2020-01-05T12:00:00"));
    assert_eq!(issue.due.as_deref(), Some("2020-03-01"));
    assert_eq!(issue.milestone.as_deref(), Some("v1.0"));
    assert_eq!(issue.assignees, None, "a non-admin import assigns nobody");
    assert_eq!(issue.labels, 2);
    let notes: Vec<(i64, String)> = sqlx::query!(
        "SELECT n.author_id,n.body_md FROM notes n JOIN discussions d ON d.id=n.discussion_id
        WHERE d.noteable_type='issue' AND d.noteable_id=$1 ORDER BY n.id",
        issue.id
    )
    .fetch_all(&pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.author_id, r.body_md))
    .collect();
    assert_eq!(notes.len(), 2, "system notes are skipped");
    assert_eq!(
        notes[0],
        (
            owner.user_id,
            "First reply\n\n*Created by: `bob-gitlab` (imported from GitLab)*".into()
        )
    );
    assert_eq!(notes[1].0, owner.user_id);
    assert!(
        notes[1]
            .1
            .ends_with("\n\n*Created by: `carol` (imported from GitLab)*")
    );
    // Issue 2 by an unknown user: attributed to the importer, number kept.
    let two = sqlx::query!(
        "SELECT author_id,description_md,state FROM issues WHERE project_id=$1 AND iid=2",
        project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (two.author_id, two.state.as_str()),
        (owner.user_id, "opened")
    );
    assert!(two.description_md.contains("`carol`"));
    // New issues continue after the imported numbers.
    let next = sqlx::query_scalar!(
        "SELECT last_value FROM internal_ids WHERE usage='issues' AND project_id=$1",
        project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(next, 2);
    // Imported Markdown is rendered by the sanitizing renderer.
    let (status, rendered) = send(
        &pool,
        "GET",
        &format!("/projects/{project}/issues/1"),
        Some(&owner),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let html = rendered["description_html"].as_str().unwrap();
    assert!(
        !html.contains("<script") && !html.contains("<img"),
        "{html}"
    );
    assert!(html.contains("&lt;script&gt;"), "{html}");
    // The merge request: merged, with its commits and one diff version.
    let mr = sqlx::query!(
        r#"SELECT m.id,m.state,m.author_id,m.head_sha,m.base_sha,utc_time(m.merged_at) AS merged,
        (SELECT commits_count FROM mr_versions v WHERE v.mr_id=m.id) AS "commits!"
        FROM merge_requests m WHERE m.project_id=$1 AND m.iid=5"#,
        project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((mr.state.as_str(), mr.author_id), ("merged", owner.user_id));
    assert_eq!((mr.head_sha, mr.base_sha), (head.clone(), base.clone()));
    assert!(mr.merged.unwrap().starts_with("2020-04-01"));
    assert_eq!(mr.commits, 1);
    let repo = crate::refs::storage::root(project).unwrap();
    assert_eq!(
        git(&repo, &["rev-parse", "refs/merge-requests/5/head"]),
        head
    );
    let entities = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM import_entities WHERE import_id=$1"#,
        import
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(entities, 3 + 1 + 2 + 1);
    // Issue 1's comments were fetched once: the resumed run skipped it.
    assert_eq!(
        mock.hits.lock().unwrap()["projects/team/app/issues/1/discussions"],
        1
    );
    // A non-admin import never looks source users up.
    assert!(
        !mock
            .hits
            .lock()
            .unwrap()
            .keys()
            .any(|k| k.starts_with("users/"))
    );
}

/// IMP-1/IMP-2: an administrator's import maps only by the source's public email against
/// a verified primary email, never by username; assignees must be project members; no
/// imported timestamp lies in the future.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn gitlab_import_maps_users_only_for_admins_by_verified_email(pool: PgPool) {
    crate::identity::tests::master_key();
    let temp = tempfile::tempdir().unwrap();
    let (mock, api_port, git_server) = gitlab_source(temp.path(), false).await;
    // alice: the source's public email matches, but it is not verified here.
    let alice = sqlx::query_scalar!("INSERT INTO users(username,email,name,state) VALUES('alice','alice@example.test','Alice','active') RETURNING id")
        .fetch_one(&pool).await.unwrap();
    // bob: verified email match, and a Reporter of the target group.
    let bob = sqlx::query_scalar!("INSERT INTO users(username,email,name,state,email_verified_at) VALUES('robert','bob@example.test','Bob','active',now()) RETURNING id")
        .fetch_one(&pool).await.unwrap();
    // carol: the same username as the source, but no email match.
    let carol = sqlx::query_scalar!("INSERT INTO users(username,email,name,state,email_verified_at) VALUES('carol','carol@local.test','Carol','active',now()) RETURNING id")
        .fetch_one(&pool).await.unwrap();
    // dan: verified email match, but not a member of the target project.
    let dan = sqlx::query_scalar!("INSERT INTO users(username,email,name,state,email_verified_at) VALUES('dan','dan@example.test','Dan','active',now()) RETURNING id")
        .fetch_one(&pool).await.unwrap();
    let (owner, project, client, _storage) =
        start_gitlab_import(&pool, temp.path(), api_port, git_server.port, 95771).await;
    sqlx::query!("UPDATE users SET is_admin=true WHERE id=$1", owner.user_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!(
        "INSERT INTO members(user_id,source_type,source_id,access_level)
        SELECT $1,'group',g.id,20 FROM groups g JOIN projects p ON p.namespace_id=g.namespace_id WHERE p.id=$2",
        bob,
        project
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(run_once(&pool, &client).await.is_some());
    let issues: Vec<(i64, i64, Option<Vec<i64>>, String)> = sqlx::query!(
        r#"SELECT i.iid,i.author_id,i.description_md,
        (SELECT array_agg(user_id ORDER BY user_id) FROM issue_assignees a WHERE a.issue_id=i.id) AS assignees
        FROM issues i WHERE i.project_id=$1 ORDER BY i.iid"#,
        project
    )
    .fetch_all(&pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.iid, r.author_id, r.assignees, r.description_md))
    .collect();
    assert_eq!(issues.len(), 2);
    // Issue 1: by alice (unverified: not mapped), assigned to bob (mapped, a member).
    assert_eq!(issues[0].1, owner.user_id);
    assert_ne!(issues[0].1, alice);
    assert!(
        issues[0]
            .3
            .ends_with("*Created by: `alice` (imported from GitLab)*")
    );
    assert_eq!(issues[0].2, Some(vec![bob]));
    // Issue 2: by carol (username only: not mapped), assigned to carol and dan (dan is
    // mapped but not a member, so nobody is assigned).
    assert_eq!(issues[1].1, owner.user_id);
    assert_ne!(issues[1].1, carol);
    assert_eq!(issues[1].2, None);
    assert!(
        !issues
            .iter()
            .any(|i| i.2.iter().flatten().any(|u| *u == dan))
    );
    // The merge request by bob is his; its assignee alice is not mapped.
    let mr = sqlx::query!(
        r#"SELECT m.author_id,(SELECT count(*) FROM mr_assignees a WHERE a.mr_id=m.id) AS "assignees!"
        FROM merge_requests m WHERE m.project_id=$1 AND m.iid=5"#,
        project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((mr.author_id, mr.assignees), (bob, 0));
    // bob's note keeps no attribution; carol's carries one.
    let notes: Vec<(i64, String)> = sqlx::query!(
        "SELECT n.author_id,n.body_md FROM notes n JOIN discussions d ON d.id=n.discussion_id
        JOIN issues i ON i.id=d.noteable_id AND d.noteable_type='issue'
        WHERE i.project_id=$1 AND i.iid=1 ORDER BY n.id",
        project
    )
    .fetch_all(&pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.author_id, r.body_md))
    .collect();
    assert_eq!(notes[0], (bob, "First reply".into()));
    assert_eq!(notes[1].0, owner.user_id);
    // Only the source users' profiles were read, never a local lookup by username.
    assert!(mock.hits.lock().unwrap().contains_key("users/12"));
}

/// A source API cannot send the clone and its credentials to another port.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn gitlab_import_refuses_a_repository_on_another_port(pool: PgPool) {
    crate::identity::tests::master_key();
    let temp = tempfile::tempdir().unwrap();
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other_port = other.local_addr().unwrap().port();
    let mock = Arc::new(Mock {
        git_port: other_port,
        ..Default::default()
    });
    let app = Router::new()
        .route("/api/v4/{*rest}", get(mock_handler))
        .with_state(mock);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (owner, project, client, _storage) =
        start_gitlab_import(&pool, temp.path(), api_port, other_port, 95681).await;
    run_once(&pool, &client).await.unwrap();
    let (_, state) = send(
        &pool,
        "GET",
        &format!("/projects/{project}/import"),
        Some(&owner),
        Value::Null,
    )
    .await;
    assert_eq!(state["import_status"], "failed");
    assert_eq!(
        state["import_error"],
        "the source repository is on another host or port"
    );
    let contacted =
        tokio::time::timeout(std::time::Duration::from_millis(50), other.accept()).await;
    assert!(contacted.is_err(), "the other port was contacted");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn gitlab_import_fails_cleanly_on_bad_credentials(pool: PgPool) {
    crate::identity::tests::master_key();
    let temp = tempfile::tempdir().unwrap();
    let mock = Arc::new(Mock::default());
    let app = Router::new()
        .route("/api/v4/{*rest}", get(mock_handler))
        .with_state(mock);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    next_project_id(&pool, 95671).await;
    let (owner, namespace) = group(&pool).await;
    let entries = vec![format!("127.0.0.1:{api_port}")];
    allow(&pool, owner.user_id, &entries).await;
    let body = json!({"source": "gitlab", "url": format!("http://127.0.0.1:{api_port}"),
        "source_project": "team/app", "password": "wrong",
        "name": "App", "path": "app", "namespace_id": namespace, "visibility": "private"});
    let (_, created) = send(&pool, "POST", "/projects/import", Some(&owner), body).await;
    let project = created["project"]["id"].as_i64().unwrap();
    let _storage = crate::refs::storage::test_storage(project, &temp.path().join("repos"));
    run_once(&pool, &test_client(&entries)).await.unwrap();
    let (_, state) = send(
        &pool,
        "GET",
        &format!("/projects/{project}/import"),
        Some(&owner),
        Value::Null,
    )
    .await;
    assert_eq!(state["import_status"], "failed");
    assert_eq!(
        state["import_error"],
        "authentication with the source failed"
    );
    let sealed = sqlx::query_scalar!(
        r#"SELECT credentials_enc IS NOT NULL AS "s!" FROM imports WHERE project_id=$1"#,
        project
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!sealed);
}

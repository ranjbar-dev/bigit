//! Search against a real Postgres, real repositories and a real index: the leak matrix
//! (who sees which project, issue, merge request, file and user), the Postgres re-check
//! of a stale index, incremental code indexing on push, the schema version rebuild and
//! abusive queries.
use super::*;
use crate::identity::tests::{TestSession, signed_in};
use crate::refs::storage;
use crate::webhooks::tests::{call, commit, fixture, git, issue};
use axum::body::{Body, to_bytes};
use axum::http::Request;
use bigit_core::refs::ZERO;
use bigit_db::namespaces as ns;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn find(
    pool: &PgPool,
    index: &SearchIndex,
    s: Option<&TestSession>,
    query: &str,
) -> (u16, Value) {
    let mut builder = Request::builder()
        .method("GET")
        .uri(format!("/api/v1/search?{query}"))
        .header("origin", bigit_mail::origin());
    if let Some(s) = s {
        builder = builder
            .header("cookie", &s.cookie)
            .header("x-csrf-token", &s.csrf);
    }
    let response = crate::routes::app()
        .layer(Extension(index.clone()))
        .layer(Extension(pool.clone()))
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Ids (or `project_id:path` for files) of one result list, sorted.
async fn ids(
    pool: &PgPool,
    index: &SearchIndex,
    s: &TestSession,
    scope: &str,
    q: &str,
) -> Vec<String> {
    let (status, body) = find(pool, index, Some(s), &format!("scope={scope}&search={q}")).await;
    assert_eq!(status, 200, "{scope} {q}: {body}");
    let list = if scope == "code" { "blobs" } else { scope };
    let mut out: Vec<String> = body[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| match list {
            "blobs" => format!("{}:{}", v["project_id"], v["path"].as_str().unwrap()),
            _ => v["id"].to_string(),
        })
        .collect();
    out.sort();
    out
}

async fn drain_all(pool: &PgPool, index: &SearchIndex) {
    for _ in 0..100 {
        if drain(pool, index).await.unwrap() == 0 {
            return;
        }
    }
    panic!("search queue did not drain");
}

/// Another project `<group>/app` with its own repository holding `files`.
async fn project(
    pool: &PgPool,
    id: i64,
    owner: i64,
    group: &str,
    visibility: &str,
    files: &[(&str, &str)],
) -> (storage::TestStorage, tempfile::TempDir) {
    sqlx::query!(
        "SELECT setval(pg_get_serial_sequence('projects','id'),$1,false)",
        id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let g = ns::create_group(pool, owner, None, group.into(), group)
        .await
        .unwrap();
    let p = ns::create_project(pool, owner, g, "App".into(), "app", visibility.into())
        .await
        .unwrap();
    assert_eq!(p.id, id);
    let tmp = tempfile::tempdir().unwrap();
    let guard = storage::test_storage(id, tmp.path());
    let root = storage::root(id).unwrap();
    let head = commit(&root, &[], files, "Initial");
    git(&root, &["update-ref", "refs/heads/main", &head]);
    (guard, tmp)
}

async fn merge_request(pool: &PgPool, project: i64, author: i64, title: &str) -> i64 {
    sqlx::query_scalar!(
        "INSERT INTO merge_requests(project_id,iid,title,author_id,source_project_id,source_branch,target_branch,head_sha,base_sha)
        VALUES($1,(SELECT coalesce(max(iid),0)+1 FROM merge_requests WHERE project_id=$1),$2,$3,$1,'feature','main',$4,$4)
        RETURNING id",
        project,
        title,
        author,
        "b".repeat(40)
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

fn s(ids: &[i64]) -> Vec<String> {
    let mut v: Vec<String> = ids.iter().map(i64::to_string).collect();
    v.sort();
    v
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn search_respects_access_everywhere(pool: PgPool) {
    let f = fixture(&pool, 97401, "find").await;
    let stranger = signed_in(&pool, false, false).await;
    let _internal = project(
        &pool,
        97402,
        stranger.user_id,
        "open",
        "internal",
        &[("lib/needle.rs", "pub fn needle() {}\n")],
    )
    .await;
    let _hidden = project(
        &pool,
        97403,
        stranger.user_id,
        "hidden",
        "private",
        &[("needle.txt", "needle in a hidden haystack\n")],
    )
    .await;
    // Code of the fixture project.
    let second = commit(
        &f.root,
        &[&f.head],
        &[
            ("README.md", "# App\n"),
            ("src/main.rs", "fn main() {}\n"),
            ("src/needle.rs", "fn find_needle() {}\n// haystack needle\n"),
        ],
        "Add needle",
    );
    git(&f.root, &["update-ref", "refs/heads/main", &second]);
    let open = issue(&pool, f.id, f.reporter.user_id, "needle open", false).await;
    let assigned = issue(&pool, f.id, f.owner.user_id, "needle assigned secret", true).await;
    sqlx::query!(
        "INSERT INTO issue_assignees(issue_id,user_id) VALUES($1,$2)",
        assigned,
        f.guest.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let secret = issue(&pool, f.id, f.owner.user_id, "needle secret", true).await;
    let internal_issue = issue(&pool, 97402, stranger.user_id, "needle internal", false).await;
    let hidden_issue = issue(&pool, 97403, stranger.user_id, "needle hidden", false).await;
    let mr = merge_request(&pool, f.id, f.owner.user_id, "needle mr").await;
    let internal_mr = merge_request(&pool, 97402, stranger.user_id, "needle internal mr").await;
    merge_request(&pool, 97403, stranger.user_id, "needle hidden mr").await;

    let dir = tempfile::tempdir().unwrap();
    let index = open_at(&pool, dir.path().to_owned()).await.unwrap();
    drain_all(&pool, &index).await;

    let p = &f.outsider;
    let (g, r) = (&f.guest, &f.reporter);
    // Projects: internal ones for everyone signed in, private ones for members.
    assert_eq!(ids(&pool, &index, p, "projects", "app").await, s(&[97402]));
    assert_eq!(
        ids(&pool, &index, g, "projects", "app").await,
        s(&[97401, 97402])
    );
    assert_eq!(
        ids(&pool, &index, &stranger, "projects", "app").await,
        s(&[97402, 97403])
    );
    // Issues: confidential ones for Reporter+, the author and assignees.
    assert_eq!(
        ids(&pool, &index, p, "issues", "needle").await,
        s(&[internal_issue])
    );
    assert_eq!(
        ids(&pool, &index, g, "issues", "needle").await,
        s(&[open, assigned, internal_issue])
    );
    assert_eq!(
        ids(&pool, &index, r, "issues", "needle").await,
        s(&[open, assigned, secret, internal_issue])
    );
    assert_eq!(
        ids(&pool, &index, &stranger, "issues", "needle").await,
        s(&[internal_issue, hidden_issue])
    );
    // Merge requests and code: Reporter+, or any signed-in user of an internal project.
    assert_eq!(
        ids(&pool, &index, p, "merge_requests", "needle").await,
        s(&[internal_mr])
    );
    assert_eq!(
        ids(&pool, &index, g, "merge_requests", "needle").await,
        s(&[internal_mr])
    );
    assert_eq!(
        ids(&pool, &index, r, "merge_requests", "needle").await,
        s(&[mr, internal_mr])
    );
    assert_eq!(
        ids(&pool, &index, p, "code", "needle").await,
        vec!["97402:lib/needle.rs"]
    );
    assert_eq!(
        ids(&pool, &index, g, "code", "needle").await,
        vec!["97402:lib/needle.rs"]
    );
    assert_eq!(
        ids(&pool, &index, r, "code", "needle").await,
        vec!["97401:src/needle.rs", "97402:lib/needle.rs"]
    );
    // Users: active accounts only.
    let username = sqlx::query_scalar!(
        r#"SELECT username::text AS "u!" FROM users WHERE id=$1"#,
        stranger.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        ids(&pool, &index, p, "users", &username).await,
        s(&[stranger.user_id])
    );
    sqlx::query!(
        "UPDATE users SET state='blocked' WHERE id=$1",
        stranger.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    // Postgres re-checks the page before the index catches up ...
    assert!(ids(&pool, &index, p, "users", &username).await.is_empty());
    drain_all(&pool, &index).await;
    assert!(ids(&pool, &index, p, "users", &username).await.is_empty());
    sqlx::query!(
        "UPDATE users SET state='active' WHERE id=$1",
        stranger.user_id
    )
    .execute(&pool)
    .await
    .unwrap();

    // A stale index never leaks: Postgres re-checks every page.
    sqlx::query!("UPDATE issues SET confidential=true WHERE id=$1", open)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!("UPDATE projects SET visibility='private' WHERE id=97402")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        ids(&pool, &index, g, "issues", "needle").await,
        s(&[assigned])
    );
    assert!(ids(&pool, &index, p, "issues", "needle").await.is_empty());
    assert!(
        ids(&pool, &index, p, "merge_requests", "needle")
            .await
            .is_empty()
    );
    assert!(ids(&pool, &index, p, "code", "needle").await.is_empty());
    assert!(ids(&pool, &index, p, "projects", "app").await.is_empty());
    // Membership changes apply at once (grants are read per query).
    sqlx::query!("DELETE FROM members WHERE user_id=$1", f.reporter.user_id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(ids(&pool, &index, r, "issues", "needle").await.is_empty());
    assert!(ids(&pool, &index, r, "code", "needle").await.is_empty());
    // After indexing, the same answers come from the index itself.
    drain_all(&pool, &index).await;
    assert_eq!(
        ids(&pool, &index, g, "issues", "needle").await,
        s(&[assigned])
    );
    assert!(ids(&pool, &index, p, "code", "needle").await.is_empty());

    // Scope filters: hidden projects and groups are 404.
    let (status, _) = find(
        &pool,
        &index,
        Some(p),
        "scope=issues&search=needle&project_id=97403",
    )
    .await;
    assert_eq!(status, 404);
    let (status, _) = find(
        &pool,
        &index,
        Some(p),
        "scope=issues&search=needle&group_id=hidden",
    )
    .await;
    assert_eq!(status, 404);
    let (status, body) = find(
        &pool,
        &index,
        Some(g),
        "scope=issues&search=needle&project_id=find%2Fapp",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["issues"].as_array().unwrap().len(), 1);
    let (status, body) = find(
        &pool,
        &index,
        Some(&stranger),
        &format!("scope=issues&search=needle&group_id={}", f.group_id),
    )
    .await;
    assert_eq!(
        (status, body["issues"].as_array().map(Vec::len)),
        (404, None)
    );
    let (status, body) = find(
        &pool,
        &index,
        Some(&stranger),
        "scope=issues&search=needle&group_id=open",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["issues"][0]["id"], internal_issue);
    assert_eq!(
        body["issues"][0]["web_url"],
        format!("{}/open/app/-/issues/1", bigit_mail::origin())
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn code_is_indexed_incrementally_and_highlighted(pool: PgPool) {
    let f = fixture(&pool, 97404, "code").await;
    let dir = tempfile::tempdir().unwrap();
    let index = open_at(&pool, dir.path().to_owned()).await.unwrap();
    drain_all(&pool, &index).await;
    let r = &f.reporter;
    assert_eq!(
        ids(&pool, &index, r, "code", "main").await,
        vec!["97404:src/main.rs"]
    );
    let state = db::code_state(&pool, f.id).await.unwrap().unwrap();
    assert_eq!(state.indexed_sha.as_deref(), Some(f.head.as_str()));
    assert_eq!(state.files, 2);
    // A push to the default branch re-indexes only what changed.
    let big = "x".repeat(2 * 1024 * 1024);
    let next = commit(
        &f.root,
        &[&f.head],
        &[
            (
                "src/main.rs",
                "use std::io;\n\nfn main() {\n    parseConfig();\n}\n",
            ),
            ("src/lib.rs", "pub fn parse_config() {}\n"),
            ("node_modules/x/index.js", "parseConfig()\n"),
            ("big.txt", &big),
            ("bin.dat", "parse\0config"),
        ],
        "Change",
    );
    git(&f.root, &["update-ref", "refs/heads/main", &next]);
    let input = bigit_server::repository::HookInput {
        project_id: f.id,
        user_id: f.developer.user_id,
        updates: vec![bigit_server::repository::RefUpdate {
            old_sha: f.head.clone(),
            new_sha: next.clone(),
            ref_name: "refs/heads/main".into(),
        }],
        push_options: Vec::new(),
    };
    pushed(&pool, &input).await;
    // Pushes to other branches do nothing.
    let other = bigit_server::repository::HookInput {
        updates: vec![bigit_server::repository::RefUpdate {
            old_sha: ZERO.into(),
            new_sha: next.clone(),
            ref_name: "refs/heads/feature".into(),
        }],
        ..input.clone()
    };
    pushed(&pool, &other).await;
    assert_eq!(
        sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM search_queue WHERE kind='code'"#)
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    drain_all(&pool, &index).await;
    assert_eq!(
        ids(&pool, &index, r, "code", "config").await,
        vec!["97404:src/lib.rs", "97404:src/main.rs"]
    );
    // README.md was removed by the push.
    assert!(ids(&pool, &index, r, "code", "app").await.is_empty());
    assert_eq!(
        db::code_state(&pool, f.id)
            .await
            .unwrap()
            .unwrap()
            .indexed_sha
            .as_deref(),
        Some(next.as_str())
    );
    // Snippets carry line numbers and UTF-16 highlight ranges.
    let (_, body) = find(&pool, &index, Some(r), "scope=blobs&search=parseconfig").await;
    let blob = &body["blobs"][0];
    assert_eq!(blob["path"], "src/main.rs");
    assert_eq!(blob["ref"], "main");
    assert_eq!(blob["filename"], "main.rs");
    assert_eq!(blob["startline"], 3);
    assert_eq!(
        blob["lines"][1],
        json!({"number": 4, "text": "    parseConfig();", "highlights": [[4, 15]]})
    );
    assert_eq!(
        blob["web_url"],
        format!("{}/code/app/-/blob/main/src/main.rs", bigit_mail::origin())
    );
    // Filters.
    assert_eq!(
        ids(&pool, &index, r, "code", "config%20filename%3Alib.rs").await,
        vec!["97404:src/lib.rs"]
    );
    assert_eq!(
        ids(&pool, &index, r, "code", "config%20-path%3Asrc%2Flib.rs").await,
        vec!["97404:src/main.rs"]
    );
    // Changing the default branch rebuilds the project's code.
    sqlx::query!(
        "UPDATE projects SET default_branch='feature' WHERE id=$1",
        f.id
    )
    .execute(&pool)
    .await
    .unwrap();
    git(&f.root, &["update-ref", "refs/heads/feature", &f.head]);
    drain_all(&pool, &index).await;
    assert_eq!(
        ids(&pool, &index, r, "code", "app").await,
        vec!["97404:README.md"]
    );
    assert!(ids(&pool, &index, r, "code", "config").await.is_empty());

    // A schema version change wipes the index and rebuilds it from the database.
    drop(index);
    std::fs::write(dir.path().join("VERSION"), "0").unwrap();
    let index = open_at(&pool, dir.path().to_owned()).await.unwrap();
    assert!(ids(&pool, &index, r, "code", "app").await.is_empty());
    drain_all(&pool, &index).await;
    assert_eq!(
        ids(&pool, &index, r, "code", "app").await,
        vec!["97404:README.md"]
    );
    // The admin command queues the same rebuild.
    assert!(db::request_reindex(&pool, Some(f.id)).await.unwrap());
    drain_all(&pool, &index).await;
    assert_eq!(ids(&pool, &index, r, "projects", "app").await, s(&[f.id]));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn abusive_queries_are_refused(pool: PgPool) {
    let f = fixture(&pool, 97405, "abuse").await;
    let dir = tempfile::tempdir().unwrap();
    let index = open_at(&pool, dir.path().to_owned()).await.unwrap();
    let u = Some(&f.outsider);
    let long = "a%20".repeat(130);
    for q in [
        "scope=issues&search=nee*".to_owned(),
        "scope=issues&search=n%3Fe".to_owned(),
        "scope=issues&search=".to_owned(),
        "scope=issues&search=%21%21%21".to_owned(),
        format!("scope=issues&search={long}"),
        format!("scope=issues&search={}", "a%20".repeat(40)),
        "scope=wiki&search=x".to_owned(),
        "scope=issues&search=x&page=0".to_owned(),
        "scope=issues&search=x&per_page=101".to_owned(),
        "scope=issues&search=x&per_page=0".to_owned(),
        "scope=issues&search=x&page=60&per_page=20".to_owned(),
        "scope=code&search=x%20path%3A..%2Fetc".to_owned(),
        "scope=issues&search=x&regex=1".to_owned(),
    ] {
        assert_eq!(find(&pool, &index, u, &q).await.0, 400, "{q}");
    }
    // Anonymous: 404 (as every API route for hidden things); no index: 503.
    assert_eq!(
        find(&pool, &index, None, "scope=issues&search=x").await.0,
        404
    );
    assert_eq!(
        call(
            &pool,
            "GET",
            "/search?scope=issues&search=x",
            u,
            Value::Null
        )
        .await
        .0,
        503
    );
    // The deepest page is still served, with no next page.
    let (status, body) = find(
        &pool,
        &index,
        u,
        "scope=issues&search=x&page=50&per_page=20",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["next_page"], Value::Null);
    assert_eq!(body["scope"], "issues");
    // `code` is an alias of `blobs`.
    let (_, body) = find(&pool, &index, u, "scope=code&search=x").await;
    assert_eq!(body["scope"], "blobs");
}

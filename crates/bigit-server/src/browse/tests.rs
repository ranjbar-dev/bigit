use super::*;
use crate::{authorization_tests::request, identity::tests::signed_in};
use axum::body::to_bytes;
use bigit_db::{PgPool, namespaces as db};
use serde_json::Value;

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn private_reads_require_reporter_and_serve_real_objects(pool: PgPool) {
    sqlx::query!("SELECT setval(pg_get_serial_sequence('projects','id'),99003,false)")
        .fetch_one(&pool)
        .await
        .unwrap();
    let owner = signed_in(&pool, false, true).await;
    let reporter = signed_in(&pool, false, false).await;
    let guest = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    let team = db::create_group(&pool, owner.user_id, None, "Team".into(), "team")
        .await
        .unwrap();
    let id = db::create_project(
        &pool,
        owner.user_id,
        team,
        "App".into(),
        "app",
        "private".into(),
    )
    .await
    .unwrap()
    .id;
    for (user, level) in [(&guest, 10), (&reporter, 20)] {
        db::add_member(&pool, owner.user_id, "project", id, user.user_id, level)
            .await
            .unwrap()
            .unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let _guard = storage::test_storage(id, dir.path());
    let root = repo::initialize(
        dir.path(),
        id,
        Some(&repo::Seed {
            name: "App".into(),
            username: "Developer".into(),
            email: "dev@example.test".into(),
            gitignore: Some("Rust".into()),
            license: Some("MIT".into()),
            readme: true,
        }),
    )
    .unwrap();
    let sha = Reader::open(&root)
        .unwrap()
        .resolve("main")
        .unwrap()
        .to_string();
    let base = format!("/projects/{id}/repository");
    for path in [
        "tree",
        "tree/commits",
        "summary",
        "files/README.md",
        "files/README.md/raw",
        "commits",
        "blame/README.md",
        &format!("commits/{sha}"),
        &format!("commits/{sha}/signature"),
        &format!("commits/{sha}/diff"),
        "compare?from=main&to=main",
        "archive.zip",
        "archive.tar.gz",
        "checksums",
        "languages",
    ] {
        let url = if path == "languages" {
            format!("/projects/{id}/languages")
        } else {
            format!("{base}/{path}")
        };
        for session in [None, Some(&outsider), Some(&guest)] {
            assert_eq!(
                request(&pool, "GET", &url, session, None, Value::Null)
                    .await
                    .status(),
                404,
                "{path}"
            );
        }
        let response = request(&pool, "GET", &url, Some(&reporter), None, Value::Null).await;
        assert_eq!(response.status(), 200, "{path}");
        if path.starts_with("archive") || path == "checksums" || path.ends_with("/raw") {
            // BR-1: downloads carry the same sandboxing headers as uploads.
            let h = response.headers();
            assert_eq!(h["content-security-policy"], "default-src 'none'; sandbox");
            assert_eq!(h["x-content-type-options"], "nosniff");
            assert_eq!(h["cross-origin-resource-policy"], "same-origin");
            assert_eq!(h["content-type"], "application/octet-stream");
            let name = if path.ends_with("/raw") {
                "README.md"
            } else if path.ends_with(".zip") {
                "repository.zip"
            } else if path == "checksums" {
                "SHA256SUMS"
            } else {
                "repository.tar.gz"
            };
            assert!(
                h["content-disposition"]
                    .to_str()
                    .unwrap()
                    .starts_with(&format!("attachment; filename=\"{name}\"")),
                "{path}"
            );
        }
        let bytes = to_bytes(response.into_body(), 1_048_576).await.unwrap();
        match path {
            "archive.zip" => assert!(bytes.starts_with(b"PK")),
            "archive.tar.gz" => assert!(bytes.starts_with(&[31, 139])),
            "checksums" => {
                let text = std::str::from_utf8(&bytes).unwrap();
                assert_eq!(text.lines().count(), 3);
                let readme = bigit_git::checksum::sha256(b"# App\n");
                assert!(text.contains(&format!("{readme}  README.md\n")));
            }
            "files/README.md/raw" => assert_eq!(&bytes[..], b"# App\n"),
            _ => {
                let value: Value = serde_json::from_slice(&bytes).unwrap();
                match path {
                    "tree" => assert_eq!(value.as_array().unwrap().len(), 3),
                    "tree/commits" => {
                        assert_eq!(value.as_array().unwrap().len(), 3);
                        assert!(
                            value
                                .as_array()
                                .unwrap()
                                .iter()
                                .all(|e| e["commit_id"] == sha)
                        );
                        assert_eq!(value[2]["path"], "README.md");
                    }
                    "summary" => {
                        assert_eq!(value["commit_count"], 1);
                        assert_eq!(value["branch_count"], 1);
                        assert_eq!(value["tag_count"], 0);
                        assert!(value["repository_size"].is_u64());
                        assert_eq!(value["readme"], "README.md");
                        assert_eq!(value["license"], "LICENSE");
                        assert!(value["changelog"].is_null() && value["ci_config"].is_null());
                        assert!(value["created_at"].as_str().unwrap().ends_with('Z'));
                    }
                    "files/README.md" => {
                        let html = value["rendered_html"].as_str().unwrap();
                        assert!(html.contains("</a>App</h1>"), "{html}");
                        assert_eq!(
                            value["sha256"],
                            bigit_git::checksum::sha256(b"# App\n").as_str()
                        );
                    }
                    "blame/README.md" => assert_eq!(value[0]["lines"][0], "# App"),
                    "commits" => assert_eq!(value[0]["id"], sha),
                    _ if path.ends_with("/diff") => assert_eq!(value.as_array().unwrap().len(), 3),
                    _ if path.ends_with("/signature") => assert_eq!(value["status"], "unverified"),
                    _ => assert!(!value.is_null()),
                }
            }
        }
    }
    // A stored file that no longer matches its object ID is reported, never hashed.
    let blob = read::bounded(
        repo::command(&root).args(["rev-parse", "main:README.md"]),
        100,
    )
    .unwrap();
    let other = read::bounded(
        repo::command(&root).args(["rev-parse", "main:LICENSE"]),
        100,
    )
    .unwrap();
    let object = |id: &[u8]| {
        let id = std::str::from_utf8(id).unwrap().trim();
        root.join("objects").join(&id[..2]).join(&id[2..])
    };
    std::fs::remove_file(object(&blob)).unwrap();
    std::fs::copy(object(&other), object(&blob)).unwrap();
    let url = format!("{base}/checksums");
    let response = request(&pool, "GET", &url, Some(&reporter), None, Value::Null).await;
    assert_eq!(response.status(), 422);
    let first = request(
        &pool,
        "GET",
        &format!("{base}/tree?per_page=1"),
        Some(&owner),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(first.headers()["x-next-cursor"], "1");
    let page = |query: &str| {
        let url = format!("{base}/tree/commits?{query}");
        let (pool, owner) = (&pool, &owner);
        async move { request(pool, "GET", &url, Some(owner), None, Value::Null).await }
    };
    assert_eq!(page("per_page=1").await.headers()["x-next-cursor"], "1");
    assert!(
        !page("cursor=1")
            .await
            .headers()
            .contains_key("x-next-cursor")
    );
    assert_eq!(page("per_page=26").await.status(), 400);
    assert_eq!(page("path=..%2Fx").await.status(), 400);
    assert_eq!(page("ref=nope").await.status(), 404);
    for unsafe_path in ["..%2Fconfig", "%2Fetc%2Fpasswd", "a%5C..%5Cb"] {
        assert_eq!(
            request(
                &pool,
                "GET",
                &format!("{base}/files/{unsafe_path}"),
                Some(&owner),
                None,
                Value::Null
            )
            .await
            .status(),
            400
        );
    }
}

/// Internal projects: any signed-in user reads code, branches and tags; anonymous callers
/// are hidden (404) everywhere, including raw files and archives.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn internal_code_is_hidden_from_anonymous_callers(pool: PgPool) {
    sqlx::query!("SELECT setval(pg_get_serial_sequence('projects','id'),99013,false)")
        .fetch_one(&pool)
        .await
        .unwrap();
    let owner = signed_in(&pool, false, true).await;
    let signed = signed_in(&pool, false, false).await;
    let team = db::create_group(&pool, owner.user_id, None, "Team".into(), "team")
        .await
        .unwrap();
    let id = db::create_project(
        &pool,
        owner.user_id,
        team,
        "App".into(),
        "app",
        "internal".into(),
    )
    .await
    .unwrap()
    .id;
    let dir = tempfile::tempdir().unwrap();
    let _guard = storage::test_storage(id, dir.path());
    repo::initialize(
        dir.path(),
        id,
        Some(&repo::Seed {
            name: "App".into(),
            username: "Developer".into(),
            email: "dev@example.test".into(),
            gitignore: None,
            license: None,
            readme: true,
        }),
    )
    .unwrap();
    let base = format!("/projects/{id}/repository");
    for path in [
        "tree",
        "tree/commits",
        "summary",
        "files/README.md",
        "files/README.md/raw",
        "commits",
        "archive.zip",
        "checksums",
        "branches",
        "tags",
    ] {
        let url = format!("{base}/{path}");
        assert_eq!(
            request(&pool, "GET", &url, None, None, Value::Null)
                .await
                .status(),
            404,
            "anonymous {path}"
        );
        assert_eq!(
            request(&pool, "GET", &url, Some(&signed), None, Value::Null)
                .await
                .status(),
            200,
            "signed in {path}"
        );
    }
}

async fn json_of(
    pool: &PgPool,
    url: &str,
    session: Option<&crate::identity::tests::TestSession>,
) -> Value {
    let response = request(pool, "GET", url, session, None, Value::Null).await;
    assert_eq!(response.status(), 200, "{url}");
    serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
}

/// Commit authors resolve to accounts through verified addresses only, in one batch, never
/// for anonymous viewers and never exposing an address the commit did not already show.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn commit_authors_resolve_to_accounts_by_verified_email(pool: PgPool) {
    sqlx::query!("SELECT setval(pg_get_serial_sequence('projects','id'),99023,false)")
        .fetch_one(&pool)
        .await
        .unwrap();
    let owner = signed_in(&pool, false, true).await;
    let author = signed_in(&pool, false, false).await;
    let viewer = signed_in(&pool, false, false).await;
    let team = db::create_group(&pool, owner.user_id, None, "Team".into(), "team")
        .await
        .unwrap();
    let id = db::create_project(
        &pool,
        owner.user_id,
        team,
        "App".into(),
        "app",
        "internal".into(),
    )
    .await
    .unwrap()
    .id;
    let dir = tempfile::tempdir().unwrap();
    let _guard = storage::test_storage(id, dir.path());
    let root = repo::initialize(
        dir.path(),
        id,
        Some(&repo::Seed {
            name: "App".into(),
            username: "Developer".into(),
            email: "Dev@Example.test".into(),
            gitignore: None,
            license: None,
            readme: true,
        }),
    )
    .unwrap();
    let sha = Reader::open(&root)
        .unwrap()
        .resolve("main")
        .unwrap()
        .to_string();
    let base = format!("/projects/{id}/repository");
    let list = format!("{base}/commits");
    let primary = sqlx::query_scalar!(
        r#"SELECT email::text AS "email!" FROM users WHERE id=$1"#,
        author.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    // No account owns the address yet.
    assert_eq!(
        json_of(&pool, &list, Some(&viewer)).await[0]["author_user"],
        Value::Null
    );
    // An unverified secondary address does not claim the commits.
    sqlx::query!(
        "INSERT INTO user_emails(user_id,email) VALUES($1,'dev@example.test')",
        author.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        json_of(&pool, &list, Some(&viewer)).await[0]["author_user"],
        Value::Null
    );
    // Verified (matched case-insensitively): every commit view names the account.
    sqlx::query!("UPDATE user_emails SET verified_at=now() WHERE email='dev@example.test'")
        .execute(&pool)
        .await
        .unwrap();
    for url in [
        list.clone(),
        format!("{base}/commits/{sha}"),
        format!("{base}/blame/README.md"),
    ] {
        let body = json_of(&pool, &url, Some(&viewer)).await;
        let commit = if url.contains("/blame/") {
            body[0]["commit"].clone()
        } else if body.is_array() {
            body[0].clone()
        } else {
            body.clone()
        };
        for field in ["author_user", "committer_user"] {
            assert_eq!(commit[field]["id"], author.user_id, "{url} {field}");
            assert_eq!(
                commit[field]
                    .as_object()
                    .unwrap()
                    .keys()
                    .collect::<Vec<_>>(),
                ["avatar_path", "id", "is_bot", "name", "username"],
                "{url}: no address or private field"
            );
        }
        // The account's own primary address never leaks through the match.
        assert!(!body.to_string().contains(&primary), "{url}");
    }
    // Anonymous callers never get matches (they cannot reach code here, but the resolver
    // refuses them on its own as well).
    let found = crate::commit_users::resolve(&pool, 0, ["dev@example.test"])
        .await
        .unwrap();
    assert!(found.get("dev@example.test").is_none());
    let found = crate::commit_users::resolve(&pool, viewer.user_id, ["DEV@example.TEST"])
        .await
        .unwrap();
    assert_eq!(found.get("dev@example.test").unwrap().id, author.user_id);
    // Blocked accounts are not shown.
    sqlx::query!(
        "UPDATE users SET state='blocked' WHERE id=$1",
        author.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        json_of(&pool, &list, Some(&viewer)).await[0]["author_user"],
        Value::Null
    );
}

/// A README reaches the repository's other files: relative links open their pages, images
/// load from the raw endpoint with an image type, remote ones through the image proxy.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn markdown_files_link_to_the_repository(pool: PgPool) {
    sqlx::query!("SELECT setval(pg_get_serial_sequence('projects','id'),99033,false)")
        .fetch_one(&pool)
        .await
        .unwrap();
    let owner = signed_in(&pool, false, true).await;
    let team = db::create_group(&pool, owner.user_id, None, "Team".into(), "team")
        .await
        .unwrap();
    let id = db::create_project(
        &pool,
        owner.user_id,
        team,
        "App".into(),
        "app",
        "private".into(),
    )
    .await
    .unwrap()
    .id;
    let dir = tempfile::tempdir().unwrap();
    let _guard = storage::test_storage(id, dir.path());
    let root = repo::initialize(dir.path(), id, None).unwrap();
    let readme = "<p align=\"center\"><img src=\"art/logo.svg\" width=\"40\"></p>\n\n\
        [guide](docs/guide.md) [docs](docs) ![b](https://x.test/b.svg)";
    let sha = crate::webhooks::tests::commit(
        &root,
        &[],
        &[
            ("README.md", readme),
            ("docs/guide.md", "# Guide"),
            (
                "art/logo.svg",
                "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            ),
        ],
        "Add files",
    );
    let status = repo::command(&root)
        .args(["update-ref", "refs/heads/main", &sha])
        .status()
        .unwrap();
    assert!(status.success());
    let base = format!("/projects/{id}/repository/files");
    let file = json_of(&pool, &format!("{base}/README.md"), Some(&owner)).await;
    let html = file["rendered_html"].as_str().unwrap();
    let logo = format!("/api/v1/projects/{id}/repository/files/art%2Flogo.svg/raw?ref=main");
    for part in [
        r#"<p align="center"><img"#,
        &format!("src=\"{logo}\""),
        r#"href="/team/app/-/blob/main/docs/guide.md""#,
        r#"href="/team/app/-/tree/main/docs""#,
        r#"src="/api/v1/markdown/image?url=https%3A%2F%2Fx.test%2Fb.svg""#,
    ] {
        assert!(html.contains(part), "{part}: {html}");
    }
    let url = logo.strip_prefix("/api/v1").unwrap();
    let image = request(&pool, "GET", url, Some(&owner), None, Value::Null).await;
    let h = image.headers();
    assert_eq!(h["content-type"], "image/svg+xml");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert!(
        h["content-security-policy"]
            .to_str()
            .unwrap()
            .ends_with("sandbox")
    );
    assert!(
        h["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    let hidden = request(&pool, "GET", url, None, None, Value::Null).await;
    assert_eq!(hidden.status(), 404);
}

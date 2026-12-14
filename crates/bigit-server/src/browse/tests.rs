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
        if path.starts_with("archive") || path.ends_with("/raw") {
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
            "files/README.md/raw" => assert_eq!(&bytes[..], b"# App\n"),
            _ => {
                let value: Value = serde_json::from_slice(&bytes).unwrap();
                match path {
                    "tree" => assert_eq!(value.as_array().unwrap().len(), 3),
                    "files/README.md" => assert_eq!(value["rendered_html"], "<h1>App</h1>\n"),
                    "blame/README.md" => assert_eq!(value[0]["lines"][0], "# App"),
                    "commits" => assert_eq!(value[0]["id"], sha),
                    _ if path.ends_with("/diff") => assert_eq!(value.as_array().unwrap().len(), 3),
                    _ if path.ends_with("/signature") => assert_eq!(value["status"], "unverified"),
                    _ => assert!(!value.is_null()),
                }
            }
        }
    }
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
        "files/README.md",
        "files/README.md/raw",
        "commits",
        "archive.zip",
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

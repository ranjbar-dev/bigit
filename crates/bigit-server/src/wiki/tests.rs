//! Wikis: authorization matrix for every endpoint, page CRUD with optimistic concurrency,
//! rename, history and diff, hostile slugs, inert rendering, attachments and the
//! disabled wiki.
use crate::authorization_tests::request;
use crate::issues::tests::{call, ok};
use crate::repository_edit::tests::seeded;
use axum::body::to_bytes;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn wiki_matrix_crud_history_and_conflicts(pool: PgPool) {
    let (w, _tmp, _guard) = seeded(&pool, 77_301).await;
    let wikis = format!("{}/wikis", w.base);
    // An empty wiki lists nothing; readers are Guest+.
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "GET", &wikis, s, Value::Null).await.0, 404);
    }
    assert_eq!(
        ok(&pool, "GET", &wikis, &w.guest, Value::Null).await,
        json!([])
    );
    let input = json!({"title":"home","content":"Welcome. See [[docs/How to]] and [setup](docs/Setup.md)."});
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "POST", &wikis, s, input.clone()).await.0, 404);
    }
    for s in [&w.guest, &w.reporter] {
        assert_eq!(
            call(&pool, "POST", &wikis, Some(s), input.clone()).await.0,
            403
        );
    }
    let home = ok(&pool, "POST", &wikis, &w.developer, input.clone()).await;
    assert_eq!(home["slug"], "home");
    let html = home["rendered_html"].as_str().unwrap();
    assert!(
        html.contains(r#"href="/team/app/-/wikis/docs/How-to""#),
        "{html}"
    );
    assert!(
        html.contains(r#"href="/team/app/-/wikis/docs/Setup""#),
        "{html}"
    );
    assert_eq!(
        call(&pool, "POST", &wikis, Some(&w.developer), input)
            .await
            .0,
        409,
        "exists"
    );
    let page = ok(
        &pool,
        "POST",
        &wikis,
        &w.developer,
        json!({"title":"docs/How to","content":"# Steps\n\nGo [[../home]].\n"}),
    )
    .await;
    assert_eq!(page["slug"], "docs/How-to");
    assert_eq!(page["title"], "How to");
    assert!(
        page["rendered_html"]
            .as_str()
            .unwrap()
            .contains(r#"href="/team/app/-/wikis/home""#)
    );
    let listed = ok(&pool, "GET", &wikis, &w.guest, Value::Null).await;
    let slugs: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs, ["docs/How-to", "home"]);
    let one = format!("{wikis}/docs%2FHow-to");
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "GET", &one, s, Value::Null).await.0, 404);
    }
    let shown = ok(&pool, "GET", &one, &w.guest, Value::Null).await;
    assert_eq!(shown["content"], "# Steps\n\nGo [[../home]].\n");
    assert_eq!(shown["rendered_html"], Value::Null);
    let first = shown["last_commit_sha"].as_str().unwrap().to_owned();
    // Update with the loaded version; a second editor holding the old version conflicts.
    let edit = json!({"content":"# Steps\n\nv2\n","last_commit_sha":first});
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "PUT", &one, s, edit.clone()).await.0, 404);
    }
    assert_eq!(
        call(&pool, "PUT", &one, Some(&w.reporter), edit.clone())
            .await
            .0,
        403
    );
    let updated = ok(&pool, "PUT", &one, &w.developer, edit.clone()).await;
    assert_ne!(updated["last_commit_sha"], first.as_str());
    assert_eq!(
        call(&pool, "PUT", &one, Some(&w.maintainer), edit).await.0,
        409
    );
    // Older versions stay readable.
    let old = ok(
        &pool,
        "GET",
        &format!("{one}?version={first}"),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(old["content"], "# Steps\n\nGo [[../home]].\n");
    // History and diff.
    let history = format!("{one}/history");
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "GET", &history, s, Value::Null).await.0, 404);
    }
    let commits = ok(&pool, "GET", &history, &w.guest, Value::Null).await;
    assert_eq!(commits.as_array().unwrap().len(), 2);
    assert_eq!(commits[0]["title"], "Update page: docs/How-to");
    let page1 = ok(
        &pool,
        "GET",
        &format!("{history}?per_page=1"),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(page1.as_array().unwrap().len(), 1);
    let diff_path = format!("{one}/diff?from={first}");
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "GET", &diff_path, s, Value::Null).await.0, 404);
    }
    let diff = ok(&pool, "GET", &diff_path, &w.guest, Value::Null).await;
    let text = diff["diff"].as_str().unwrap();
    assert!(
        text.contains("-Go [[../home]].") && text.contains("+v2"),
        "{text}"
    );
    assert_eq!(
        call(
            &pool,
            "GET",
            &format!("{one}/diff?from=zz"),
            Some(&w.guest),
            Value::Null
        )
        .await
        .0,
        400
    );
    // Rename through the title.
    let renamed = ok(
        &pool,
        "PUT",
        &one,
        &w.developer,
        json!({"title":"guides/Install"}),
    )
    .await;
    assert_eq!(renamed["slug"], "guides/Install");
    assert_eq!(renamed["content"], "# Steps\n\nv2\n");
    assert_eq!(
        call(&pool, "GET", &one, Some(&w.guest), Value::Null)
            .await
            .0,
        404
    );
    let (status, _) = call(
        &pool,
        "PUT",
        &format!("{wikis}/guides%2FInstall"),
        Some(&w.developer),
        json!({"title":"home"}),
    )
    .await;
    assert_eq!(status, 409, "target exists");
    // Delete.
    let gone = format!("{wikis}/guides%2FInstall");
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "DELETE", &gone, s, Value::Null).await.0, 404);
    }
    assert_eq!(
        call(&pool, "DELETE", &gone, Some(&w.reporter), Value::Null)
            .await
            .0,
        403
    );
    assert_eq!(
        call(&pool, "DELETE", &gone, Some(&w.developer), Value::Null)
            .await
            .0,
        204
    );
    assert_eq!(
        call(&pool, "DELETE", &gone, Some(&w.developer), Value::Null)
            .await
            .0,
        404
    );
    // Commits are authored by the caller.
    let commits = ok(
        &pool,
        "GET",
        &format!("{wikis}/home/history"),
        &w.guest,
        Value::Null,
    )
    .await;
    let name: String =
        sqlx::query_scalar!("SELECT name FROM users WHERE id=$1", w.developer.user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(commits[0]["author_name"], name.as_str());
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn hostile_slugs_inert_rendering_and_disabled_wikis(pool: PgPool) {
    let (w, _tmp, _guard) = seeded(&pool, 77_302).await;
    let wikis = format!("{}/wikis", w.base);
    for title in [
        "../escape",
        "a/../../b",
        ".git/config",
        "uploads/x",
        "a\\b",
        "x.md",
        "  ",
        "a:b",
        "%2e%2e",
    ] {
        let (status, _) = call(
            &pool,
            "POST",
            &wikis,
            Some(&w.developer),
            json!({"title":title,"content":"x"}),
        )
        .await;
        assert_eq!(status, 400, "{title}");
    }
    for slug in [
        "..%2Fescape",
        ".git%2Fconfig",
        "uploads%2Fx",
        "a%5Cb",
        "%2E%2E",
        "home.md",
    ] {
        assert_eq!(
            call(
                &pool,
                "GET",
                &format!("{wikis}/{slug}"),
                Some(&w.owner),
                Value::Null
            )
            .await
            .0,
            404,
            "{slug}"
        );
    }
    let (status, _) = call(
        &pool,
        "POST",
        &wikis,
        Some(&w.developer),
        json!({"title":"x","content":"x","format":"asciidoc"}),
    )
    .await;
    assert_eq!(status, 400);
    let page = ok(
        &pool,
        "POST",
        &wikis,
        &w.developer,
        json!({"title":"xss","content":"[[javascript:alert(1)]] [[x|javascript:alert(2)]] <script>alert(3)</script> <img src=x onerror=alert(4)> [y](javascript:alert(5))"}),
    )
    .await;
    let html = page["rendered_html"].as_str().unwrap();
    assert!(!html.contains("href=\"javascript"), "{html}");
    assert!(!html.contains("<script"), "{html}");
    assert!(!html.contains("<img"), "{html}");
    // Disabled wikis are hidden from everyone.
    sqlx::query!(
        "UPDATE projects SET wiki_enabled=false WHERE id=$1",
        w.project_id
    )
    .execute(&pool)
    .await
    .unwrap();
    for (method, path) in [
        ("GET", wikis.clone()),
        ("GET", format!("{wikis}/xss")),
        ("POST", wikis.clone()),
    ] {
        assert_eq!(
            call(
                &pool,
                method,
                &path,
                Some(&w.owner),
                json!({"title":"a","content":"b"})
            )
            .await
            .0,
            404
        );
    }
}

async fn raw_upload(
    pool: &PgPool,
    path: &str,
    s: &crate::identity::tests::TestSession,
    bytes: &[u8],
) -> (StatusCode, Value) {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let response = crate::routes::app()
        .layer(axum::Extension(pool.clone()))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1{path}"))
                .header("origin", bigit_mail::origin())
                .header("cookie", &s.cookie)
                .header("x-csrf-token", &s.csrf)
                .header("content-type", "application/octet-stream")
                .body(Body::from(bytes.to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn attachments_are_committed_and_served_safely(pool: PgPool) {
    let (w, _tmp, _guard) = seeded(&pool, 77_303).await;
    let attach = format!("{}/wikis/attachments?filename=shot.png", w.base);
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";
    // Anonymous callers and outsiders are hidden; Guests and Reporters cannot attach.
    assert_eq!(call(&pool, "POST", &attach, None, Value::Null).await.0, 404);
    assert_eq!(raw_upload(&pool, &attach, &w.outsider, png).await.0, 404);
    assert_eq!(raw_upload(&pool, &attach, &w.guest, png).await.0, 403);
    assert_eq!(raw_upload(&pool, &attach, &w.reporter, png).await.0, 403);
    let (status, uploaded) = raw_upload(&pool, &attach, &w.developer, png).await;
    assert_eq!(status, 200, "{uploaded}");
    let url = uploaded["link"]["url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with("uploads/") && url.ends_with("/shot.png"),
        "{url}"
    );
    assert!(
        uploaded["link"]["markdown"]
            .as_str()
            .unwrap()
            .starts_with("![")
    );
    // A page embedding it renders the image from the wiki's files.
    let page = ok(
        &pool,
        "POST",
        &format!("{}/wikis", w.base),
        &w.developer,
        json!({"title":"pics","content":format!("![shot]({url})")}),
    )
    .await;
    let served = format!("/api/v1/projects/{}/wikis/{url}", w.project_id);
    assert!(
        page["rendered_html"]
            .as_str()
            .unwrap()
            .contains(&format!("src=\"{served}\""))
    );
    let path = format!("{}/wikis/{url}", w.base);
    for s in [None, Some(&w.outsider)] {
        assert_eq!(
            request(&pool, "GET", &path, s, None, Value::Null)
                .await
                .status(),
            404
        );
    }
    let response = request(&pool, "GET", &path, Some(&w.guest), None, Value::Null).await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    // HTML is never served as HTML.
    let attach_html = format!("{}/wikis/attachments?filename=evil.html", w.base);
    let (status, uploaded) = raw_upload(
        &pool,
        &attach_html,
        &w.developer,
        b"<html><script>alert(1)</script>",
    )
    .await;
    assert_eq!(status, 200);
    let path = format!(
        "{}/wikis/{}",
        w.base,
        uploaded["link"]["url"].as_str().unwrap()
    );
    let response = request(&pool, "GET", &path, Some(&w.guest), None, Value::Null).await;
    assert_eq!(response.status(), 200);
    assert_ne!(response.headers()["content-type"], "text/html");
    assert!(
        response.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    // Empty uploads and unknown files.
    assert_eq!(raw_upload(&pool, &attach, &w.developer, b"").await.0, 400);
    let missing = format!(
        "{}/wikis/uploads/0123456789abcdef0123456789abcdef/none.png",
        w.base
    );
    assert_eq!(
        request(&pool, "GET", &missing, Some(&w.guest), None, Value::Null)
            .await
            .status(),
        404
    );
}

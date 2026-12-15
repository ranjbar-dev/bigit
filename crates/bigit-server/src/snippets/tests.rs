//! Snippets: authorization and visibility matrix, multi-file versioning, caps and raw
//! headers.
use crate::authorization_tests::request;
use crate::identity::tests::signed_in;
use crate::issues::tests::{call, ok, world};
use crate::refs::storage;
use bigit_db::namespaces as ns;
use serde_json::{Value, json};
use sqlx::PgPool;

/// Snippet ids start at `first`; repositories for `count` ids live in a temporary root.
async fn snippet_storage(
    pool: &PgPool,
    first: i64,
    count: i64,
) -> (tempfile::TempDir, Vec<storage::TestStorage>) {
    sqlx::query!(
        "SELECT setval(pg_get_serial_sequence('snippets','id'),$1,false)",
        first
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let guards = (first..first + count)
        .map(|id| storage::test_storage(-id, tmp.path()))
        .collect();
    (tmp, guards)
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn personal_snippets_visibility_versions_and_raw(pool: PgPool) {
    let (_tmp, _guards) = snippet_storage(&pool, 88_001, 6).await;
    let author = signed_in(&pool, false, false).await;
    let other = signed_in(&pool, false, false).await;
    let input = json!({"title":"Notes","description":"**hi**","files":[
        {"file_path":"a.txt","content":"one\n"},{"file_path":"page.html","content":"<script>alert(1)</script>"}]});
    assert_eq!(
        call(&pool, "POST", "/snippets", None, input.clone())
            .await
            .0,
        404
    );
    let created = ok(&pool, "POST", "/snippets", &author, input).await;
    let id = created["id"].as_i64().unwrap();
    assert_eq!(id, 88_001);
    assert_eq!(created["visibility"], "private");
    assert_eq!(created["files"].as_array().unwrap().len(), 2);
    assert_eq!(created["repository_path"], "/snippets/88001.git");
    // Clone URLs come from the configured external URL and SSH host, not the request.
    assert_eq!(
        created["http_url_to_repo"],
        format!("{}/snippets/88001.git", bigit_mail::origin())
    );
    let ssh = created["ssh_url_to_repo"].as_str().unwrap();
    assert!(
        ssh.starts_with("git@") || ssh.starts_with("ssh://git@"),
        "{ssh}"
    );
    assert!(ssh.ends_with("snippets/88001.git"), "{ssh}");
    assert!(
        created["description_html"]
            .as_str()
            .unwrap()
            .contains("<strong>hi</strong>")
    );
    let path = format!("/snippets/{id}");
    // Private: only the author.
    for s in [None, Some(&other)] {
        assert_eq!(call(&pool, "GET", &path, s, Value::Null).await.0, 404);
        assert_eq!(
            call(&pool, "PUT", &path, s, json!({"title":"x"})).await.0,
            404
        );
        assert_eq!(call(&pool, "DELETE", &path, s, Value::Null).await.0, 404);
    }
    // Internal: every signed-in user reads, only the author writes.
    ok(
        &pool,
        "PUT",
        &path,
        &author,
        json!({"visibility":"internal"}),
    )
    .await;
    assert_eq!(call(&pool, "GET", &path, None, Value::Null).await.0, 404);
    ok(&pool, "GET", &path, &other, Value::Null).await;
    assert_eq!(
        call(&pool, "PUT", &path, Some(&other), json!({"title":"x"}))
            .await
            .0,
        403
    );
    assert_eq!(
        call(&pool, "DELETE", &path, Some(&other), Value::Null)
            .await
            .0,
        403
    );
    let all = ok(&pool, "GET", "/snippets/all", &other, Value::Null).await;
    assert_eq!(all.as_array().unwrap().len(), 1);
    assert_eq!(
        ok(&pool, "GET", "/snippets", &other, Value::Null).await,
        json!([])
    );
    assert_eq!(
        ok(&pool, "GET", "/snippets", &author, Value::Null)
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Raw files: text is text/plain (HTML too), never sniffed.
    let raw = format!("{path}/files/main/page.html/raw");
    let response = request(&pool, "GET", &raw, Some(&other), None, Value::Null).await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.headers()["content-type"],
        "text/plain; charset=utf-8"
    );
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert!(
        response.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("sandbox")
    );
    assert_eq!(
        request(&pool, "GET", &raw, None, None, Value::Null)
            .await
            .status(),
        404
    );
    let first_head = created["head_sha"].as_str().unwrap().to_owned();
    // Multi-file update: update, move, delete and create in one version.
    let updated = ok(
        &pool,
        "PUT",
        &path,
        &author,
        json!({"files":[
            {"action":"update","file_path":"a.txt","content":"two\n"},
            {"action":"move","previous_path":"page.html","file_path":"page.txt"},
            {"action":"create","file_path":"bin.dat","content":"x\u{0}y"}
        ]}),
    )
    .await;
    let names: Vec<&str> = updated["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a.txt", "bin.dat", "page.txt"]);
    assert_ne!(updated["head_sha"], first_head.as_str());
    let body = |r: axum::response::Response| async move {
        axum::body::to_bytes(r.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec()
    };
    let now = request(
        &pool,
        "GET",
        &format!("{path}/files/main/a.txt/raw"),
        Some(&author),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(body(now).await, b"two\n");
    let then = request(
        &pool,
        "GET",
        &format!("{path}/files/{first_head}/a.txt/raw"),
        Some(&author),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(body(then).await, b"one\n");
    let binary = request(
        &pool,
        "GET",
        &format!("{path}/files/main/bin.dat/raw"),
        Some(&author),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(binary.headers()["content-type"], "application/octet-stream");
    assert!(
        binary.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    for bad in ["../a.txt", "dir%2Fa.txt", "missing.txt"] {
        let r = request(
            &pool,
            "GET",
            &format!("{path}/files/main/{bad}/raw"),
            Some(&author),
            None,
            Value::Null,
        )
        .await;
        assert_eq!(r.status(), 404, "{bad}");
    }
    let r = request(
        &pool,
        "GET",
        &format!("{path}/files/{}/a.txt/raw", "f".repeat(40)),
        Some(&author),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(r.status(), 404, "unknown commit");
    // Caps and invalid files.
    let eleven: Vec<Value> = (0..11)
        .map(|i| json!({"file_path":format!("f{i}"),"content":"x"}))
        .collect();
    for (bad, expected) in [
        (json!({"title":"t","files":eleven}), 400),
        (json!({"title":"t","files":[]}), 400),
        (
            json!({"title":"t","files":[{"file_path":"dir/x","content":"x"}]}),
            400,
        ),
        (
            json!({"title":"t","files":[{"file_path":"..","content":"x"}]}),
            400,
        ),
        (
            json!({"title":"t","files":[{"file_path":".git","content":"x"}]}),
            400,
        ),
        (
            json!({"title":"t","visibility":"public","files":[{"file_path":"x","content":"x"}]}),
            400,
        ),
        (
            json!({"title":"","files":[{"file_path":"x","content":"x"}]}),
            400,
        ),
        (
            json!({"title":"t","files":[{"file_path":"x","content":"y".repeat(1024 * 1024 + 1)}]}),
            413,
        ),
    ] {
        assert_eq!(
            call(&pool, "POST", "/snippets", Some(&author), bad).await.0,
            expected
        );
    }
    // Deleting every file is refused; nothing changes.
    let (status, _) = call(
        &pool,
        "PUT",
        &path,
        Some(&author),
        json!({"files":[{"action":"delete","file_path":"a.txt"},{"action":"delete","file_path":"bin.dat"},{"action":"delete","file_path":"page.txt"}]}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(
        call(&pool, "DELETE", &path, Some(&author), Value::Null)
            .await
            .0,
        204
    );
    assert_eq!(
        call(&pool, "GET", &path, Some(&author), Value::Null)
            .await
            .0,
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn project_snippet_matrix_and_visibility(pool: PgPool) {
    let (_tmp, _guards) = snippet_storage(&pool, 88_101, 4).await;
    let w = world(&pool).await;
    let snippets = format!("{}/snippets", w.base);
    let input = json!({"title":"Fix","files":[{"file_path":"fix.sh","content":"echo ok\n"}]});
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "GET", &snippets, s, Value::Null).await.0, 404);
        assert_eq!(
            call(&pool, "POST", &snippets, s, input.clone()).await.0,
            404
        );
    }
    assert_eq!(
        call(&pool, "POST", &snippets, Some(&w.guest), input.clone())
            .await
            .0,
        403
    );
    let created = ok(&pool, "POST", &snippets, &w.reporter, input.clone()).await;
    assert_eq!(created["project_id"], w.project_id);
    assert_eq!(
        created["repository_path"],
        format!("/team/app/snippets/{}.git", created["id"])
    );
    assert_eq!(
        created["http_url_to_repo"],
        format!(
            "{}/team/app/snippets/{}.git",
            bigit_mail::origin(),
            created["id"]
        )
    );
    assert!(
        created["ssh_url_to_repo"]
            .as_str()
            .unwrap()
            .ends_with(&format!("team/app/snippets/{}.git", created["id"]))
    );
    let one = format!("{snippets}/{}", created["id"]);
    ok(&pool, "GET", &snippets, &w.guest, Value::Null).await;
    ok(&pool, "GET", &one, &w.guest, Value::Null).await;
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "GET", &one, s, Value::Null).await.0, 404);
        assert_eq!(
            call(&pool, "PUT", &one, s, json!({"title":"x"})).await.0,
            404
        );
        assert_eq!(call(&pool, "DELETE", &one, s, Value::Null).await.0, 404);
    }
    // The personal route does not serve project snippets.
    assert_eq!(
        call(
            &pool,
            "GET",
            &format!("/snippets/{}", created["id"]),
            Some(&w.reporter),
            Value::Null
        )
        .await
        .0,
        404
    );
    let raw = format!("{one}/files/main/fix.sh/raw");
    assert_eq!(
        request(&pool, "GET", &raw, Some(&w.guest), None, Value::Null)
            .await
            .status(),
        200
    );
    for s in [None, Some(&w.outsider)] {
        assert_eq!(
            request(&pool, "GET", &raw, s, None, Value::Null)
                .await
                .status(),
            404
        );
    }
    // Guests cannot edit or delete someone else's snippet.
    assert_eq!(
        call(&pool, "PUT", &one, Some(&w.guest), json!({"title":"x"}))
            .await
            .0,
        403
    );
    assert_eq!(
        call(&pool, "DELETE", &one, Some(&w.guest), Value::Null)
            .await
            .0,
        403
    );
    // Another Developer may not edit; the author and Maintainers may.
    assert_eq!(
        call(&pool, "PUT", &one, Some(&w.developer), json!({"title":"x"}))
            .await
            .0,
        403
    );
    ok(
        &pool,
        "PUT",
        &one,
        &w.reporter,
        json!({"title":"By author"}),
    )
    .await;
    ok(
        &pool,
        "PUT",
        &one,
        &w.maintainer,
        json!({"title":"By maintainer"}),
    )
    .await;
    assert_eq!(
        call(&pool, "DELETE", &one, Some(&w.developer), Value::Null)
            .await
            .0,
        403
    );
    // Internal project: non-members read internal snippets only.
    sqlx::query!(
        "UPDATE projects SET visibility='internal' WHERE id=$1",
        w.project_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let internal = ok(
        &pool,
        "POST",
        &snippets,
        &w.reporter,
        json!({"title":"Shared","visibility":"internal","files":[{"file_path":"x","content":"x"}]}),
    )
    .await;
    let listed = ok(&pool, "GET", &snippets, &w.outsider, Value::Null).await;
    let ids: Vec<i64> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [internal["id"].as_i64().unwrap()]);
    assert_eq!(
        call(&pool, "GET", &one, Some(&w.outsider), Value::Null)
            .await
            .0,
        404
    );
    assert_eq!(
        call(&pool, "GET", &snippets, None, Value::Null).await.0,
        404
    );
    // A removed member loses access to their own project snippet.
    let leaver = signed_in(&pool, false, false).await;
    ns::add_member(
        &pool,
        w.owner.user_id,
        "project",
        w.project_id,
        leaver.user_id,
        20,
    )
    .await
    .unwrap()
    .unwrap();
    let theirs = ok(&pool, "POST", &snippets, &leaver, input).await;
    sqlx::query!(
        "DELETE FROM members WHERE source_type='project' AND source_id=$1 AND user_id=$2",
        w.project_id,
        leaver.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        call(
            &pool,
            "GET",
            &format!("{snippets}/{}", theirs["id"]),
            Some(&leaver),
            Value::Null
        )
        .await
        .0,
        404
    );
    // Disabled snippets hide everything.
    sqlx::query!(
        "UPDATE projects SET snippets_enabled=false WHERE id=$1",
        w.project_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        call(&pool, "GET", &snippets, Some(&w.owner), Value::Null)
            .await
            .0,
        404
    );
    assert_eq!(
        call(&pool, "DELETE", &one, Some(&w.owner), Value::Null)
            .await
            .0,
        404
    );
}

//! Templates: authorization per kind, .bigit over .gitlab, size and type filtering, and
//! cache invalidation by a new default-branch head.
use crate::issues::tests::{call, ok};
use crate::repository_edit::tests::seeded;
use serde_json::{Value, json};
use sqlx::PgPool;

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn templates_follow_the_default_branch(pool: PgPool) {
    let (w, _tmp, _guard) = seeded(&pool, 77_101).await;
    let issues = format!("{}/templates/issues", w.base);
    let mrs = format!("{}/templates/merge_requests", w.base);
    // No templates yet: empty lists.
    assert_eq!(
        ok(&pool, "GET", &issues, &w.guest, Value::Null).await,
        json!([])
    );
    let big = "x".repeat(70 * 1024);
    ok(
        &pool,
        "POST",
        &format!("{}/repository/commits", w.base),
        &w.developer,
        json!({"branch":"main","commit_message":"Templates","actions":[
            {"action":"create","file_path":".bigit/issue_templates/Bug.md","content":"## Bug (bigit)\n"},
            {"action":"create","file_path":".gitlab/issue_templates/Bug.md","content":"## Bug (gitlab)\n"},
            {"action":"create","file_path":".gitlab/issue_templates/feature.md","content":"## Feature\n"},
            {"action":"create","file_path":".gitlab/issue_templates/notes.txt","content":"ignored"},
            {"action":"create","file_path":".gitlab/issue_templates/huge.md","content":big},
            {"action":"create","file_path":".bigit/merge_request_templates/Default.md","content":"## Changes\n"}
        ]}),
    )
    .await;
    // Guests read issue templates; anonymous and outsiders get 404.
    for s in [None, Some(&w.outsider)] {
        assert_eq!(call(&pool, "GET", &issues, s, Value::Null).await.0, 404);
    }
    let listed = ok(&pool, "GET", &issues, &w.guest, Value::Null).await;
    assert_eq!(
        listed,
        json!([{"key":"Bug","name":"Bug"},{"key":"feature","name":"feature"}])
    );
    let bug = ok(
        &pool,
        "GET",
        &format!("{issues}/Bug"),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(bug["content"], "## Bug (bigit)\n");
    for missing in ["huge", "notes", "nope"] {
        assert_eq!(
            call(
                &pool,
                "GET",
                &format!("{issues}/{missing}"),
                Some(&w.guest),
                Value::Null
            )
            .await
            .0,
            404
        );
    }
    // Merge request templates need repository access (Reporter+ on a private project).
    assert_eq!(
        call(&pool, "GET", &mrs, Some(&w.guest), Value::Null)
            .await
            .0,
        404
    );
    let listed = ok(&pool, "GET", &mrs, &w.reporter, Value::Null).await;
    assert_eq!(listed, json!([{"key":"Default","name":"Default"}]));
    assert_eq!(
        call(
            &pool,
            "GET",
            &format!("{}/templates/other", w.base),
            Some(&w.owner),
            Value::Null
        )
        .await
        .0,
        404
    );
    // A new head is a new cache key.
    ok(
        &pool,
        "PUT",
        &format!(
            "{}/repository/files/.bigit%2Fissue_templates%2FBug.md",
            w.base
        ),
        &w.developer,
        json!({"branch":"main","commit_message":"Edit","content":"## Bug v2\n"}),
    )
    .await;
    let bug = ok(
        &pool,
        "GET",
        &format!("{issues}/Bug"),
        &w.guest,
        Value::Null,
    )
    .await;
    assert_eq!(bug["content"], "## Bug v2\n");
}

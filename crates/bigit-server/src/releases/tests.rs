//! Releases: authorization matrix, tag creation through the ref policy, protected tags,
//! links validation, milestones, ordering and the latest permalink.
use crate::issues::tests::{call, ok};
use crate::refs::storage;
use crate::repository_edit::tests::seeded;
use bigit_git::repo;
use serde_json::{Value, json};
use sqlx::PgPool;

fn tag_target(id: i64, tag: &str) -> Option<String> {
    let root = storage::root(id).unwrap();
    let out = repo::command(&root)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/tags/{tag}^{{commit}}"),
        ])
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn release_matrix_tags_links_and_milestones(pool: PgPool) {
    let (w, _tmp, _guard) = seeded(&pool, 77_201).await;
    let releases = format!("{}/releases", w.base);
    ok(
        &pool,
        "POST",
        &format!("{}/milestones", w.base),
        &w.owner,
        json!({"title":"v1.0"}),
    )
    .await;
    let input = json!({"tag_name":"v1.0","ref":"main","name":"First","description":"Fixes #1 **bold**",
        "milestones":["v1.0"],"assets":{"links":[{"name":"Binary","url":"https://example.test/app.tar","link_type":"package"}]}});
    // Hidden below repository access; Reporters may read but not write.
    for s in [None, Some(&w.outsider), Some(&w.guest)] {
        assert_eq!(
            call(&pool, "POST", &releases, s, input.clone()).await.0,
            404
        );
        assert_eq!(call(&pool, "GET", &releases, s, Value::Null).await.0, 404);
    }
    assert_eq!(
        call(&pool, "POST", &releases, Some(&w.reporter), input.clone())
            .await
            .0,
        403
    );
    let created = ok(&pool, "POST", &releases, &w.developer, input.clone()).await;
    assert_eq!(created["tag_name"], "v1.0");
    assert_eq!(created["author"]["id"], w.developer.user_id);
    assert_eq!(created["milestones"][0]["title"], "v1.0");
    assert_eq!(created["assets"]["count"], 3);
    assert_eq!(created["assets"]["links"][0]["link_type"], "package");
    assert!(
        created["assets"]["sources"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with("archive.zip?sha=v1.0")
    );
    assert!(
        created["description_html"]
            .as_str()
            .unwrap()
            .contains("<strong>bold</strong>")
    );
    // The tag was created like a pushed tag.
    assert_eq!(
        tag_target(w.project_id, "v1.0").unwrap(),
        created["commit_id"]
    );
    assert_eq!(
        call(&pool, "POST", &releases, Some(&w.developer), input)
            .await
            .0,
        409
    );
    let one = format!("{releases}/v1.0");
    ok(&pool, "GET", &one, &w.reporter, Value::Null).await;
    ok(&pool, "GET", &releases, &w.reporter, Value::Null).await;
    // Invalid input.
    for bad in [
        json!({"tag_name":"v2","ref":"nope"}),
        json!({"tag_name":"v2"}),
        json!({"tag_name":"bad..tag","ref":"main"}),
        json!({"tag_name":"v2","ref":"main","milestones":["missing"]}),
        json!({"tag_name":"v2","ref":"main","released_at":"yesterday"}),
        json!({"tag_name":"v2","ref":"main","assets":{"links":[{"name":"x","url":"javascript:alert(1)"}]}}),
        json!({"tag_name":"v2","ref":"main","assets":{"links":[{"name":"x","url":"https://user:pw@host/x"}]}}),
        json!({"tag_name":"v2","ref":"main","assets":{"links":[{"name":"x","url":"https://h/x","link_type":"evil"}]}}),
    ] {
        let (status, body) = call(&pool, "POST", &releases, Some(&w.developer), bad.clone()).await;
        assert_eq!(status, 400, "{bad} {body}");
    }
    assert!(tag_target(w.project_id, "v2").is_none());
    // Update, then links CRUD.
    for s in [None, Some(&w.outsider), Some(&w.guest)] {
        assert_eq!(
            call(&pool, "PUT", &one, s, json!({"name":"x"})).await.0,
            404
        );
    }
    assert_eq!(
        call(&pool, "PUT", &one, Some(&w.reporter), json!({"name":"x"}))
            .await
            .0,
        403
    );
    let updated = ok(
        &pool,
        "PUT",
        &one,
        &w.developer,
        json!({"name":"Renamed","milestones":[]}),
    )
    .await;
    assert_eq!(updated["name"], "Renamed");
    assert_eq!(updated["milestones"], json!([]));
    let links = format!("{one}/assets/links");
    let link_input = json!({"name":"Docs","url":"https://example.test/docs"});
    assert_eq!(
        call(&pool, "POST", &links, Some(&w.reporter), link_input.clone())
            .await
            .0,
        403
    );
    let link = ok(&pool, "POST", &links, &w.developer, link_input.clone()).await;
    assert_eq!(link["link_type"], "other");
    assert_eq!(
        call(&pool, "POST", &links, Some(&w.developer), link_input)
            .await
            .0,
        409
    );
    let link_path = format!("{links}/{}", link["id"]);
    let (status, _) = call(
        &pool,
        "PUT",
        &link_path,
        Some(&w.developer),
        json!({"name":"Binary"}),
    )
    .await;
    assert_eq!(status, 409, "names are unique per release");
    ok(
        &pool,
        "PUT",
        &link_path,
        &w.developer,
        json!({"link_type":"runbook"}),
    )
    .await;
    assert_eq!(
        ok(&pool, "GET", &links, &w.reporter, Value::Null)
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
    for s in [None, Some(&w.outsider), Some(&w.guest)] {
        assert_eq!(
            call(&pool, "DELETE", &link_path, s, Value::Null).await.0,
            404
        );
    }
    assert_eq!(
        call(&pool, "DELETE", &link_path, Some(&w.reporter), Value::Null)
            .await
            .0,
        403
    );
    assert_eq!(
        call(&pool, "DELETE", &link_path, Some(&w.developer), Value::Null)
            .await
            .0,
        204
    );
    assert_eq!(
        call(&pool, "DELETE", &link_path, Some(&w.developer), Value::Null)
            .await
            .0,
        404
    );
    // Ordering and the latest permalink skip upcoming releases.
    ok(
        &pool,
        "POST",
        &releases,
        &w.developer,
        json!({"tag_name":"v0.9","ref":"main","released_at":"2020-01-01T00:00:00Z"}),
    )
    .await;
    ok(
        &pool,
        "POST",
        &releases,
        &w.developer,
        json!({"tag_name":"v3.0","ref":"main","released_at":"2999-01-01T00:00:00Z"}),
    )
    .await;
    let all = ok(
        &pool,
        "GET",
        &format!("{releases}?per_page=2"),
        &w.reporter,
        Value::Null,
    )
    .await;
    let tags: Vec<&str> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["tag_name"].as_str().unwrap())
        .collect();
    assert_eq!(tags, ["v3.0", "v1.0"]);
    assert_eq!(all[0]["upcoming_release"], true);
    let latest = ok(
        &pool,
        "GET",
        &format!("{releases}/permalink/latest"),
        &w.reporter,
        Value::Null,
    )
    .await;
    assert_eq!(latest["tag_name"], "v1.0");
    // Delete keeps the tag.
    for s in [None, Some(&w.outsider), Some(&w.guest)] {
        assert_eq!(call(&pool, "DELETE", &one, s, Value::Null).await.0, 404);
    }
    assert_eq!(
        call(&pool, "DELETE", &one, Some(&w.reporter), Value::Null)
            .await
            .0,
        403
    );
    assert_eq!(
        call(&pool, "DELETE", &one, Some(&w.developer), Value::Null)
            .await
            .0,
        204
    );
    assert!(tag_target(w.project_id, "v1.0").is_some());
    assert_eq!(
        call(&pool, "GET", &one, Some(&w.reporter), Value::Null)
            .await
            .0,
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn protected_tags_need_their_access_level(pool: PgPool) {
    let (w, _tmp, _guard) = seeded(&pool, 77_202).await;
    ok(
        &pool,
        "POST",
        &format!("{}/protected_refs", w.base),
        &w.owner,
        json!({"kind":"tag","pattern":"v*","push_access_level":40,"merge_access_level":40,
               "allow_force_push":false,"allow_delete":false,"require_signed_commits":false,
               "required_approvals":0,"code_owner_approval":false}),
    )
    .await;
    let releases = format!("{}/releases", w.base);
    let input = json!({"tag_name":"v1","ref":"main"});
    assert_eq!(
        call(&pool, "POST", &releases, Some(&w.developer), input.clone())
            .await
            .0,
        403
    );
    assert!(tag_target(w.project_id, "v1").is_none());
    ok(&pool, "POST", &releases, &w.maintainer, input).await;
    let one = format!("{releases}/v1");
    assert_eq!(
        call(&pool, "PUT", &one, Some(&w.developer), json!({"name":"x"}))
            .await
            .0,
        403
    );
    assert_eq!(
        call(&pool, "DELETE", &one, Some(&w.developer), Value::Null)
            .await
            .0,
        403
    );
    // Unprotected tags stay open to Developers.
    ok(
        &pool,
        "POST",
        &releases,
        &w.developer,
        json!({"tag_name":"beta","ref":"main"}),
    )
    .await;
}

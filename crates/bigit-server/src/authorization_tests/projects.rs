use super::*;

async fn group(pool: &PgPool, owner: &TestSession, path: &str) -> Value {
    ok(request(
        pool,
        "POST",
        "/groups",
        Some(owner),
        None,
        json!({"name":path,"path":path}),
    )
    .await)
    .await
}

async fn create(pool: &PgPool, owner: &TestSession, group: &Value, path: &str) -> String {
    let project = ok(request(
        pool,
        "POST",
        "/projects",
        Some(owner),
        None,
        json!({
            "name":"Source","path":path,"namespace_id":group["namespace_id"],"visibility":"private"
        }),
    )
    .await)
    .await;
    format!("/projects/{}", project["id"])
}

async fn grant(pool: &PgPool, owner: &TestSession, path: &str, user: &TestSession, level: i16) {
    ok(request(
        pool,
        "POST",
        &format!("{path}/members"),
        Some(owner),
        None,
        json!({"user_id":user.user_id,"access_level":level}),
    )
    .await)
    .await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn project_lifecycle_policy_matrix(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let outsider = signed_in(&pool, false, true).await;
    let maintainer = signed_in(&pool, false, true).await;
    let unelevated = signed_in(&pool, false, false).await;
    let source = group(&pool, &owner, "team").await;
    let target = group(&pool, &owner, "target").await;
    let project = create(&pool, &owner, &source, "code").await;
    grant(&pool, &owner, &project, &maintainer, 40).await;
    grant(&pool, &owner, &project, &unelevated, 50).await;
    for (method, suffix, body) in [
        ("PATCH", "", json!({"name":"Renamed"})),
        ("POST", "/archive", json!({})),
        ("POST", "/unarchive", json!({})),
        (
            "POST",
            "/transfer",
            json!({"namespace_id":target["namespace_id"]}),
        ),
        ("DELETE", "", json!({})),
    ] {
        for (session, status) in [
            (None, 404),
            (Some(&outsider), 404),
            (Some(&maintainer), 403),
        ] {
            let result = request(
                &pool,
                method,
                &format!("{project}{suffix}"),
                session,
                None,
                body.clone(),
            )
            .await;
            assert_eq!(result.status().as_u16(), status, "{method} {suffix}");
        }
    }
    assert_eq!(
        request(
            &pool,
            "DELETE",
            &project,
            Some(&unelevated),
            None,
            json!({})
        )
        .await
        .status(),
        403
    );
    for (suffix, archived) in [("archive", true), ("unarchive", false)] {
        let body = ok(request(
            &pool,
            "POST",
            &format!("{project}/{suffix}"),
            Some(&owner),
            None,
            json!({}),
        )
        .await)
        .await;
        assert_eq!(body["archived"], archived);
        if archived {
            assert_eq!(
                request(
                    &pool,
                    "PATCH",
                    &project,
                    Some(&owner),
                    None,
                    json!({"name":"Edit"})
                )
                .await
                .status(),
                409
            );
            assert_eq!(
                request(
                    &pool,
                    "POST",
                    &format!("{project}/transfer"),
                    Some(&owner),
                    None,
                    json!({"namespace_id":target["namespace_id"]})
                )
                .await
                .status(),
                409
            );
        }
    }
    let restore = format!("{project}/restore");
    assert_eq!(
        request(&pool, "DELETE", &project, Some(&owner), None, json!({}))
            .await
            .status(),
        204
    );
    for session in [None, Some(&outsider), Some(&maintainer)] {
        assert_eq!(
            request(&pool, "POST", &restore, session, None, json!({}))
                .await
                .status(),
            404
        );
    }
    assert_eq!(
        request(&pool, "GET", &project, Some(&owner), None, Value::Null)
            .await
            .status(),
        404
    );
    let restored = ok(request(&pool, "POST", &restore, Some(&owner), None, json!({})).await).await;
    assert_eq!(restored["full_path"], "team/code");
    assert_eq!(
        request(&pool, "DELETE", &project, Some(&owner), None, json!({}))
            .await
            .status(),
        204
    );
    sqlx::query!(
        "UPDATE projects SET deleted_at=now()-interval '7 days' WHERE id=$1",
        restored["id"].as_i64().unwrap()
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        request(&pool, "POST", &restore, Some(&owner), None, json!({}))
            .await
            .status(),
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn transfer_visibility_aliases_and_audit(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let outsider = signed_in(&pool, false, true).await;
    let source = group(&pool, &owner, "team").await;
    let target = group(&pool, &owner, "target").await;
    let restricted = group(&pool, &outsider, "restricted").await;
    let project = create(&pool, &owner, &source, "code").await;
    let transfer = format!("{project}/transfer");
    let dest = json!({"namespace_id":restricted["namespace_id"]});
    assert_eq!(
        request(&pool, "POST", &transfer, Some(&owner), None, dest.clone())
            .await
            .status(),
        404
    );
    grant(
        &pool,
        &outsider,
        &format!("/groups/{}", restricted["id"]),
        &owner,
        40,
    )
    .await;
    assert_eq!(
        request(&pool, "POST", &transfer, Some(&owner), None, dest)
            .await
            .status(),
        403
    );
    for body in [
        json!({}),
        json!({"path":"../escape"}),
        json!({"visibility":"public"}),
        json!({"name":""}),
    ] {
        assert_eq!(
            request(&pool, "PATCH", &project, Some(&owner), None, body)
                .await
                .status(),
            400
        );
    }
    create(&pool, &owner, &target, "code").await;
    let to_target = json!({"namespace_id":target["namespace_id"]});
    assert_eq!(
        request(
            &pool,
            "POST",
            &transfer,
            Some(&owner),
            None,
            to_target.clone()
        )
        .await
        .status(),
        409
    );
    let renamed = ok(request(
        &pool,
        "PATCH",
        &project,
        Some(&owner),
        None,
        json!({"path":"main","name":"Main","visibility":"internal"}),
    )
    .await)
    .await;
    assert_eq!(renamed["full_path"], "team/main");
    let moved = ok(request(&pool, "POST", &transfer, Some(&owner), None, to_target).await).await;
    assert_eq!(moved["full_path"], "target/main");
    let aliases = ["/projects/team%2Fcode", "/projects/team%2Fmain"];
    for alias in aliases {
        let response = request(&pool, "GET", alias, Some(&outsider), None, Value::Null).await;
        assert_eq!(response.status(), 308);
        assert_eq!(
            response.headers()["location"],
            "/api/v1/projects/target%2Fmain"
        );
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    ok(request(
        &pool,
        "PATCH",
        &project,
        Some(&owner),
        None,
        json!({"visibility":"private"}),
    )
    .await)
    .await;
    for alias in aliases {
        for session in [None, Some(&outsider)] {
            let hidden = request(&pool, "GET", alias, session, None, Value::Null).await;
            assert_eq!(hidden.status(), 404);
            assert!(!hidden.headers().contains_key("location"));
        }
    }
    assert_eq!(request(&pool,"POST","/projects",Some(&owner),None,json!({"name":"Collision","path":"code","namespace_id":source["namespace_id"],"visibility":"private"})).await.status(),409);
    let audit=sqlx::query!(r#"SELECT action FROM audit_events WHERE entity_type='project' AND entity_id=$1 AND action LIKE 'project.%' ORDER BY id"#,moved["id"].as_i64().unwrap())
        .fetch_all(&pool).await.unwrap();
    assert_eq!(
        audit.into_iter().map(|r| r.action).collect::<Vec<_>>(),
        ["project.update", "project.transfer", "project.update"]
    );
    assert_eq!(
        request(&pool, "DELETE", &project, Some(&owner), None, Value::Null)
            .await
            .status(),
        204
    );
    assert_eq!(
        request(&pool, "GET", aliases[0], Some(&owner), None, Value::Null)
            .await
            .status(),
        404
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn feature_toggles_and_clone_urls(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let maintainer = signed_in(&pool, false, false).await;
    let developer = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    let team = group(&pool, &owner, "team").await;
    let project = create(&pool, &owner, &team, "code").await;
    grant(&pool, &owner, &project, &maintainer, 40).await;
    grant(&pool, &owner, &project, &developer, 30).await;
    let read = ok(request(&pool, "GET", &project, Some(&developer), None, Value::Null).await).await;
    assert_eq!(read["wiki_enabled"], true);
    assert_eq!(read["snippets_enabled"], true);
    let http = read["http_url_to_repo"].as_str().unwrap();
    assert!(http.ends_with("/team/code.git"), "{http}");
    assert!(http.starts_with(&bigit_mail::origin()));
    let ssh = read["ssh_url_to_repo"].as_str().unwrap();
    assert!(
        ssh.contains("team/code.git") && ssh.contains("git@"),
        "{ssh}"
    );
    let off = json!({"wiki_enabled":false,"snippets_enabled":false});
    for (session, status) in [(None, 404), (Some(&outsider), 404), (Some(&developer), 403)] {
        assert_eq!(
            request(&pool, "PATCH", &project, session, None, off.clone())
                .await
                .status(),
            status
        );
    }
    let updated = ok(request(&pool, "PATCH", &project, Some(&maintainer), None, off).await).await;
    assert_eq!(updated["wiki_enabled"], false);
    assert_eq!(updated["snippets_enabled"], false);
    let id = updated["id"].as_i64().unwrap();
    let details = sqlx::query_scalar!(
        "SELECT details FROM audit_events WHERE action='project.features' AND entity_id=$1 AND actor_id=$2",
        id,
        maintainer.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        details["features"]["wiki_enabled"],
        json!({"old":true,"new":false})
    );
    // Disabled features answer 404, even to the owner.
    for path in ["wikis", "snippets"] {
        assert_eq!(
            request(
                &pool,
                "GET",
                &format!("{project}/{path}"),
                Some(&owner),
                None,
                Value::Null
            )
            .await
            .status(),
            404,
            "{path}"
        );
    }
    let wiki = bigit_db::wikis::git_access(&pool, owner.user_id, id)
        .await
        .unwrap();
    assert!(wiki.is_none());
    // Mixed with merge settings the audit action stays project.merge_settings.
    ok(request(
        &pool,
        "PATCH",
        &project,
        Some(&maintainer),
        None,
        json!({"wiki_enabled":true,"merge_method":"ff"}),
    )
    .await)
    .await;
    let actions: Vec<String> = sqlx::query_scalar!(
        "SELECT action FROM audit_events WHERE entity_id=$1 AND action LIKE 'project.%' AND actor_id=$2 ORDER BY id",
        id,
        maintainer.user_id
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(actions, ["project.features", "project.merge_settings"]);
    let back = ok(request(&pool, "GET", &project, Some(&developer), None, Value::Null).await).await;
    assert_eq!(
        (
            back["wiki_enabled"].as_bool(),
            back["snippets_enabled"].as_bool()
        ),
        (Some(true), Some(false))
    );
    assert!(
        bigit_db::wikis::git_access(&pool, owner.user_id, id)
            .await
            .unwrap()
            .is_some()
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn lists_show_direct_and_inherited_members_for_avatars(pool: PgPool) {
    let owner = signed_in(&pool, false, false).await;
    let dev = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    let team = group(&pool, &owner, "avatars").await;
    let path = create(&pool, &owner, &team, "avatars-code").await;
    grant(&pool, &owner, &path, &dev, 30).await;
    let row = |list: &Value, id: &Value| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == *id)
            .cloned()
            .unwrap()
    };
    let users = |item: &Value| -> Vec<i64> {
        item["members"]["users"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["id"].as_i64().unwrap())
            .collect()
    };
    let project_id: Value =
        ok(request(&pool, "GET", &path, Some(&owner), None, Value::Null).await).await["id"].clone();
    // The group owner (inherited, highest role) comes first, then the project member.
    let projects =
        ok(request(&pool, "GET", "/projects", Some(&dev), None, Value::Null).await).await;
    let project = row(&projects, &project_id);
    assert_eq!(project["members"]["count"], 2);
    assert_eq!(users(&project), [owner.user_id, dev.user_id]);
    assert!(project["members"]["users"][0]["username"].is_string());
    // The group row counts only the group's own (and parent groups') members.
    let groups = ok(request(&pool, "GET", "/groups", Some(&owner), None, Value::Null).await).await;
    let listed = row(&groups, &team["id"]);
    assert_eq!(users(&listed), [owner.user_id]);
    let children = ok(request(
        &pool,
        "GET",
        &format!("/groups/{}/projects", team["id"]),
        Some(&owner),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert_eq!(row(&children, &project_id)["members"]["count"], 2);
    // Single-resource responses carry no preview; outsiders still list nothing.
    let single = ok(request(&pool, "GET", &path, Some(&owner), None, Value::Null).await).await;
    assert!(single.get("members").is_none());
    let none = ok(request(
        &pool,
        "GET",
        "/projects",
        Some(&outsider),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert!(
        none.as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"] != project_id)
    );
    assert_eq!(
        request(&pool, "GET", "/projects", None, None, Value::Null)
            .await
            .status(),
        404
    );
}

/// People who reach a project through its groups are listed with the group that grants the
/// role: the project list counts them, so the Members page has to name them.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn inherited_members_name_their_group(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let developer = signed_in(&pool, false, true).await;
    let guest = signed_in(&pool, false, true).await;
    let direct = signed_in(&pool, false, true).await;
    let outsider = signed_in(&pool, false, true).await;
    let parent = group(&pool, &owner, "team").await;
    let child = ok(request(
        &pool,
        "POST",
        "/groups",
        Some(&owner),
        None,
        json!({"name":"Inner","path":"inner","parent_id":parent["id"]}),
    )
    .await)
    .await;
    let project = create(&pool, &owner, &child, "code").await;
    let parent_path = format!("/groups/{}", parent["id"]);
    let child_path = format!("/groups/{}", child["id"]);
    grant(&pool, &owner, &parent_path, &developer, 30).await;
    grant(&pool, &owner, &child_path, &guest, 10).await;
    grant(&pool, &owner, &parent_path, &guest, 20).await;
    grant(&pool, &owner, &project, &direct, 30).await;
    // A direct role below the inherited one does not hide it.
    grant(&pool, &owner, &project, &developer, 10).await;

    let url = format!("{project}/members/inherited");
    for (session, status) in [
        (None, 404),
        (Some(&outsider), 404),
        (Some(&guest), 200),
        (Some(&direct), 200),
    ] {
        let result = request(&pool, "GET", &url, session, None, Value::Null).await;
        assert_eq!(result.status().as_u16(), status);
    }
    let rows = ok(request(&pool, "GET", &url, Some(&guest), None, Value::Null).await).await;
    let found: Vec<(i64, i64, &str)> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["user_id"].as_i64().unwrap(),
                m["access_level"].as_i64().unwrap(),
                m["source"]["full_path"].as_str().unwrap(),
            )
        })
        .collect();
    // The owner's direct Owner role on the project already says everything.
    assert_eq!(
        found,
        [(developer.user_id, 30, "team"), (guest.user_id, 20, "team")]
    );

    let page = request(
        &pool,
        "GET",
        &format!("{url}?per_page=1"),
        Some(&guest),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(
        page.headers()["x-next-cursor"].to_str().unwrap(),
        developer.user_id.to_string()
    );

    // A subgroup lists what comes from its parent, a top-level group nothing.
    let url = format!("{child_path}/members/inherited");
    for (session, status) in [(None, 404), (Some(&outsider), 404), (Some(&direct), 200)] {
        let result = request(&pool, "GET", &url, session, None, Value::Null).await;
        assert_eq!(result.status().as_u16(), status);
    }
    let rows = ok(request(&pool, "GET", &url, Some(&guest), None, Value::Null).await).await;
    assert_eq!(rows.as_array().unwrap().len(), 2);
    let url = format!("{parent_path}/members/inherited");
    let rows = ok(request(&pool, "GET", &url, Some(&guest), None, Value::Null).await).await;
    assert_eq!(rows, json!([]));
}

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

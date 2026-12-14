use super::*;

async fn group(pool: &PgPool, owner: &TestSession, name: &str, parent: Option<&Value>) -> Value {
    let mut body = json!({"name":name,"path":name});
    if let Some(p) = parent {
        body["parent_id"] = p["id"].clone();
    }
    ok(request(pool, "POST", "/groups", Some(owner), None, body).await).await
}

async fn project(pool: &PgPool, owner: &TestSession, group: &Value, path: &str) -> Value {
    ok(request(
        pool,
        "POST",
        "/projects",
        Some(owner),
        None,
        json!({"name":path,"path":path,"namespace_id":group["namespace_id"],"visibility":"private"}),
    )
    .await)
    .await
}

async fn audit(pool: &PgPool, action: &str, group: &Value) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE action=$1 AND entity_type='group' AND entity_id=$2"#,
        action,
        group["id"].as_i64().unwrap()
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn group_settings_rename_transfer_delete_restore(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let unelevated = signed_in(&pool, false, false).await;
    let maintainer = signed_in(&pool, false, true).await;
    let outsider = signed_in(&pool, false, true).await;
    let team = group(&pool, &owner, "team", None).await;
    let sub = group(&pool, &owner, "sub", Some(&team)).await;
    let other = group(&pool, &owner, "other", None).await;
    let code = project(&pool, &owner, &sub, "code").await;
    let path = format!("/groups/{}", team["id"]);
    for (user, level) in [(&maintainer, 40), (&unelevated, 50)] {
        ok(request(
            &pool,
            "POST",
            &format!("{path}/members"),
            Some(&owner),
            None,
            json!({"user_id":user.user_id,"access_level":level}),
        )
        .await)
        .await;
    }
    // Settings need Owner; hidden groups are 404 (anonymous too).
    let rename = json!({"path":"crew","name":"Crew","description":"The crew"});
    for (session, status) in [
        (None, 404),
        (Some(&outsider), 404),
        (Some(&maintainer), 403),
    ] {
        assert_eq!(
            request(&pool, "PATCH", &path, session, None, rename.clone())
                .await
                .status(),
            status
        );
    }
    for bad in [
        json!({}),
        json!({"path":"Bad Path"}),
        json!({"visibility":"public"}),
        json!({"owner":1}),
    ] {
        assert!(
            request(&pool, "PATCH", &path, Some(&owner), None, bad.clone())
                .await
                .status()
                .is_client_error(),
            "{bad}"
        );
    }
    // The 2FA policy needs sudo; plain settings do not.
    assert_eq!(
        request(
            &pool,
            "PATCH",
            &path,
            Some(&unelevated),
            None,
            json!({"require_2fa":false})
        )
        .await
        .status(),
        403
    );
    let renamed = ok(request(&pool, "PATCH", &path, Some(&unelevated), None, rename).await).await;
    assert_eq!(renamed["full_path"], "crew");
    assert_eq!(renamed["description"], "The crew");
    assert_eq!(audit(&pool, "group.update", &team).await, 1);
    // Subgroups and projects move along; old paths redirect.
    let moved = ok(request(
        &pool,
        "GET",
        &format!("/projects/{}", code["id"]),
        Some(&owner),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert_eq!(moved["full_path"], "crew/sub/code");
    let old = request(
        &pool,
        "GET",
        "/projects/team%2Fsub%2Fcode",
        Some(&owner),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(old.status(), 308);
    let old_group = request(
        &pool,
        "GET",
        "/groups/team%2Fsub",
        Some(&owner),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(old_group.status(), 308);
    assert_eq!(old_group.headers()["location"], "/api/v1/groups/crew%2Fsub");
    assert_eq!(
        request(
            &pool,
            "GET",
            "/groups/team%2Fsub",
            Some(&outsider),
            None,
            Value::Null
        )
        .await
        .status(),
        404
    );
    // Old paths stay reserved.
    assert_eq!(
        request(
            &pool,
            "POST",
            "/groups",
            Some(&outsider),
            None,
            json!({"name":"team","path":"team"})
        )
        .await
        .status(),
        409
    );
    // Taking an old path back (team -> crew -> team) replaces the subtree's aliases.
    let back = ok(request(
        &pool,
        "PATCH",
        &path,
        Some(&owner),
        None,
        json!({"path":"team"}),
    )
    .await)
    .await;
    assert_eq!(back["full_path"], "team");
    assert_eq!(
        request(
            &pool,
            "GET",
            "/groups/crew%2Fsub",
            Some(&owner),
            None,
            Value::Null
        )
        .await
        .headers()["location"],
        "/api/v1/groups/team%2Fsub"
    );
    ok(request(
        &pool,
        "PATCH",
        &path,
        Some(&owner),
        None,
        json!({"path":"crew"}),
    )
    .await)
    .await;
    // Visibility: never more visible than the parent, never less than the contents.
    let sub_path = format!("/groups/{}", sub["id"]);
    assert_eq!(
        request(
            &pool,
            "PATCH",
            &sub_path,
            Some(&owner),
            None,
            json!({"visibility":"internal"})
        )
        .await
        .status(),
        409
    );
    // Transfer: Owner at both ends, not into its own subtree.
    let transfer = format!("{sub_path}/transfer");
    assert_eq!(
        request(
            &pool,
            "POST",
            &format!("{path}/transfer"),
            Some(&owner),
            None,
            json!({"group_id":sub["id"]})
        )
        .await
        .status(),
        409
    );
    assert_eq!(
        request(
            &pool,
            "POST",
            &transfer,
            Some(&maintainer),
            None,
            json!({"group_id":other["id"]})
        )
        .await
        .status(),
        403
    );
    assert_eq!(
        request(
            &pool,
            "POST",
            &transfer,
            Some(&unelevated),
            None,
            json!({"group_id":other["id"]})
        )
        .await
        .status(),
        404
    );
    let transferred = ok(request(
        &pool,
        "POST",
        &transfer,
        Some(&owner),
        None,
        json!({"group_id":other["id"]}),
    )
    .await)
    .await;
    assert_eq!(transferred["full_path"], "other/sub");
    assert_eq!(transferred["parent_id"], other["id"]);
    let moved = ok(request(
        &pool,
        "GET",
        &format!("/projects/{}", code["id"]),
        Some(&owner),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert_eq!(moved["full_path"], "other/sub/code");
    assert_eq!(audit(&pool, "group.transfer", &sub).await, 1);
    // To the top level.
    let top = ok(request(&pool, "POST", &transfer, Some(&owner), None, json!({})).await).await;
    assert_eq!(top["full_path"], "sub");
    assert!(top["parent_id"].is_null());
    // Delete: Owner in sudo mode, with the full path typed.
    let sub_delete = json!({"confirm":"sub"});
    assert_eq!(
        request(
            &pool,
            "DELETE",
            &sub_path,
            Some(&maintainer),
            None,
            sub_delete.clone()
        )
        .await
        .status(),
        404
    );
    assert_eq!(
        request(
            &pool,
            "DELETE",
            &sub_path,
            Some(&owner),
            None,
            json!({"confirm":"other/sub"})
        )
        .await
        .status(),
        400
    );
    assert_eq!(
        request(&pool, "DELETE", &sub_path, Some(&owner), None, sub_delete)
            .await
            .status(),
        204
    );
    assert_eq!(
        request(&pool, "GET", &sub_path, Some(&owner), None, Value::Null)
            .await
            .status(),
        404
    );
    assert_eq!(
        request(
            &pool,
            "GET",
            &format!("/projects/{}", code["id"]),
            Some(&owner),
            None,
            Value::Null
        )
        .await
        .status(),
        404
    );
    assert_eq!(audit(&pool, "group.delete", &sub).await, 1);
    // Restore within 7 days brings the projects back.
    let restore = format!("{sub_path}/restore");
    for session in [None, Some(&outsider), Some(&maintainer)] {
        assert_eq!(
            request(&pool, "POST", &restore, session, None, Value::Null)
                .await
                .status(),
            404
        );
    }
    let restored =
        ok(request(&pool, "POST", &restore, Some(&owner), None, Value::Null).await).await;
    assert_eq!(restored["full_path"], "sub");
    ok(request(
        &pool,
        "GET",
        &format!("/projects/{}", code["id"]),
        Some(&owner),
        None,
        Value::Null,
    )
    .await)
    .await;
    // Deleting a parent takes subgroups with it; past 7 days nothing comes back.
    let crew = json!({"confirm":"crew"});
    assert_eq!(
        request(
            &pool,
            "DELETE",
            &path,
            Some(&unelevated),
            None,
            crew.clone()
        )
        .await
        .status(),
        403
    );
    assert_eq!(
        request(&pool, "DELETE", &path, Some(&owner), None, crew)
            .await
            .status(),
        204
    );
    sqlx::query!(
        "UPDATE groups SET deleted_at=now()-interval '8 days' WHERE id=$1",
        team["id"].as_i64().unwrap()
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        request(
            &pool,
            "POST",
            &format!("{path}/restore"),
            Some(&owner),
            None,
            Value::Null
        )
        .await
        .status(),
        404
    );
}

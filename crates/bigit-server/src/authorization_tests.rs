mod admin_users;
mod avatars;
mod group_children;
mod groups;
mod limited_groups;
mod people;
mod projects;
pub(crate) mod tokens;
use crate::{
    identity::tests::{TestSession, signed_in},
    routes,
};
use axum::{
    Extension,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
    response::Response,
};
use bigit_db::PgPool;
use serde_json::{Value, json};
use tower::ServiceExt;

pub(crate) async fn request(
    pool: &PgPool,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    token: Option<&str>,
    body: Value,
) -> Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"))
        .header("origin", bigit_mail::origin())
        .header("content-type", "application/json");
    if let Some(s) = session {
        builder = builder
            .header("cookie", &s.cookie)
            .header("x-csrf-token", &s.csrf);
    }
    if let Some(t) = token {
        builder = builder.header("authorization", format!("Bearer {t}"));
    }
    routes::app()
        .layer(Extension(pool.clone()))
        .oneshot(builder.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}
async fn ok(response: Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn namespace_matrix(pool: PgPool) {
    let owner = signed_in(&pool, false, false).await;
    let guest = signed_in(&pool, false, false).await;
    let maintainer = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    for path in ["/groups", "/projects"] {
        for method in ["GET", "POST"] {
            assert_eq!(
                request(&pool, method, path, None, None, json!({}))
                    .await
                    .status(),
                404
            );
        }
        assert!(
            ok(request(&pool, "GET", path, Some(&outsider), None, Value::Null).await)
                .await
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    let group = ok(request(
        &pool,
        "POST",
        "/groups",
        Some(&owner),
        None,
        json!({"name":"Team","path":"team"}),
    )
    .await)
    .await;
    let group_path = format!("/groups/{}", group["id"]);
    let project = json!({"name":"Code","path":"code","namespace_id":group["namespace_id"],"visibility":"private"});
    assert_eq!(
        request(
            &pool,
            "POST",
            "/projects",
            Some(&outsider),
            None,
            project.clone()
        )
        .await
        .status(),
        404
    );
    for (user, level) in [(&guest, 10), (&maintainer, 40)] {
        ok(request(
            &pool,
            "POST",
            &format!("{group_path}/members"),
            Some(&owner),
            None,
            json!({"user_id":user.user_id,"access_level":level}),
        )
        .await)
        .await;
    }
    assert_eq!(
        request(
            &pool,
            "POST",
            "/projects",
            Some(&guest),
            None,
            project.clone()
        )
        .await
        .status(),
        403
    );
    let p = ok(request(&pool, "POST", "/projects", Some(&maintainer), None, project).await).await;
    let project_path = format!("/projects/{}", p["id"]);
    for path in [group_path, project_path] {
        let member_path = format!("{path}/members");
        for uri in [&path, &member_path] {
            for s in [None, Some(&outsider)] {
                assert_eq!(
                    request(&pool, "GET", uri, s, None, Value::Null)
                        .await
                        .status(),
                    404
                );
            }
            ok(request(&pool, "GET", uri, Some(&guest), None, Value::Null).await).await;
        }
        for (s, status) in [(None, 404), (Some(&outsider), 404), (Some(&guest), 403)] {
            assert_eq!(
                request(
                    &pool,
                    "POST",
                    &member_path,
                    s,
                    None,
                    json!({"user_id":outsider.user_id,"access_level":30})
                )
                .await
                .status(),
                status
            );
        }
    }
    let path = "/projects/team%2Fcode";
    let p = ok(request(&pool, "GET", path, Some(&guest), None, Value::Null).await).await;
    assert_eq!(p["access_level"], 10);
    let member = json!({"user_id":outsider.user_id,"access_level":30});
    ok(request(
        &pool,
        "POST",
        &format!("{path}/members"),
        Some(&owner),
        None,
        member,
    )
    .await)
    .await;
    let visible = ok(request(&pool, "GET", path, Some(&outsider), None, Value::Null).await).await;
    assert_eq!(visible["access_level"], 30);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn token_matrix(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let other = signed_in(&pool, false, true).await;
    let ordinary = signed_in(&pool, false, false).await;
    let path = "/user/tokens";
    let expires = (time::OffsetDateTime::now_utc() + time::Duration::days(1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let input = json!({"name":"client","scopes":["read_api"],"expires_at":expires});
    for (method, url) in [("GET", path), ("POST", path), ("DELETE", "/user/tokens/1")] {
        assert_eq!(
            request(&pool, method, url, None, None, input.clone())
                .await
                .status(),
            401
        );
        assert_eq!(
            request(&pool, method, url, Some(&ordinary), None, input.clone())
                .await
                .status(),
            if method == "GET" { 200 } else { 403 }
        );
    }
    let issued = ok(request(&pool, "POST", path, Some(&owner), None, input).await).await;
    let raw = issued["token"].as_str().unwrap();
    let url = format!("{path}/{}", issued["info"]["id"]);
    let list = ok(request(&pool, "GET", path, Some(&owner), None, Value::Null).await).await;
    assert!(!list.to_string().contains(raw));
    assert_eq!(
        request(&pool, "DELETE", &url, Some(&other), None, Value::Null)
            .await
            .status(),
        404
    );
    assert_eq!(
        request(&pool, "GET", "/groups", None, Some(raw), Value::Null)
            .await
            .status(),
        200
    );
    assert_eq!(
        request(
            &pool,
            "POST",
            "/groups",
            None,
            Some(raw),
            json!({"name":"Team","path":"team"})
        )
        .await
        .status(),
        403
    );
    assert_eq!(
        request(&pool, "DELETE", &url, Some(&owner), None, Value::Null)
            .await
            .status(),
        204
    );
    assert_eq!(
        request(&pool, "GET", "/groups", None, Some(raw), Value::Null)
            .await
            .status(),
        401
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn admin_matrix(pool: PgPool) {
    let admin = signed_in(&pool, true, true).await;
    let ordinary = signed_in(&pool, false, true).await;
    let stale = signed_in(&pool, true, false).await;
    let target = signed_in(&pool, false, false).await;
    let settings = json!({"require_2fa":true,"grace_days":1,"default_visibility":"private"});
    for (method, path) in [
        ("GET", "/admin/users"),
        ("GET", "/admin/settings"),
        ("GET", "/admin/audit_events"),
        ("PUT", "/admin/settings"),
        ("POST", "/admin/users/999/block"),
        ("POST", "/admin/users/999/unblock"),
        ("POST", "/admin/users/999/reset_2fa"),
    ] {
        for (session, expected) in [(None, 404), (Some(&ordinary), 404), (Some(&stale), 403)] {
            assert_eq!(
                request(&pool, method, path, session, None, settings.clone())
                    .await
                    .status(),
                expected,
                "{path}"
            );
        }
    }
    for action in ["block", "unblock", "reset_2fa"] {
        let path = format!("/admin/users/{}/{action}", target.user_id);
        assert_eq!(
            request(&pool, "POST", &path, Some(&admin), None, Value::Null)
                .await
                .status(),
            204
        );
        assert_eq!(
            request(&pool, "GET", "/user", Some(&target), None, Value::Null)
                .await
                .status(),
            401
        );
    }
    let page = request(
        &pool,
        "GET",
        "/admin/users?per_page=1",
        Some(&admin),
        None,
        Value::Null,
    )
    .await;
    assert!(page.headers().contains_key("x-next-cursor"));
    assert_eq!(ok(page).await.as_array().unwrap().len(), 1);
    for method in ["PUT", "GET"] {
        assert_eq!(
            ok(request(
                &pool,
                method,
                "/admin/settings",
                Some(&admin),
                None,
                settings.clone()
            )
            .await)
            .await,
            settings
        );
    }
    let events = ok(request(
        &pool,
        "GET",
        "/admin/audit_events?per_page=4",
        Some(&admin),
        None,
        Value::Null,
    )
    .await)
    .await;
    assert_eq!(events[0]["action"], "admin.settings");
    for pair in events.as_array().unwrap().windows(2) {
        assert_eq!(pair[0]["prev_hash"], pair[1]["row_hash"])
    }
    let csv = request(
        &pool,
        "GET",
        "/admin/audit_events?format=csv&action=admin.block",
        Some(&admin),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(csv.headers()["content-type"], "text/csv; charset=utf-8");
    let mut immediate = settings;
    immediate["grace_days"] = json!(0);
    ok(request(
        &pool,
        "PUT",
        "/admin/settings",
        Some(&admin),
        None,
        immediate,
    )
    .await)
    .await;
    assert_eq!(
        request(
            &pool,
            "GET",
            "/admin/users",
            Some(&admin),
            None,
            Value::Null
        )
        .await
        .status(),
        403
    );
    assert_eq!(
        ok(request(&pool, "GET", "/user", Some(&admin), None, Value::Null).await).await["enrollment_required"],
        true
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn group_security_matrix(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let outsider = signed_in(&pool, false, true).await;
    let guest = signed_in(&pool, false, true).await;
    let parent = ok(request(
        &pool,
        "POST",
        "/groups",
        Some(&owner),
        None,
        json!({"name":"Parent","path":"parent"}),
    )
    .await)
    .await;
    let child = ok(request(
        &pool,
        "POST",
        "/groups",
        Some(&owner),
        None,
        json!({"name":"Child","path":"child","parent_id":parent["id"]}),
    )
    .await)
    .await;
    let path = format!("/groups/{}", parent["id"]);
    for id in [&child["id"], &parent["id"]] {
        ok(request(&pool,"POST",&format!("/groups/{id}/members"),Some(&owner),None,json!({"user_id":if id==&child["id"]{outsider.user_id}else{guest.user_id},"access_level":10})).await).await;
    }
    let policy = json!({"require_2fa":true,"grace_days":0});
    // Anonymous callers get 404 like every namespace endpoint.
    for (session, expected) in [
        (None, 404),
        (Some(&outsider), 404),
        (Some(&guest), 403),
        (Some(&owner), 200),
    ] {
        assert_eq!(
            request(&pool, "PATCH", &path, session, None, policy.clone())
                .await
                .status(),
            expected
        );
    }
    for session in [&owner, &outsider, &guest] {
        assert_eq!(
            request(&pool, "GET", "/groups", Some(session), None, Value::Null)
                .await
                .status(),
            403
        );
        assert_eq!(
            ok(request(&pool, "GET", "/user", Some(session), None, Value::Null).await).await["enrollment_required"],
            true
        );
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn membership_changes(pool: PgPool) {
    let owner = signed_in(&pool, false, true).await;
    let member = signed_in(&pool, false, false).await;
    let outsider = signed_in(&pool, false, false).await;
    let group = ok(request(
        &pool,
        "POST",
        "/groups",
        Some(&owner),
        None,
        json!({"name":"Group","path":"team"}),
    )
    .await)
    .await;
    let project=ok(request(&pool,"POST","/projects",Some(&owner),None,json!({"name":"Demo","path":"demo","namespace_id":group["namespace_id"],"visibility":"private"})).await).await;
    for (kind, id) in [("projects", &project["id"]), ("groups", &group["id"])] {
        let path = format!("/{kind}/{id}/members");
        ok(request(
            &pool,
            "POST",
            &path,
            Some(&owner),
            None,
            json!({"user_id":member.user_id,"access_level":10}),
        )
        .await)
        .await;
        let target = format!("{path}/{}", member.user_id);
        for verb in ["PATCH", "DELETE"] {
            let body = json!({"access_level":30});
            for (session, status) in [(None, 404), (Some(&outsider), 404), (Some(&member), 403)] {
                assert_eq!(
                    request(&pool, verb, &target, session, None, body.clone())
                        .await
                        .status(),
                    status
                );
            }
            assert_eq!(
                request(
                    &pool,
                    verb,
                    &format!("{path}/{}", owner.user_id),
                    Some(&owner),
                    None,
                    body.clone()
                )
                .await
                .status(),
                400
            );
            let response = request(&pool, verb, &target, Some(&owner), None, body).await;
            if verb == "PATCH" {
                assert_eq!(ok(response).await["access_level"], 30)
            } else {
                assert_eq!(response.status(), 204)
            }
        }
        assert_eq!(
            request(
                &pool,
                "GET",
                &format!("/{kind}/{id}"),
                Some(&member),
                None,
                Value::Null
            )
            .await
            .status(),
            404
        );
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn admin_health_reports_the_audit_chain(pool: PgPool) {
    let admin = signed_in(&pool, true, true).await;
    let ordinary = signed_in(&pool, false, true).await;
    let stale = signed_in(&pool, true, false).await;
    for (session, expected) in [(None, 404), (Some(&ordinary), 404), (Some(&stale), 403)] {
        assert_eq!(
            request(&pool, "GET", "/admin/health", session, None, Value::Null)
                .await
                .status(),
            expected
        );
    }
    let get = || {
        request(
            &pool,
            "GET",
            "/admin/health",
            Some(&admin),
            None,
            Value::Null,
        )
    };
    let health = ok(get().await).await;
    assert_eq!(health["audit_chain"]["status"], "unknown");
    assert_eq!(health["audit_chain"]["checked_at"], Value::Null);
    let result = bigit_db::audit_chain::verify(&pool, 100).await.unwrap();
    bigit_db::audit_chain::record(&pool, &result).await.unwrap();
    let health = ok(get().await).await;
    assert_eq!(health["audit_chain"]["status"], "ok");
    assert_eq!(health["audit_chain"]["events_checked"], result.events);
    let broken = bigit_db::audit_chain::Verification {
        events: 9,
        broken: 2,
        first_broken_id: Some(4),
        last_id: Some(9),
    };
    bigit_db::audit_chain::record(&pool, &broken).await.unwrap();
    let health = ok(get().await).await;
    assert_eq!(health["audit_chain"]["status"], "broken");
    assert_eq!(health["audit_chain"]["broken_events"], 2);
    assert_eq!(health["audit_chain"]["first_broken_id"], 4);
}

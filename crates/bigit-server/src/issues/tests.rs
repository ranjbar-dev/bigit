//! Authorization matrix (anonymous, signed-in without access, lowest allowed role and the
//! role just below it) for every planning endpoint, plus behaviour tests.
use crate::{
    authorization_tests::request,
    identity::tests::{TestSession, signed_in},
};
use axum::{body::to_bytes, http::StatusCode, response::Response};
use bigit_db::{PgPool, namespaces as ns};
use serde_json::{Value, json};

mod behaviour;

pub(super) async fn body(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 22).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

pub(super) async fn call(
    pool: &PgPool,
    method: &str,
    path: &str,
    session: Option<&TestSession>,
    input: Value,
) -> (StatusCode, Value) {
    body(request(pool, method, path, session, None, input).await).await
}

/// Expect 2xx and return the JSON body.
pub(super) async fn ok(
    pool: &PgPool,
    method: &str,
    path: &str,
    s: &TestSession,
    input: Value,
) -> Value {
    let (status, value) = call(pool, method, path, Some(s), input).await;
    assert!(status.is_success(), "{method} {path}: {status} {value}");
    value
}

pub(super) struct World {
    pub owner: TestSession,
    pub guest: TestSession,
    pub reporter: TestSession,
    pub developer: TestSession,
    pub maintainer: TestSession,
    pub outsider: TestSession,
    pub group_id: i64,
    pub project_id: i64,
    /// `/projects/:id`
    pub base: String,
}

pub(super) async fn world(pool: &PgPool) -> World {
    let owner = signed_in(pool, false, false).await;
    let guest = signed_in(pool, false, false).await;
    let reporter = signed_in(pool, false, false).await;
    let developer = signed_in(pool, false, false).await;
    let maintainer = signed_in(pool, false, false).await;
    let outsider = signed_in(pool, false, false).await;
    let group = ns::create_group(pool, owner.user_id, None, "Team".into(), "team")
        .await
        .unwrap();
    let group_id = group.id;
    let project = ns::create_project(
        pool,
        owner.user_id,
        group,
        "App".into(),
        "app",
        "private".into(),
    )
    .await
    .unwrap();
    for (user, level) in [
        (&guest, 10),
        (&reporter, 20),
        (&developer, 30),
        (&maintainer, 40),
    ] {
        ns::add_member(pool, owner.user_id, "group", group_id, user.user_id, level)
            .await
            .unwrap()
            .unwrap();
    }
    World {
        base: format!("/projects/{}", project.id),
        project_id: project.id,
        group_id,
        owner,
        guest,
        reporter,
        developer,
        maintainer,
        outsider,
    }
}

pub(super) async fn new_issue(pool: &PgPool, w: &World, s: &TestSession, input: Value) -> Value {
    ok(pool, "POST", &format!("{}/issues", w.base), s, input).await
}

/// Assert anonymous and outsider get 404, `below` gets `denied` and `allowed` succeeds.
async fn matrix(
    pool: &PgPool,
    w: &World,
    method: &str,
    path: &str,
    input: Value,
    below: Option<(&TestSession, u16)>,
    allowed: &TestSession,
) -> Value {
    for s in [None, Some(&w.outsider)] {
        let (status, _) = call(pool, method, path, s, input.clone()).await;
        assert_eq!(status, 404, "{method} {path} without access");
    }
    if let Some((session, status)) = below {
        let (got, _) = call(pool, method, path, Some(session), input.clone()).await;
        assert_eq!(
            got.as_u16(),
            status,
            "{method} {path} below the lowest role"
        );
    }
    ok(pool, method, path, allowed, input).await
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn issue_endpoint_matrix(pool: PgPool) {
    let w = world(&pool).await;
    let issues = format!("{}/issues", w.base);
    // Guests (the lowest role) read and create issues.
    matrix(&pool, &w, "GET", &issues, Value::Null, None, &w.guest).await;
    matrix(
        &pool,
        &w,
        "GET",
        &format!("{}/issues_statistics", w.base),
        Value::Null,
        None,
        &w.guest,
    )
    .await;
    let created = matrix(
        &pool,
        &w,
        "POST",
        &issues,
        json!({"title":"First"}),
        None,
        &w.guest,
    )
    .await;
    assert_eq!(created["iid"], 1);
    let path = format!("{issues}/1");
    matrix(&pool, &w, "GET", &path, Value::Null, None, &w.guest).await;
    // Another guest may not edit, a reporter may; the author may edit content only.
    let other = signed_in(&pool, false, false).await;
    ns::add_member(
        &pool,
        w.owner.user_id,
        "project",
        w.project_id,
        other.user_id,
        10,
    )
    .await
    .unwrap()
    .unwrap();
    matrix(
        &pool,
        &w,
        "PATCH",
        &path,
        json!({"title":"Edited"}),
        Some((&other, 403)),
        &w.reporter,
    )
    .await;
    ok(
        &pool,
        "PATCH",
        &path,
        &w.guest,
        json!({"state_event":"close"}),
    )
    .await;
    let (status, _) = call(
        &pool,
        "PATCH",
        &path,
        Some(&w.guest),
        json!({"due_date":"2026-12-31"}),
    )
    .await;
    assert_eq!(status, 403, "metadata needs Reporter+");
    let (status, _) = call(
        &pool,
        "POST",
        &issues,
        Some(&w.guest),
        json!({"title":"x","labels":["bug"]}),
    )
    .await;
    assert_eq!(status, 403);
    matrix(
        &pool,
        &w,
        "PUT",
        &format!("{issues}/bulk"),
        json!({"iids":[1],"state_event":"reopen"}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn note_and_reaction_endpoint_matrix(pool: PgPool) {
    let w = world(&pool).await;
    new_issue(&pool, &w, &w.owner, json!({"title":"Topic"})).await;
    let issue = format!("{}/issues/1", w.base);
    matrix(
        &pool,
        &w,
        "GET",
        &format!("{issue}/discussions"),
        Value::Null,
        None,
        &w.guest,
    )
    .await;
    let thread = matrix(
        &pool,
        &w,
        "POST",
        &format!("{issue}/discussions"),
        json!({"body":"Thread"}),
        None,
        &w.guest,
    )
    .await;
    let note = matrix(
        &pool,
        &w,
        "POST",
        &format!("{issue}/notes"),
        json!({"body":"Comment"}),
        None,
        &w.guest,
    )
    .await;
    matrix(
        &pool,
        &w,
        "POST",
        &format!("{issue}/discussions/{}/notes", thread["id"]),
        json!({"body":"Reply"}),
        None,
        &w.guest,
    )
    .await;
    let note_path = format!("{issue}/notes/{}", note["id"]);
    // Editing someone else's note needs Maintainer+; Developer is the role below.
    matrix(
        &pool,
        &w,
        "PATCH",
        &note_path,
        json!({"body":"Moderated"}),
        Some((&w.developer, 403)),
        &w.maintainer,
    )
    .await;
    ok(
        &pool,
        "PATCH",
        &note_path,
        &w.guest,
        json!({"body":"Own edit"}),
    )
    .await;
    // Resolving needs the right to update the issue: Reporter+ for non-authors.
    matrix(
        &pool,
        &w,
        "PUT",
        &format!("{issue}/discussions/{}/resolve", thread["id"]),
        json!({"resolved":true}),
        Some((&w.guest, 403)),
        &w.reporter,
    )
    .await;
    for target in [issue.clone(), note_path.clone()] {
        let reactions = format!("{target}/reactions");
        matrix(&pool, &w, "GET", &reactions, Value::Null, None, &w.guest).await;
        matrix(
            &pool,
            &w,
            "POST",
            &reactions,
            json!({"name":"thumbsup"}),
            None,
            &w.guest,
        )
        .await;
        for s in [None, Some(&w.outsider)] {
            let (status, _) = call(
                &pool,
                "DELETE",
                &format!("{reactions}?name=thumbsup"),
                s,
                Value::Null,
            )
            .await;
            assert_eq!(status, 404);
        }
        let (status, _) = call(
            &pool,
            "DELETE",
            &format!("{reactions}?name=thumbsup"),
            Some(&w.guest),
            Value::Null,
        )
        .await;
        assert_eq!(status, 204);
    }
    for s in [None, Some(&w.outsider)] {
        assert_eq!(
            call(&pool, "DELETE", &note_path, s, Value::Null).await.0,
            404
        );
    }
    assert_eq!(
        call(&pool, "DELETE", &note_path, Some(&w.developer), Value::Null)
            .await
            .0,
        403
    );
    assert_eq!(
        call(&pool, "DELETE", &note_path, Some(&w.guest), Value::Null)
            .await
            .0,
        204
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn label_and_milestone_endpoint_matrix(pool: PgPool) {
    let w = world(&pool).await;
    let group = format!("/groups/{}", w.group_id);
    for owner in [w.base.clone(), group.clone()] {
        let labels = format!("{owner}/labels");
        matrix(&pool, &w, "GET", &labels, Value::Null, None, &w.guest).await;
        let label = matrix(
            &pool,
            &w,
            "POST",
            &labels,
            json!({"name":"bug","color":"#d9534f"}),
            Some((&w.guest, 403)),
            &w.reporter,
        )
        .await;
        let path = format!("{labels}/{}", label["id"]);
        matrix(
            &pool,
            &w,
            "PATCH",
            &path,
            json!({"description":"Defect"}),
            Some((&w.guest, 403)),
            &w.reporter,
        )
        .await;
        for s in [None, Some(&w.outsider)] {
            assert_eq!(call(&pool, "DELETE", &path, s, Value::Null).await.0, 404);
        }
        assert_eq!(
            call(&pool, "DELETE", &path, Some(&w.guest), Value::Null)
                .await
                .0,
            403
        );
        assert_eq!(
            call(&pool, "DELETE", &path, Some(&w.reporter), Value::Null)
                .await
                .0,
            204
        );

        let milestones = format!("{owner}/milestones");
        matrix(&pool, &w, "GET", &milestones, Value::Null, None, &w.guest).await;
        let m = matrix(
            &pool,
            &w,
            "POST",
            &milestones,
            json!({"title":"v1"}),
            Some((&w.guest, 403)),
            &w.reporter,
        )
        .await;
        assert_eq!(m["iid"], 1);
        let path = format!("{milestones}/{}", m["id"]);
        matrix(&pool, &w, "GET", &path, Value::Null, None, &w.guest).await;
        matrix(
            &pool,
            &w,
            "PATCH",
            &path,
            json!({"state_event":"close"}),
            Some((&w.guest, 403)),
            &w.reporter,
        )
        .await;
        for s in [None, Some(&w.outsider)] {
            assert_eq!(call(&pool, "DELETE", &path, s, Value::Null).await.0, 404);
        }
        assert_eq!(
            call(&pool, "DELETE", &path, Some(&w.guest), Value::Null)
                .await
                .0,
            403
        );
        assert_eq!(
            call(&pool, "DELETE", &path, Some(&w.reporter), Value::Null)
                .await
                .0,
            204
        );
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn todo_endpoint_matrix(pool: PgPool) {
    let w = world(&pool).await;
    new_issue(
        &pool,
        &w,
        &w.reporter,
        json!({"title":"Assigned","assignee_ids":[w.guest.user_id]}),
    )
    .await;
    for (method, path) in [
        ("GET", "/todos"),
        ("POST", "/todos/mark_all_done"),
        ("POST", "/todos/1/done"),
    ] {
        assert_eq!(
            call(&pool, method, path, None, Value::Null).await.0,
            404,
            "{path}"
        );
    }
    // Any signed-in user has a (possibly empty) list; nobody can touch another user's to-do.
    let list = ok(&pool, "GET", "/todos", &w.outsider, Value::Null).await;
    assert_eq!(list, json!([]));
    let mine = ok(&pool, "GET", "/todos", &w.guest, Value::Null).await;
    let id = mine[0]["id"].as_i64().unwrap();
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("/todos/{id}/done"),
            Some(&w.outsider),
            Value::Null
        )
        .await
        .0,
        404
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("/todos/{id}/done"),
            Some(&w.guest),
            Value::Null
        )
        .await
        .0,
        204
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            "/todos/mark_all_done",
            Some(&w.outsider),
            Value::Null
        )
        .await
        .0,
        204
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn personal_access_token_scopes(pool: PgPool) {
    let w = world(&pool).await;
    let expires = (time::OffsetDateTime::now_utc() + time::Duration::days(1)).unix_timestamp();
    let mut tokens = Vec::new();
    for scope in ["read_api", "api", "read_repository"] {
        let raw = crate::tokens::issue_secret("bgt_").unwrap();
        use secrecy::ExposeSecret;
        let raw = raw.expose_secret().to_owned();
        bigit_db::tokens::issue(
            &pool,
            w.guest.user_id,
            "t",
            &[scope.to_owned()],
            expires,
            &raw[..8],
            &bigit_crypto::digest(&raw),
        )
        .await
        .unwrap()
        .unwrap();
        tokens.push(raw);
    }
    let path = format!("{}/issues", w.base);
    let send = |method: &'static str, token: String| {
        let pool = pool.clone();
        let path = path.clone();
        async move {
            request(
                &pool,
                method,
                &path,
                None,
                Some(&token),
                json!({"title":"Via token"}),
            )
            .await
            .status()
        }
    };
    assert_eq!(send("GET", tokens[0].clone()).await, 200);
    assert_eq!(send("POST", tokens[0].clone()).await, 403);
    assert_eq!(send("POST", tokens[1].clone()).await, 200);
    assert_eq!(send("GET", tokens[2].clone()).await, 403);
}

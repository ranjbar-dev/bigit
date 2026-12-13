//! Authorization matrix and behaviour of the subscription, one-click unsubscribe and
//! override endpoints, and the notification outbox written by the issue services.
use crate::{
    authorization_tests::request,
    identity::tests::{TestSession, master_key, signed_in},
};
use axum::{body::to_bytes, http::StatusCode, response::Response};
use bigit_db::{PgPool, namespaces as ns};
use serde_json::{Value, json};

async fn body(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn call(
    pool: &PgPool,
    method: &str,
    path: &str,
    s: Option<&TestSession>,
    input: Value,
) -> (StatusCode, Value) {
    body(request(pool, method, path, s, None, input).await).await
}

struct World {
    owner: TestSession,
    guest: TestSession,
    reporter: TestSession,
    outsider: TestSession,
    group_id: i64,
    project_id: i64,
    base: String,
}

async fn world(pool: &PgPool) -> World {
    let owner = signed_in(pool, false, false).await;
    let guest = signed_in(pool, false, false).await;
    let reporter = signed_in(pool, false, false).await;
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
    for (user, level) in [(&guest, 10), (&reporter, 20)] {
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
        outsider,
    }
}

async fn new_issue(pool: &PgPool, w: &World, input: Value) -> i64 {
    let (status, v) = call(
        pool,
        "POST",
        &format!("{}/issues", w.base),
        Some(&w.owner),
        input,
    )
    .await;
    assert!(status.is_success(), "{status} {v}");
    v["iid"].as_i64().unwrap()
}

async fn new_merge_request(pool: &PgPool, w: &World) -> (i64, i64) {
    let sha = "a".repeat(40);
    let row = sqlx::query!(
        "INSERT INTO merge_requests(project_id,iid,title,author_id,source_project_id,source_branch,
        target_branch,head_sha,base_sha) VALUES($1,1,'Feature',$2,$1,'feature','main',$3,$3)
        RETURNING id,iid",
        w.project_id,
        w.owner.user_id,
        sha
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (row.id, row.iid)
}

/// Anonymous and users who cannot read get 404; `lowest` can read and toggle.
async fn subscription_matrix(
    pool: &PgPool,
    w: &World,
    base: &str,
    hidden: &[&TestSession],
    lowest: &TestSession,
) {
    for (method, path) in [
        ("GET", "subscription"),
        ("POST", "subscribe"),
        ("POST", "unsubscribe"),
    ] {
        let path = format!("{base}/{path}");
        let (status, _) = call(pool, method, &path, None, json!({})).await;
        assert_eq!(status, 404, "anonymous {method} {path}");
        for s in hidden.iter().chain([&&w.outsider]) {
            let (status, _) = call(pool, method, &path, Some(s), json!({})).await;
            assert_eq!(status, 404, "no access {method} {path}");
        }
    }
    let get = format!("{base}/subscription");
    let state = |s| {
        let get = get.clone();
        async move { call(pool, "GET", &get, Some(s), json!({})).await }
    };
    assert_eq!(
        state(lowest).await,
        (StatusCode::OK, json!({"subscribed": false}))
    );
    // The author participates, so is subscribed by default.
    assert_eq!(state(&w.owner).await.1, json!({"subscribed": true}));
    let (status, v) = call(
        pool,
        "POST",
        &format!("{base}/subscribe"),
        Some(lowest),
        json!({}),
    )
    .await;
    assert_eq!((status, v), (StatusCode::OK, json!({"subscribed": true})));
    assert_eq!(state(lowest).await.1, json!({"subscribed": true}));
    let (status, v) = call(
        pool,
        "POST",
        &format!("{base}/unsubscribe"),
        Some(&w.owner),
        json!({}),
    )
    .await;
    assert_eq!((status, v), (StatusCode::OK, json!({"subscribed": false})));
    assert_eq!(state(&w.owner).await.1, json!({"subscribed": false}));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn issue_subscription_endpoints(pool: PgPool) {
    let w = world(&pool).await;
    let iid = new_issue(&pool, &w, json!({"title":"Bug"})).await;
    let base = format!("{}/issues/{iid}", w.base);
    subscription_matrix(&pool, &w, &base, &[], &w.guest).await;
    // A confidential issue is hidden from a Guest who is not involved.
    let secret = new_issue(&pool, &w, json!({"title":"Secret","confidential":true})).await;
    let base = format!("{}/issues/{secret}", w.base);
    subscription_matrix(&pool, &w, &base, &[&w.guest], &w.reporter).await;
    let (status, _) = call(
        &pool,
        "GET",
        &format!("{}/issues/99/subscription", w.base),
        Some(&w.owner),
        json!({}),
    )
    .await;
    assert_eq!(status, 404);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn merge_request_subscription_endpoints(pool: PgPool) {
    let w = world(&pool).await;
    let (_, iid) = new_merge_request(&pool, &w).await;
    let base = format!("{}/merge_requests/{iid}", w.base);
    // Guests cannot read merge requests of a private project.
    subscription_matrix(&pool, &w, &base, &[&w.guest], &w.reporter).await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn subscription_token_scopes(pool: PgPool) {
    let w = world(&pool).await;
    let iid = new_issue(&pool, &w, json!({"title":"Bug"})).await;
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
    let base = format!("{}/issues/{iid}", w.base);
    let send = |method: &'static str, path: &'static str, token: &str| {
        let pool = pool.clone();
        let path = format!("{base}/{path}");
        let token = token.to_owned();
        async move {
            request(&pool, method, &path, None, Some(&token), json!({}))
                .await
                .status()
        }
    };
    assert_eq!(send("GET", "subscription", &tokens[0]).await, 200);
    assert_eq!(send("POST", "subscribe", &tokens[0]).await, 403);
    assert_eq!(send("POST", "subscribe", &tokens[1]).await, 200);
    assert_eq!(send("GET", "subscription", &tokens[2]).await, 403);
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn one_click_unsubscribe(pool: PgPool) {
    let w = world(&pool).await;
    let iid = new_issue(&pool, &w, json!({"title":"Bug"})).await;
    let issue = sqlx::query_scalar!(
        "SELECT id FROM issues WHERE project_id=$1 AND iid=$2",
        w.project_id,
        iid
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let key = master_key();
    use secrecy::ExposeSecret;
    let seal = |user, target, expires| {
        key.seal_unsubscribe(user, "issue", target, expires)
            .unwrap()
            .expose_secret()
            .to_owned()
    };
    let post = |token: String| {
        let pool = pool.clone();
        async move {
            // No session, no Origin requirement: a mail program posts this.
            request(
                &pool,
                "POST",
                &format!("/notifications/unsubscribe/{token}"),
                None,
                None,
                json!({}),
            )
            .await
            .status()
        }
    };
    let subscription = format!("{}/issues/{iid}/subscription", w.base);
    let state = |s| {
        let pool = pool.clone();
        let path = subscription.clone();
        async move { call(&pool, "GET", &path, Some(s), json!({})).await.1 }
    };
    assert_eq!(state(&w.owner).await, json!({"subscribed": true}));
    // Expired, altered and unknown tokens are 404 and change nothing.
    assert_eq!(post(seal(w.owner.user_id, issue, now() - 1)).await, 404);
    let mut altered = seal(w.owner.user_id, issue, now() + 60);
    let last = if altered.ends_with('A') { 'B' } else { 'A' };
    altered.pop();
    altered.push(last);
    assert_eq!(post(altered).await, 404);
    assert_eq!(post("not-a-token".into()).await, 404);
    assert_eq!(state(&w.owner).await, json!({"subscribed": true}));
    // A valid token unsubscribes exactly its user from exactly its issue.
    let other = new_issue(&pool, &w, json!({"title":"Other"})).await;
    assert_eq!(post(seal(w.owner.user_id, issue, now() + 60)).await, 204);
    assert_eq!(state(&w.owner).await, json!({"subscribed": false}));
    let (_, v) = call(
        &pool,
        "GET",
        &format!("{}/issues/{other}/subscription", w.base),
        Some(&w.owner),
        json!({}),
    )
    .await;
    assert_eq!(v, json!({"subscribed": true}));
    // Repeating it, or a token for a target that no longer exists, answers the same.
    assert_eq!(post(seal(w.owner.user_id, issue, now() + 60)).await, 204);
    assert_eq!(post(seal(w.owner.user_id, i64::MAX, now() + 60)).await, 204);
    let rows = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM subscriptions"#)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn one_click_unsubscribe_is_rate_limited(pool: PgPool) {
    let mut last = StatusCode::OK;
    for _ in 0..61 {
        last = request(
            &pool,
            "POST",
            "/notifications/unsubscribe/nothing",
            None,
            None,
            json!({}),
        )
        .await
        .status();
    }
    assert_eq!(last, 429);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn overrides_list(pool: PgPool) {
    let w = world(&pool).await;
    let path = "/user/notification_settings/overrides";
    let (status, _) = call(&pool, "GET", path, None, json!({})).await;
    assert_eq!(status, 401);
    let put = |s, input: Value| {
        let pool = pool.clone();
        async move {
            let (status, v) =
                call(&pool, "PUT", "/user/notification_settings", Some(s), input).await;
            assert!(status.is_success(), "{status} {v}");
        }
    };
    put(&w.guest, json!({"level":"watch"})).await;
    put(
        &w.guest,
        json!({"source_type":"group","source_id":w.group_id,"level":"mention"}),
    )
    .await;
    put(
        &w.guest,
        json!({"source_type":"project","source_id":w.project_id,"level":"disabled"}),
    )
    .await;
    let (status, v) = call(&pool, "GET", path, Some(&w.guest), json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(
        v,
        json!([
            {"source_type":"group","source_id":w.group_id,"level":"mention","name":"Team","full_path":"team"},
            {"source_type":"project","source_id":w.project_id,"level":"disabled","name":"App","full_path":"team/app"}
        ])
    );
    // Keyset pages.
    let response = request(
        &pool,
        "GET",
        &format!("{path}?per_page=1"),
        Some(&w.guest),
        None,
        json!({}),
    )
    .await;
    let next = response.headers()["x-next-cursor"]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(next, format!("group:{}", w.group_id));
    let (_, v) = call(
        &pool,
        "GET",
        &format!("{path}?per_page=1&cursor={next}"),
        Some(&w.guest),
        json!({}),
    )
    .await;
    assert_eq!(v[0]["source_type"], "project");
    assert_eq!(v.as_array().unwrap().len(), 1);
    for bad in [
        "?cursor=user:1",
        "?cursor=group:x",
        "?per_page=0",
        "?per_page=101",
    ] {
        let (status, _) = call(
            &pool,
            "GET",
            &format!("{path}{bad}"),
            Some(&w.guest),
            json!({}),
        )
        .await;
        assert_eq!(status, 400, "{bad}");
    }
    // Losing access hides the override; other users see only their own.
    ns::change_member(
        &pool,
        w.owner.user_id,
        "group",
        w.group_id,
        w.guest.user_id,
        None,
    )
    .await
    .unwrap();
    let (_, v) = call(&pool, "GET", path, Some(&w.guest), json!({})).await;
    assert_eq!(v, json!([]));
    let (_, v) = call(&pool, "GET", path, Some(&w.reporter), json!({})).await;
    assert_eq!(v, json!([]));
}

async fn notify_jobs(pool: &PgPool) -> Vec<Value> {
    sqlx::query_scalar!(r#"SELECT payload AS "p!" FROM jobs WHERE kind='notify' ORDER BY id"#)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn issue_changes_queue_notifications(pool: PgPool) {
    let w = world(&pool).await;
    let guest_name = sqlx::query_scalar!(
        r#"SELECT username::text AS "u!" FROM users WHERE id=$1"#,
        w.guest.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let iid = new_issue(
        &pool,
        &w,
        json!({"title":"Bug","description":format!("cc @{guest_name}"),"assignee_ids":[w.reporter.user_id]}),
    )
    .await;
    let issue = format!("{}/issues/{iid}", w.base);
    let (status, _) = call(
        &pool,
        "POST",
        &format!("{issue}/notes"),
        Some(&w.reporter),
        json!({"body":"Seen"}),
    )
    .await;
    assert!(status.is_success());
    let (status, _) = call(
        &pool,
        "PATCH",
        &issue,
        Some(&w.owner),
        json!({"state_event":"close","assignee_ids":[]}),
    )
    .await;
    assert!(status.is_success());
    let jobs = notify_jobs(&pool).await;
    let actions: Vec<&str> = jobs.iter().map(|j| j["action"].as_str().unwrap()).collect();
    assert_eq!(actions, ["new_issue", "new_note", "close", "reassign"]);
    assert_eq!(jobs[0]["mentioned"], json!([w.guest.user_id]));
    assert_eq!(jobs[0]["assigned"], json!([w.reporter.user_id]));
    assert_eq!(jobs[1]["actor_id"], json!(w.reporter.user_id));
    assert!(jobs[1]["note_id"].as_i64().is_some());
    assert_eq!(jobs[3]["previous"], json!([w.reporter.user_id]));
    // A rejected change queues nothing.
    let (status, _) = call(
        &pool,
        "POST",
        &format!("{issue}/notes"),
        Some(&w.outsider),
        json!({"body":"x"}),
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(notify_jobs(&pool).await.len(), 4);
}

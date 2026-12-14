//! The event stream against a real database: subscription and per-event authorization,
//! caps, slow consumers, session expiry and listener reconnects.
use super::*;
use crate::identity::tests::{TestSession, signed_in};
use axum::body::Body;
use bigit_db::namespaces as ns;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

/// Requests arrive through a trusted proxy that names the client address.
const PROXY: std::net::SocketAddr = std::net::SocketAddr::V4(std::net::SocketAddrV4::new(
    std::net::Ipv4Addr::new(10, 0, 0, 1),
    40000,
));

fn limits() -> Limits {
    Limits {
        heartbeat: Duration::from_secs(3600),
        ..Limits::default()
    }
}

/// A hub with its listener running on a dedicated one-connection pool. Pass both to
/// [`stop`] at the end of the test: SQLx drops a test database only when nothing is
/// connected to it any more, and the listener's pool is not the test's pool.
async fn started(pool: &PgPool, limits: Limits) -> (Arc<Hub>, PgPool) {
    let hub = Hub::new(pool.clone(), limits);
    let listener = PgPoolOptions::new()
        .max_connections(1)
        .connect_lazy_with(pool.connect_options().as_ref().clone());
    hub.start(listener.clone());
    (hub, listener)
}

/// Stop the hub's background tasks and close the listener's connection.
async fn stop(hub: &Hub, listener: PgPool) {
    hub.close();
    listener.close().await;
}

/// Wait until the hub's listener has run `LISTEN`.
async fn listening(pool: &PgPool) {
    for _ in 0..100 {
        let n = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM pg_stat_activity
            WHERE datname=current_database() AND query ILIKE 'LISTEN%'"#
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if n > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the listener never started");
}

async fn open(
    pool: &PgPool,
    hub: &Arc<Hub>,
    session: Option<&TestSession>,
    topics: &str,
    ip: &str,
) -> Response {
    let mut req = axum::http::Request::builder()
        .uri(format!("/-/events/stream?topics={topics}"))
        .header("x-bigit-client-ip", ip);
    if let Some(s) = session {
        req = req.header("cookie", &s.cookie);
    }
    crate::routes::app()
        .layer(Extension(hub.clone()))
        .layer(Extension(pool.clone()))
        .layer(Extension(crate::identity::TrustedProxy(Some(PROXY.ip()))))
        .layer(Extension(axum::extract::ConnectInfo(PROXY)))
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

/// The next event as `(name, data)`, `None` when the stream ended or nothing arrived
/// within `wait`.
async fn next(body: &mut Body, wait: Duration) -> Option<(String, Value)> {
    let deadline = Instant::now() + wait;
    loop {
        let frame = tokio::time::timeout_at(deadline, body.frame())
            .await
            .ok()??
            .ok()?;
        let Ok(bytes) = frame.into_data() else {
            continue;
        };
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        let mut name = None;
        let mut data = None;
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("event: ") {
                name = Some(v.to_owned());
            } else if let Some(v) = line.strip_prefix("data: ") {
                data = Some(serde_json::from_str(v).unwrap());
            }
        }
        if let (Some(name), Some(data)) = (name, data) {
            return Some((name, data));
        }
    }
}

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(700);

async fn stream(pool: &PgPool, hub: &Arc<Hub>, s: &TestSession, topics: &str) -> (Body, Value) {
    let response = open(pool, hub, Some(s), topics, "192.0.2.1").await;
    assert_eq!(response.status(), 200);
    let h = response.headers();
    assert_eq!(h[header::CONTENT_TYPE], "text/event-stream");
    assert_eq!(h[header::CACHE_CONTROL], "no-store");
    assert_eq!(h["x-accel-buffering"], "no");
    assert!(h.get(header::CONTENT_ENCODING).is_none());
    let mut body = response.into_body();
    let (name, data) = next(&mut body, WAIT).await.unwrap();
    assert_eq!(name, "ready");
    (body, data)
}

struct World {
    owner: TestSession,
    member: TestSession,
    outsider: TestSession,
    group_id: i64,
    issue: i64,
}

async fn world(pool: &PgPool) -> World {
    let owner = signed_in(pool, false, false).await;
    let member = signed_in(pool, false, false).await;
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
    ns::add_member(pool, owner.user_id, "group", group_id, member.user_id, 10)
        .await
        .unwrap()
        .unwrap();
    let issue = sqlx::query_scalar!(
        "INSERT INTO issues(project_id,iid,title,author_id) VALUES($1,1,'Bug',$2) RETURNING id",
        project.id,
        owner.user_id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    World {
        owner,
        member,
        outsider,
        group_id,
        issue,
    }
}

async fn touch(pool: &PgPool, issue: i64) {
    sqlx::query!(
        "UPDATE issues SET title=title||'!',updated_at=now() WHERE id=$1",
        issue
    )
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn committed_changes_reach_readers_only(pool: PgPool) {
    let w = world(&pool).await;
    let (hub, listener) = started(&pool, limits()).await;
    let topics = format!("issue:{},todos", w.issue);
    let (mut owner, ready) = stream(&pool, &hub, &w.owner, &topics).await;
    assert_eq!(
        ready,
        json!({"topics":[format!("issue:{}", w.issue),"todos"]})
    );
    // An outsider's subscription is accepted and echoed exactly like a missing target.
    let (mut outsider, hidden) =
        stream(&pool, &hub, &w.outsider, &format!("issue:{}", w.issue)).await;
    let (_, missing) = stream(&pool, &hub, &w.outsider, "issue:999999").await;
    assert_eq!(hidden["topics"].as_array().unwrap().len(), 1);
    assert_eq!(missing["topics"].as_array().unwrap().len(), 1);
    // Wait for the listener to be up before changing anything.
    listening(&pool).await;

    // Uncommitted changes are not published.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query!("UPDATE issues SET title='Draft' WHERE id=$1", w.issue)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(next(&mut owner, QUIET).await.is_none());
    tx.commit().await.unwrap();
    let topic = format!("issue:{}", w.issue);
    assert_eq!(
        next(&mut owner, WAIT).await,
        Some(("update".into(), json!({"topic":topic,"change":"updated"})))
    );
    // A note, and a to-do for the owner.
    let discussion = sqlx::query_scalar!(
        "INSERT INTO discussions(project_id,noteable_type,noteable_id,individual_note)
        SELECT project_id,'issue',id,true FROM issues WHERE id=$1 RETURNING id",
        w.issue
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO notes(discussion_id,author_id,body_md) VALUES($1,$2,'Hi')",
        discussion,
        w.member.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut seen = Vec::new();
    while let Some((_, data)) = next(&mut owner, QUIET).await {
        seen.push(data["change"].as_str().unwrap().to_owned());
    }
    assert!(seen.iter().all(|c| c == "notes"), "{seen:?}");
    assert!(!seen.is_empty());
    sqlx::query!(
        "INSERT INTO todos(user_id,author_id,project_id,target_type,target_id,action)
        VALUES($1,$2,(SELECT project_id FROM issues WHERE id=$3),'issue',$3,'mentioned')",
        w.owner.user_id,
        w.member.user_id,
        w.issue
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        next(&mut owner, WAIT).await,
        Some(("update".into(), json!({"topic":"todos","change":"count"})))
    );
    // The outsider saw nothing at all.
    assert!(next(&mut outsider, QUIET).await.is_none());
    stop(&hub, listener).await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn losing_access_stops_delivery(pool: PgPool) {
    let w = world(&pool).await;
    let (hub, listener) = started(&pool, limits()).await;
    let (mut member, _) = stream(&pool, &hub, &w.member, &format!("issue:{}", w.issue)).await;
    listening(&pool).await;
    touch(&pool, w.issue).await;
    assert_eq!(next(&mut member, WAIT).await.unwrap().0, "update");
    ns::change_member(
        &pool,
        w.owner.user_id,
        "group",
        w.group_id,
        w.member.user_id,
        None,
    )
    .await
    .unwrap()
    .unwrap();
    touch(&pool, w.issue).await;
    assert!(next(&mut member, QUIET).await.is_none());
    // Regaining access does not resubscribe the old stream.
    ns::add_member(
        &pool,
        w.owner.user_id,
        "group",
        w.group_id,
        w.member.user_id,
        10,
    )
    .await
    .unwrap()
    .unwrap();
    touch(&pool, w.issue).await;
    assert!(next(&mut member, QUIET).await.is_none());
    stop(&hub, listener).await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn requests_are_checked(pool: PgPool) {
    let w = world(&pool).await;
    let hub = Hub::new(pool.clone(), limits());
    let topics = format!("issue:{}", w.issue);
    // Session only: anonymous and bearer tokens are refused.
    assert_eq!(
        open(&pool, &hub, None, &topics, "192.0.2.1").await.status(),
        401
    );
    let bearer = crate::routes::app()
        .layer(Extension(hub.clone()))
        .layer(Extension(pool.clone()))
        .oneshot(
            axum::http::Request::builder()
                .uri(format!("/-/events/stream?topics={topics}"))
                .header("authorization", "Bearer bgt_whatever")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bearer.status(), 401);
    for bad in [
        "",
        "pipeline:0",
        "job:x",
        "runner:1",
        "issue:0",
        "issue:x",
        "mr:-1",
        "todos:1",
    ] {
        let status = open(&pool, &hub, Some(&w.owner), bad, "192.0.2.1")
            .await
            .status();
        assert_eq!(status, 400, "{bad}");
    }
    let many: Vec<String> = (1..=51).map(|i| format!("issue:{i}")).collect();
    let status = open(&pool, &hub, Some(&w.owner), &many.join(","), "192.0.2.1")
        .await
        .status();
    assert_eq!(status, 400);
    // A revoked session cannot open a stream.
    sqlx::query!(
        "UPDATE sessions SET revoked_at=now() WHERE user_id=$1",
        w.member.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        open(&pool, &hub, Some(&w.member), "todos", "192.0.2.1")
            .await
            .status(),
        401
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn connections_are_capped(pool: PgPool) {
    let w = world(&pool).await;
    let hub = Hub::new(
        pool.clone(),
        Limits {
            per_user: 2,
            per_ip: 3,
            ..limits()
        },
    );
    let a = open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.1").await;
    let b = open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.2").await;
    assert_eq!((a.status(), b.status()), (Status::OK, Status::OK));
    assert_eq!(
        open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.3")
            .await
            .status(),
        429
    );
    // Per address, across users.
    let c = open(&pool, &hub, Some(&w.member), "todos", "192.0.2.1").await;
    let d = open(&pool, &hub, Some(&w.outsider), "todos", "192.0.2.1").await;
    assert_eq!((c.status(), d.status()), (Status::OK, Status::OK));
    assert_eq!(
        open(&pool, &hub, Some(&w.outsider), "todos", "192.0.2.1")
            .await
            .status(),
        429
    );
    assert_eq!(hub.connections(), 4);
    // Closed streams free their slots.
    drop((a, c));
    assert_eq!(hub.connections(), 2);
    assert_eq!(
        open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.1")
            .await
            .status(),
        200
    );
    // Shutdown ends open streams and refuses new ones.
    hub.close();
    assert_eq!(hub.connections(), 0);
    let mut ended = b.into_body();
    assert_eq!(next(&mut ended, WAIT).await.unwrap().0, "ready");
    assert!(next(&mut ended, WAIT).await.is_none());
    assert_eq!(
        open(&pool, &hub, Some(&w.member), "todos", "192.0.2.9")
            .await
            .status(),
        503
    );
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn slow_consumers_resync_without_blocking_others(pool: PgPool) {
    let w = world(&pool).await;
    let hub = Hub::new(
        pool.clone(),
        Limits {
            buffer: 2,
            ..limits()
        },
    );
    let (mut slow, _) = stream(&pool, &hub, &w.owner, "todos").await;
    let (mut fast, _) = stream(&pool, &hub, &w.owner, "todos").await;
    let payload = format!("todos:{}:count", w.owner.user_id);
    for _ in 0..10 {
        hub.dispatch(&payload).await;
        assert_eq!(next(&mut fast, WAIT).await.unwrap().0, "update");
    }
    // Another user's to-dos are never delivered.
    hub.dispatch(&format!("todos:{}:count", w.member.user_id))
        .await;
    assert!(next(&mut fast, QUIET).await.is_none());
    // The slow stream gets a resync, then whatever was still queued, then live events.
    let mut names = Vec::new();
    while let Some((name, _)) = next(&mut slow, QUIET).await {
        names.push(name);
    }
    assert_eq!(names, ["resync", "update", "update"]);
    hub.dispatch(&payload).await;
    assert_eq!(next(&mut slow, WAIT).await.unwrap().0, "update");
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn ended_sessions_close_streams(pool: PgPool) {
    let w = world(&pool).await;
    let hub = Hub::new(pool.clone(), limits());
    let (mut member, _) = stream(&pool, &hub, &w.member, "todos").await;
    let (mut owner, _) = stream(&pool, &hub, &w.owner, "todos").await;
    hub.sweep().await;
    assert_eq!(hub.connections(), 2);
    sqlx::query!(
        "UPDATE sessions SET revoked_at=now() WHERE user_id=$1",
        w.member.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE users SET state='blocked' WHERE id=$1",
        w.owner.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    hub.sweep().await;
    assert_eq!(hub.connections(), 0);
    assert!(next(&mut member, WAIT).await.is_none());
    assert!(next(&mut owner, WAIT).await.is_none());
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn streams_end_at_their_lifetime(pool: PgPool) {
    let w = world(&pool).await;
    let hub = Hub::new(
        pool.clone(),
        Limits {
            lifetime: Duration::from_millis(300),
            ..limits()
        },
    );
    let (mut body, ready) = stream(&pool, &hub, &w.owner, "todos").await;
    assert_eq!(ready, json!({"topics":["todos"]}));
    assert!(next(&mut body, WAIT).await.is_none());
    assert_eq!(hub.connections(), 0);
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn listener_reconnects_and_asks_for_a_resync(pool: PgPool) {
    let w = world(&pool).await;
    let (hub, listener) = started(&pool, limits()).await;
    let (mut owner, _) = stream(&pool, &hub, &w.owner, &format!("issue:{}", w.issue)).await;
    listening(&pool).await;
    let killed = sqlx::query_scalar!(
        r#"SELECT count(pg_terminate_backend(pid)) AS "n!" FROM pg_stat_activity
        WHERE datname=current_database() AND pid<>pg_backend_pid() AND query ILIKE 'LISTEN%'"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(killed, 1);
    assert_eq!(next(&mut owner, WAIT * 3).await.unwrap().0, "resync");
    touch(&pool, w.issue).await;
    assert_eq!(next(&mut owner, WAIT).await.unwrap().0, "update");
    stop(&hub, listener).await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn project_pipeline_topic(pool: PgPool) {
    let w = world(&pool).await;
    let project = sqlx::query_scalar!("SELECT project_id FROM issues WHERE id=$1", w.issue)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (hub, listener) = started(&pool, limits()).await;
    let topic = format!("project:{project}:pipelines");
    let (mut owner, ready) = stream(&pool, &hub, &w.owner, &topic).await;
    assert_eq!(ready, json!({"topics":[topic]}));
    // Guests cannot read pipelines of a private project: dropped like a missing target.
    let (mut member, _) = stream(&pool, &hub, &w.member, &topic).await;
    let (mut outsider, _) = stream(&pool, &hub, &w.outsider, &topic).await;
    listening(&pool).await;
    let pipeline = sqlx::query_scalar!(
        "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
         VALUES($1,1,'main',repeat('a',40),'push','created','{}',$2) RETURNING id",
        project,
        w.owner.user_id
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // A page area: every area event says `updated` (the topic names the list).
    let expected = Some(("update".into(), json!({"topic":topic,"change":"updated"})));
    assert_eq!(next(&mut owner, WAIT).await, expected);
    // Only status changes are announced on the list topic.
    sqlx::query!(
        "UPDATE ci_pipelines SET updated_at=now() WHERE id=$1",
        pipeline
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(next(&mut owner, QUIET).await.is_none());
    sqlx::query!(
        "UPDATE ci_pipelines SET status='running' WHERE id=$1",
        pipeline
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(next(&mut owner, WAIT).await, expected);
    // Exactly one event per change: nothing else follows.
    assert!(next(&mut owner, QUIET).await.is_none());
    // AI pipelines are not on the list.
    sqlx::query!(
        "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
         VALUES($1,2,'main',repeat('b',40),'ai','created','{}',$2)",
        project,
        w.owner.user_id
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(next(&mut owner, QUIET).await.is_none());
    assert!(next(&mut member, QUIET).await.is_none());
    assert!(next(&mut outsider, QUIET).await.is_none());
    stop(&hub, listener).await;
}

// ---------------------------------------------------------------------------------------
// Page areas (`project:<id>[:<family>]`, `group:<id>[:<family>]`, `user:<id>`, `instance:*`).

/// The project of the world's issue.
async fn project_of(pool: &PgPool, issue: i64) -> i64 {
    sqlx::query_scalar!("SELECT project_id FROM issues WHERE id=$1", issue)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The topics of every update that arrives until the stream is quiet.
async fn seen(body: &mut Body) -> Vec<String> {
    collect(body, QUIET).await
}

/// Like `seen`, for updates that must come: waits up to `WAIT` for the first.
async fn arrived(body: &mut Body) -> Vec<String> {
    collect(body, WAIT).await
}

async fn collect(body: &mut Body, first: Duration) -> Vec<String> {
    let mut topics = Vec::new();
    let mut wait = first;
    while let Some((name, data)) = next(body, wait).await {
        wait = QUIET;
        assert_eq!(name, "update");
        // Area events carry the topic and a kind only.
        assert_eq!(data["change"], "updated", "{data}");
        assert_eq!(data.as_object().unwrap().len(), 2, "{data}");
        topics.push(data["topic"].as_str().unwrap().to_owned());
    }
    topics
}

async fn new_issue(pool: &PgPool, project: i64, iid: i64, confidential: bool, author: i64) -> i64 {
    sqlx::query_scalar!(
        "INSERT INTO issues(project_id,iid,title,author_id,confidential)
        VALUES($1,$2,'Secret plan',$3,$4) RETURNING id",
        project,
        iid,
        author,
        confidential
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn area_events_follow_every_writer(pool: PgPool) {
    let w = world(&pool).await;
    let p = project_of(&pool, w.issue).await;
    let g = w.group_id;
    let u = w.owner.user_id;
    let (hub, listener) = started(&pool, limits()).await;
    let topics = format!(
        "project:{p},project:{p}:repository,project:{p}:issues,project:{p}:merge_requests,\
        project:{p}:pipelines,project:{p}:wiki,project:{p}:runners,project:{p}:settings,\
        group:{g},group:{g}:issues,user:{u}"
    );
    let (mut owner, ready) = stream(&pool, &hub, &w.owner, &topics).await;
    assert_eq!(ready["topics"].as_array().unwrap().len(), 11);
    listening(&pool).await;
    let expect = |seen: &[String], want: &[String]| {
        for topic in want {
            assert!(seen.contains(topic), "{topic} not in {seen:?}");
        }
    };

    // A push (HTTP, SSH, web edits and merges all record one).
    bigit_db::git::pushed(&pool, p, u, json!([])).await.unwrap();
    let s = arrived(&mut owner).await;
    expect(&s, &[format!("project:{p}:repository")]);
    assert!(!s.contains(&format!("project:{p}:issues")), "{s:?}");

    // An issue reaches the project's and the group's issue lists.
    new_issue(&pool, p, 2, false, u).await;
    expect(
        &arrived(&mut owner).await,
        &[format!("project:{p}:issues"), format!("group:{g}:issues")],
    );

    // A merge request.
    sqlx::query!(
        "INSERT INTO merge_requests(project_id,iid,title,author_id,source_project_id,source_branch,
        target_branch,head_sha,base_sha) VALUES($1,1,'Feature',$2,$1,'feature','main',$3,$3)",
        p,
        u,
        "a".repeat(40)
    )
    .execute(&pool)
    .await
    .unwrap();
    expect(
        &arrived(&mut owner).await,
        &[format!("project:{p}:merge_requests")],
    );

    // A pipeline (the worker creates them; the trigger fires in its transaction).
    let pipeline = sqlx::query_scalar!(
        "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,user_id)
        VALUES($1,1,'main',repeat('a',40),'push','created','{}',$2) RETURNING id",
        p,
        u
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    expect(
        &arrived(&mut owner).await,
        &[format!("project:{p}:pipelines")],
    );
    sqlx::query!(
        "UPDATE ci_pipelines SET status='running' WHERE id=$1",
        pipeline
    )
    .execute(&pool)
    .await
    .unwrap();
    expect(
        &arrived(&mut owner).await,
        &[format!("project:{p}:pipelines")],
    );

    // Wiki pages live in git only: the wiki handlers and its push hook publish.
    crate::wiki::changed(&pool, p).await;
    assert_eq!(arrived(&mut owner).await, [format!("project:{p}:wiki")]);

    // A project runner registers and later contacts the server.
    let runner = bigit_db::ci::runners::register(
        &pool,
        &bigit_db::ci::runners::NewRunner {
            scope_type: "project",
            scope_id: Some(p),
            description: "build box",
            hash: &[7; 32],
            prefix: "glrt-abc",
            tags: &[],
            run_untagged: true,
            executors: &[],
            max_concurrent: 1,
            version: None,
            platform: None,
            architecture: None,
            ip: None,
        },
    )
    .await
    .unwrap();
    expect(
        &arrived(&mut owner).await,
        &[format!("project:{p}:runners")],
    );
    sqlx::query!(
        "UPDATE ci_runners SET contacted_at=NULL WHERE id=$1",
        runner
    )
    .execute(&pool)
    .await
    .unwrap();
    expect(
        &arrived(&mut owner).await,
        &[format!("project:{p}:runners")],
    );

    // Protected branches are settings and change what the repository page shows.
    sqlx::query!(
        "INSERT INTO protected_refs(project_id,kind,pattern) VALUES($1,'branch','main')",
        p
    )
    .execute(&pool)
    .await
    .unwrap();
    expect(
        &arrived(&mut owner).await,
        &[
            format!("project:{p}:settings"),
            format!("project:{p}:repository"),
        ],
    );

    // The project itself, and the group that lists it.
    sqlx::query!("UPDATE projects SET description='New' WHERE id=$1", p)
        .execute(&pool)
        .await
        .unwrap();
    expect(
        &arrived(&mut owner).await,
        &[format!("project:{p}"), format!("group:{g}")],
    );

    // A new member: the group's member list, and that user's own dashboard.
    let joiner = signed_in(&pool, false, false).await;
    let (mut joined, _) = stream(&pool, &hub, &joiner, &format!("user:{}", joiner.user_id)).await;
    // The joiner's own sign-in (a new session) may still be on its way: not this check.
    seen(&mut joined).await;
    ns::add_member(&pool, u, "group", g, joiner.user_id, 30)
        .await
        .unwrap()
        .unwrap();
    expect(&arrived(&mut owner).await, &[format!("group:{g}")]);
    assert_eq!(
        arrived(&mut joined).await,
        [format!("user:{}", joiner.user_id)]
    );

    // The owner's own account.
    sqlx::query!("UPDATE users SET name='Renamed' WHERE id=$1", u)
        .execute(&pool)
        .await
        .unwrap();
    expect(&arrived(&mut owner).await, &[format!("user:{u}")]);
    stop(&hub, listener).await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn area_topics_are_authorized_like_their_pages(pool: PgPool) {
    let w = world(&pool).await;
    let p = project_of(&pool, w.issue).await;
    let g = w.group_id;
    let (hub, listener) = started(&pool, limits()).await;
    // Malformed area topics are refused, anonymous streams too.
    for bad in [
        "project:0",
        "project:x",
        "project:1:nope",
        "project:1:root",
        "project:1:admin",
        "group:1:wiki",
        "user:1:issues",
        "instance:root",
        "instance:1",
    ] {
        let status = open(&pool, &hub, Some(&w.owner), bad, "192.0.2.1")
            .await
            .status();
        assert_eq!(status, 400, "{bad}");
    }
    assert_eq!(
        open(&pool, &hub, None, &format!("project:{p}"), "192.0.2.1")
            .await
            .status(),
        401
    );
    // Hidden areas are echoed like missing ones and never deliver.
    let hidden = format!(
        "project:{p},project:{p}:issues,group:{g},user:{},instance:admin,instance:runners",
        w.owner.user_id
    );
    let (mut outsider, ready) = stream(&pool, &hub, &w.outsider, &hidden).await;
    assert_eq!(ready["topics"].as_array().unwrap().len(), 6);
    let (_, missing) = stream(&pool, &hub, &w.outsider, "project:999999").await;
    assert_eq!(missing, json!({"topics":["project:999999"]}));
    // The member is a guest: issues yes; repository, settings and runners no.
    let member_topics = format!(
        "project:{p},project:{p}:issues,project:{p}:repository,project:{p}:settings,\
        project:{p}:runners,group:{g}:issues"
    );
    let (mut member, _) = stream(&pool, &hub, &w.member, &member_topics).await;
    let (mut owner, _) = stream(
        &pool,
        &hub,
        &w.owner,
        &format!("project:{p}:issues,project:{p}:repository"),
    )
    .await;
    listening(&pool).await;

    bigit_db::git::pushed(&pool, p, w.owner.user_id, json!([]))
        .await
        .unwrap();
    assert_eq!(
        arrived(&mut owner).await,
        [format!("project:{p}:repository")]
    );
    assert!(seen(&mut member).await.is_empty());

    // A confidential issue by the owner: the guest's lists must not change.
    let secret = new_issue(&pool, p, 2, true, w.owner.user_id).await;
    assert_eq!(arrived(&mut owner).await, [format!("project:{p}:issues")]);
    assert!(seen(&mut member).await.is_empty());
    sqlx::query!(
        "UPDATE issues SET title='Still secret',updated_at=now() WHERE id=$1",
        secret
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(seen(&mut member).await.is_empty());
    // A hidden item does not end the guest's subscription: public issues still arrive.
    new_issue(&pool, p, 3, false, w.owner.user_id).await;
    let s = arrived(&mut member).await;
    assert!(s.contains(&format!("project:{p}:issues")), "{s:?}");
    assert!(s.contains(&format!("group:{g}:issues")), "{s:?}");
    assert!(!s.iter().any(|t| t.ends_with(":repository")), "{s:?}");
    // The guest's own confidential issue is theirs to see.
    new_issue(&pool, p, 4, true, w.member.user_id).await;
    assert!(
        arrived(&mut member)
            .await
            .contains(&format!("project:{p}:issues"))
    );

    // Losing access stops delivery for good.
    ns::change_member(&pool, w.owner.user_id, "group", g, w.member.user_id, None)
        .await
        .unwrap()
        .unwrap();
    touch(&pool, w.issue).await;
    seen(&mut member).await;
    ns::add_member(&pool, w.owner.user_id, "group", g, w.member.user_id, 10)
        .await
        .unwrap()
        .unwrap();
    touch(&pool, w.issue).await;
    assert!(seen(&mut member).await.is_empty());
    assert!(seen(&mut outsider).await.is_empty());
    stop(&hub, listener).await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn bursts_are_coalesced_per_area(pool: PgPool) {
    let w = world(&pool).await;
    let p = project_of(&pool, w.issue).await;
    let (hub, listener) = started(&pool, limits()).await;
    let (mut owner, _) = stream(
        &pool,
        &hub,
        &w.owner,
        &format!("project:{p}:issues,issue:{}", w.issue),
    )
    .await;
    listening(&pool).await;
    // Fifty separate commits at once (a bulk edit, an import, many workers).
    let mut burst = tokio::task::JoinSet::new();
    for _ in 0..50 {
        let pool = pool.clone();
        burst.spawn(async move { db::publish(&pool, "project", p, "issues").await });
    }
    while let Some(done) = burst.join_next().await {
        done.unwrap().unwrap();
    }
    let s = arrived(&mut owner).await;
    assert!(!s.is_empty());
    assert!(s.len() <= 10, "{s:?}");
    // Item topics are not coalesced: they carry what changed.
    touch(&pool, w.issue).await;
    let s = arrived(&mut owner).await;
    assert!(s.contains(&format!("project:{p}:issues")), "{s:?}");
    stop(&hub, listener).await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn sessions_and_reconnect_storms_are_capped(pool: PgPool) {
    let w = world(&pool).await;
    let hub = Hub::new(
        pool.clone(),
        Limits {
            per_session: 2,
            opens_per_minute: 4,
            ..limits()
        },
    );
    let a = open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.1").await;
    let b = open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.1").await;
    assert_eq!((a.status(), b.status()), (Status::OK, Status::OK));
    // A third tab of the same session is refused; another session is not.
    assert_eq!(
        open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.1")
            .await
            .status(),
        429
    );
    let other = open(&pool, &hub, Some(&w.member), "todos", "192.0.2.1").await;
    assert_eq!(other.status(), 200);
    // Closing frees the slot, but reconnecting in a loop runs out of opens.
    drop(a);
    let c = open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.1").await;
    assert_eq!(c.status(), 200);
    drop(b);
    let d = open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.1").await;
    assert_eq!(d.status(), 200);
    drop((c, d));
    // Four opens this minute: the fifth is refused although no stream is open.
    assert_eq!(hub.connections(), 1);
    assert_eq!(
        open(&pool, &hub, Some(&w.owner), "todos", "192.0.2.1")
            .await
            .status(),
        429
    );
}
